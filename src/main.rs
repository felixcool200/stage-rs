mod app;
mod clipboard;
mod event;
mod git;
mod keymap;
mod lsp;
mod markdown;
mod overlays;
mod review;
mod search;
mod syntax;
mod text_input;
mod theme;
mod ui;

use app::App;
use color_eyre::{eyre::OptionExt, Result};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{enable_raw_mode, EnterAlternateScreen};
use std::path::Path;
use std::time::Duration;

fn main() -> Result<()> {
    color_eyre::install()?;

    let mut path = ".".to_string();

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("stage-rs - read-only git viewer with side-by-side diffs");
                println!();
                println!("USAGE: stage-rs [PATH]");
                println!("       stage-rs wait | last");
                println!();
                println!("ARGS:");
                println!("  [PATH]  Path to git repository (default: current directory)");
                println!();
                println!("COMMANDS, for agents:");
                println!("  wait  Wait until a review of this worktree is sent, and print it");
                println!("  last  Print the last review of this worktree");
                println!();
                println!("OPTIONS:");
                println!("  --skill     Print the agent skill file");
                println!("  -h, --help  Show this help");
                return Ok(());
            }
            "--skill" => {
                print!("{}", include_str!("../SKILL.md"));
                return Ok(());
            }
            // For a folder with one of these names, use ./wait or ./last
            command @ ("wait" | "last") => {
                if let Err(e) = print_review(command == "wait") {
                    eprintln!("error: {e:#}");
                    std::process::exit(1);
                }
                return Ok(());
            }
            other => path = other.to_string(),
        }
    }

    // Validate path before initializing the terminal
    let folder = Path::new(&path);
    if !folder.exists() {
        eprintln!("error: path does not exist: {path}");
        std::process::exit(1);
    }
    if !folder.is_dir() {
        eprintln!("error: not a directory: {path}");
        std::process::exit(1);
    }

    let mut app = match App::new(&path) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("error: not a git repository (or any parent): {path}\n{e}");
            std::process::exit(1);
        }
    };

    let mut terminal = ratatui::init();
    // Pasting into a comment must not count as typing: a line break would save it
    // and the rest would run as commands
    let result = execute!(std::io::stdout(), EnableBracketedPaste)
        .map_err(Into::into)
        .and_then(|()| run(&mut terminal, &mut app));
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    result
}

/// Give an agent the last review of the current worktree, or the next one.
fn print_review(wait: bool) -> Result<()> {
    let repo = git::GitRepo::open(".")?;
    let store = review::Store::open_default();
    if wait {
        store.wait_for_review(repo.workdir())?;
    }
    let last = store
        .last_prompt(repo.workdir())?
        .ok_or_eyre("no review of this worktree has been sent")?;
    print!("{}", last.prompt);
    store.mark_read(repo.workdir());
    Ok(())
}

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut App) -> Result<()> {
    loop {
        // Update viewport height for scroll centering
        app.term_size = terminal.size()?;
        if let Some(ds) = &mut app.diff_state {
            // body height = terminal height - header(1) - footer(1), each diff panel has 2 border rows
            ds.set_viewport_height(app.term_size.height.saturating_sub(4).into());
        }
        if let Some((file, line)) = app.pending_editor.take() {
            app.status_message = open_editor(terminal, app.repo.workdir(), &file, line)?;
        }
        app.check_lookup(Duration::ZERO)?;
        app.start_server();
        // Drawing is slower than handling a key, so when a key is held down,
        // catch up before drawing again
        if !crossterm::event::poll(Duration::ZERO)? {
            terminal.draw(|frame| ui::render(app, frame))?;
        }

        if app.is_typing() {
            // What is found for the last key is shown as soon as it is there
            let wait = if app.is_looking_up() { 20 } else { 250 };
            if crossterm::event::poll(Duration::from_millis(wait))? {
                app.handle_text_event(&crossterm::event::read()?)?;
            }
        } else if app.which_key.is_some() {
            if let Some(msg) = poll_which_key(app)? {
                app.update(msg)?;
            }
        } else if let Some(msg) = event::poll_event(app)? {
            app.update(msg)?;
        }

        if app.should_quit {
            break;
        }
    }
    Ok(())
}

/// Hand the terminal to `$EDITOR` until it exits. Returns a message if it
/// couldn't be started; errors are about the terminal itself.
fn open_editor(
    terminal: &mut ratatui::DefaultTerminal,
    workdir: &Path,
    file: &Path,
    line: usize,
) -> Result<Option<String>> {
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".into());
    execute!(std::io::stdout(), DisableBracketedPaste)?;
    ratatui::restore();
    // Through a shell, since $EDITOR can hold arguments too
    let status = std::process::Command::new("sh")
        .args(["-c", &format!("{editor} \"$@\""), "sh"])
        .arg(format!("+{line}"))
        .arg(file)
        .current_dir(workdir)
        .status();
    enable_raw_mode()?;
    execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste
    )?;
    terminal.clear()?;
    Ok(match status {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("{editor}: {status}")),
        Err(e) => Some(format!("Cannot start {editor}: {e}")),
    })
}

fn poll_key() -> Result<Option<crossterm::event::KeyEvent>> {
    if !crossterm::event::poll(Duration::from_millis(250))? {
        return Ok(None);
    }
    let crossterm::event::Event::Key(key) = crossterm::event::read()? else {
        return Ok(None);
    };
    if key.kind != crossterm::event::KeyEventKind::Press {
        return Ok(None);
    }
    Ok(Some(key))
}

fn poll_which_key(app: &mut App) -> Result<Option<app::Message>> {
    let Some(key) = poll_key()? else {
        return Ok(None);
    };

    let entries = app.which_key.take().unwrap();

    if let crossterm::event::KeyCode::Char(ch) = key.code {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return Ok((ch == 'c').then_some(app::Message::Quit));
        }
        if let Some(entry) = entries.iter().find(|e| e.key == ch) {
            return Ok(Some(entry.message));
        }
    }

    // Any non-matching key (including Esc) closes the popup
    Ok(None)
}
