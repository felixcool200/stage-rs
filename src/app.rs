use crate::clipboard::copy_to_clipboard;
use crate::git::{
    self, BlameLine, DiffLine, DiffSource, FileEntry, FileStatus, GitRepo, Hunk, LogEntry,
};
use crate::keymap::InputContext;
use crate::lsp::{self, Lsp, Name, Question};
use crate::overlays::comment_draft::{CommentDraft, DraftAction};
use crate::overlays::file_picker::{FilePickerState, PickerAction};
use crate::overlays::prompt_history::{self, PromptHistoryState};
use crate::review::{self, Comment, SavedPrompt, Store};
use crate::syntax::Highlighter;
use crate::theme::Theme;
use color_eyre::{eyre::ensure, Result};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Files larger than this (1 MB) require explicit confirmation to diff.
const LARGE_FILE_THRESHOLD: u64 = 1_048_576;

const NO_COMMENTS: &str = "No review comments (Enter on a diff to select lines)";

pub struct App {
    pub repo: GitRepo,
    /// The commit whose files are shown (None = the uncommitted changes)
    pub commit: Option<LogEntry>,
    pub file_entries: Vec<FileEntry>,
    pub selected_index: usize,
    /// A file opened with the file picker, shown instead of the selected entry.
    /// It usually has no changes, so it isn't in `file_entries`.
    pub opened_file: Option<String>,
    pub active_panel: Panel,
    pub diff_state: Option<DiffState>,
    pub branch_name: String,
    pub should_quit: bool,
    pub status_message: Option<String>,
    /// The last refresh failed, so `status_message` holds its error
    pub refresh_failed: bool,
    pub last_refresh: Instant,
    pub overlay: Overlay,
    /// Blame annotations for the current file (None = blame not loaded)
    pub blame_data: Option<Vec<BlameLine>>,
    /// File and commit that `blame_data` was loaded for
    pub blame_source: Option<(String, Option<git2::Oid>)>,
    pub show_blame: bool,
    /// Which-key popup entries (None = popup closed)
    pub which_key: Option<Vec<WhichKeyEntry>>,
    /// Syntax highlighter
    pub highlighter: Highlighter,
    /// UI color theme
    pub theme: Theme,
    /// Terminal height in rows (updated each frame by main loop)
    pub term_height: usize,
    /// Large file that was skipped during auto-load (path, size_bytes, source)
    pub large_file_skipped: Option<(String, u64, DiffSource)>,
    /// Large file the user chose to load anyway (path, source)
    pub large_file_approved: Option<(String, DiffSource)>,
    /// Where review comments and sent prompts are kept (outside the repository)
    pub store: Store,
    /// An agent runs `stage-rs wait` in this worktree
    pub agent_waiting: bool,
    /// Review comments on this worktree that haven't been sent yet
    pub comments: Vec<Comment>,
    /// The comment being written (None = text box closed)
    pub draft: Option<CommentDraft>,
    /// File and line the main loop should open in the editor
    pub pending_editor: Option<(PathBuf, usize)>,
    /// Names on the selected line, while one is being chosen to look up
    pub names: Option<Vec<Name>>,
    lsp: Lsp,
    /// The name whose definition a language server is looking for
    looking_up: Option<String>,
    /// Where definitions were looked up, to go back to
    trail: Vec<Place>,
    clipboard: fn(&str) -> Result<()>,
}

/// A line to go back to.
struct Place {
    path: String,
    /// None if the file wasn't shown from the file list
    entry: Option<FileEntry>,
    line: usize,
}

pub struct DiffState {
    pub file_path: String,
    pub left_lines: Vec<DiffLine>,
    pub right_lines: Vec<DiffLine>,
    pub hunks: Vec<Hunk>,
    pub current_hunk: usize,
    pub scroll: usize,
    pub max_scroll: usize,
    /// Last known viewport height (updated during render)
    pub viewport_height: usize,
    pub source: DiffSource,
    /// Horizontal scroll offset (columns)
    pub h_scroll: usize,
    /// Hash of the old and new content, to skip diffing unchanged files
    pub content_hash: u64,
    /// Rows selected for a review comment (None = not selecting)
    pub selection: Option<Selection>,
}

impl DiffState {
    /// Whether the old side has nothing the new side doesn't: a new file, or
    /// one without changes.
    pub fn is_one_sided(&self) -> bool {
        self.hunks.is_empty()
            || self
                .left_lines
                .iter()
                .all(|l| l.kind == git::DiffLineKind::Spacer)
    }

    /// The row to act on when nothing is selected: where the current hunk
    /// starts, or the top line if that's off screen.
    fn start_row(&self) -> usize {
        let visible = self.scroll..self.scroll + self.viewport_height;
        self.hunks
            .get(self.current_hunk)
            .map(|h| h.display_start)
            .filter(|row| visible.contains(row))
            .unwrap_or(self.scroll)
            .min(self.left_lines.len().saturating_sub(1))
    }
}

/// Selected display rows. The cursor moves; the anchor stays where it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub cursor: usize,
}

impl Selection {
    pub fn rows(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor) + 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    FileList,
    DiffView,
}

// ── Overlay (popups) ─────────────────────────────────────────────────────────

pub enum Overlay {
    None,
    GitLog {
        entries: Vec<LogEntry>,
        selected: usize,
    },
    /// Unsent review comments (the list itself is `App::comments`)
    CommentList {
        selected: usize,
    },
    PromptHistory(PromptHistoryState),
    FilePicker(FilePickerState),
}

impl Overlay {
    pub fn is_active(&self) -> bool {
        !matches!(self, Overlay::None)
    }
}

// ── Which-key popup ──────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct WhichKeyEntry {
    pub key: char,
    pub label: &'static str,
    pub message: Message,
}

// ── Messages ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub enum Message {
    MoveUp,
    MoveDown,
    PageUp,
    PageDown,
    ScrollLeft,
    ScrollRight,
    PrevHunk,
    NextHunk,
    SwitchPanel,
    Refresh,
    AutoRefresh,
    ToggleBlame,
    OpenEditor,
    GoToDefinition,
    GoBack,
    // Read-only browsers
    OpenFilePicker,
    OpenGitLog,
    ViewCommit,
    CloseCommit,
    // Which-key
    OpenWhichKey,
    // Review
    StartSelect,
    SelectUp,
    SelectDown,
    ExtendUp,
    ExtendDown,
    CancelSelect,
    WriteComment,
    OpenCommentList,
    GoToComment,
    EditComment,
    DeleteComment,
    CopyReviewPrompt,
    OpenPromptHistory,
    CopySavedPrompt,
    MarkWorked,
    MarkDidNotWork,
    // Theme
    CycleTheme,
    // Overlay actions
    CloseOverlay,
    Quit,
}

// ── App ──────────────────────────────────────────────────────────────────────

impl App {
    pub fn new(path: &str) -> Result<Self> {
        let repo = GitRepo::open(path)?;
        let branch_name = repo.branch_name();
        let file_entries = repo.get_file_statuses()?;
        let theme = Theme::from_env();
        let highlighter = Highlighter::new(&theme.syntax_theme);

        let lsp = Lsp::new(repo.workdir());
        let mut app = Self {
            repo,
            commit: None,
            file_entries,
            selected_index: 0,
            opened_file: None,
            active_panel: Panel::FileList,
            diff_state: None,
            branch_name,
            should_quit: false,
            status_message: None,
            refresh_failed: false,
            last_refresh: Instant::now(),
            overlay: Overlay::None,
            blame_data: None,
            blame_source: None,
            show_blame: false,
            which_key: None,
            highlighter,
            theme,
            term_height: 24,
            large_file_skipped: None,
            large_file_approved: None,
            store: Store::open_default(),
            agent_waiting: false,
            comments: Vec::new(),
            draft: None,
            pending_editor: None,
            names: None,
            lsp,
            looking_up: None,
            trail: Vec::new(),
            clipboard: copy_to_clipboard,
        };
        app.load_comments();
        // Load diff for the initially selected file
        if !app.file_entries.is_empty() {
            let _ = app.load_selected_diff();
        }
        Ok(app)
    }

    /// The selected file, or None if there are no changes or a file from the
    /// file picker is shown instead.
    pub fn selected_file_entry(&self) -> Option<&FileEntry> {
        if self.opened_file.is_some() {
            return None;
        }
        self.file_entries.get(self.selected_index)
    }

    /// Unsent comments on a file in the list.
    pub fn comment_count(&self, path: &str) -> usize {
        let commit = self.commit.as_ref().map(|c| c.oid.to_string());
        self.comments
            .iter()
            .filter(|c| c.path == path && c.commit == commit)
            .count()
    }

    pub fn build_which_key_entries(&self) -> Vec<WhichKeyEntry> {
        use Message::*;
        let in_diff = self.active_panel == Panel::DiffView;
        in_diff
            .then_some(('B', "blame", ToggleBlame))
            .into_iter()
            .chain(
                self.can_go_back()
                    .then_some(('o', "back from definition", GoBack)),
            )
            .chain([
                ('c', "review comments", OpenCommentList),
                ('p', "send review", CopyReviewPrompt),
                ('h', "prompt history", OpenPromptHistory),
                ('f', "find file", OpenFilePicker),
                ('l', "log", OpenGitLog),
                ('r', "refresh", Refresh),
                ('T', "next theme", CycleTheme),
                ('q', "quit", Quit),
            ])
            .map(|(key, label, message)| WhichKeyEntry {
                key,
                label,
                message,
            })
            .collect()
    }

    pub fn update(&mut self, msg: Message) -> Result<()> {
        // Don't jump to a definition when the user has gone on with something else
        if self.looking_up.take().is_some() {
            self.status_message = None;
        }
        match msg {
            // ── General ──────────────────────────────────────────────────
            Message::OpenWhichKey => self.which_key = Some(self.build_which_key_entries()),
            Message::CycleTheme => self.handle_cycle_theme(),
            Message::Quit => self.handle_quit(),
            Message::CloseOverlay => self.overlay = Overlay::None,
            Message::Refresh => self.handle_refresh()?,
            Message::AutoRefresh => {
                self.handle_refresh()?;
                self.last_refresh = Instant::now();
            }

            // ── Navigation ───────────────────────────────────────────────
            Message::MoveUp => self.handle_move_up()?,
            Message::MoveDown => self.handle_move_down()?,
            Message::PageUp => self.handle_page(false),
            Message::PageDown => self.handle_page(true),
            Message::ScrollLeft => self.handle_scroll_left(),
            Message::ScrollRight => self.handle_scroll_right(),
            Message::PrevHunk => self.handle_prev_hunk(),
            Message::NextHunk => self.handle_next_hunk(),
            Message::SwitchPanel => {
                // When pressing Enter on a large-file placeholder, load the file
                if self.active_panel == Panel::FileList && self.large_file_skipped.is_some() {
                    self.handle_load_large_file()?;
                } else {
                    self.handle_switch_panel();
                }
            }

            // ── Look up ──────────────────────────────────────────────────
            Message::ToggleBlame => self.handle_toggle_blame(),
            Message::OpenEditor => self.handle_open_editor(),
            Message::GoToDefinition => self.handle_go_to_definition()?,
            Message::GoBack => self.handle_go_back()?,

            // ── Read-only browsers ───────────────────────────────────────
            Message::OpenFilePicker => self.handle_open_file_picker(),
            Message::OpenGitLog => self.handle_open_git_log(),

            Message::ViewCommit => self.handle_view_commit()?,
            Message::CloseCommit => {
                if self.commit.is_some() {
                    self.show_files_of(None)?;
                }
            }

            // ── Review ───────────────────────────────────────────────────
            Message::StartSelect => self.handle_start_select(),
            Message::SelectUp => self.move_selection(-1, false),
            Message::SelectDown => self.move_selection(1, false),
            Message::ExtendUp => self.move_selection(-1, true),
            Message::ExtendDown => self.move_selection(1, true),
            Message::CancelSelect => self.cancel_selection(),
            Message::WriteComment => self.handle_write_comment(),
            Message::OpenCommentList => self.handle_open_comment_list(),
            Message::GoToComment => self.handle_go_to_comment()?,
            Message::EditComment => self.handle_edit_comment(),
            Message::DeleteComment => self.handle_delete_comment(),
            Message::CopyReviewPrompt => self.handle_copy_review_prompt(),
            Message::OpenPromptHistory => self.handle_open_prompt_history(),
            Message::CopySavedPrompt => self.handle_copy_saved_prompt(),
            Message::MarkWorked => self.handle_mark_prompt(prompt_history::WORKED),
            Message::MarkDidNotWork => self.handle_mark_prompt(prompt_history::DID_NOT_WORK),
        }
        Ok(())
    }

    // ── General handlers ─────────────────────────────────────────────────────

    fn handle_cycle_theme(&mut self) {
        let next = Theme::next_theme_name(self.theme.name);
        self.theme = Theme::from_name(next);
        self.highlighter = Highlighter::new(&self.theme.syntax_theme);
        self.status_message = Some(format!("Theme: {next}"));
    }

    fn handle_quit(&mut self) {
        if self.overlay.is_active() {
            self.overlay = Overlay::None;
        } else {
            self.should_quit = true;
        }
    }

    /// The repository can change or vanish under the viewer at any time, so a
    /// failed refresh is shown in the status bar. Returning it would exit the app.
    fn handle_refresh(&mut self) -> Result<()> {
        self.agent_waiting = self.store.is_agent_waiting(self.repo.workdir());
        if let Err(e) = self.refresh() {
            self.refresh_failed = true;
            if self.repo.workdir().exists() {
                // Possibly transient: keep the last good view
                self.status_message = Some(format!("Refresh failed: {e}"));
                return Ok(());
            }
            self.status_message = Some("This worktree no longer exists (Space, q to quit)".into());
            self.commit = None;
            self.file_entries.clear();
            self.selected_index = 0;
            self.active_panel = Panel::FileList;
            return self.load_selected_diff();
        }
        self.load_selected_diff()
    }

    // ── Navigation handlers ──────────────────────────────────────────────────

    fn handle_prev_hunk(&mut self) {
        if let Some(ds) = &mut self.diff_state {
            if ds.hunks.len() < 2 {
                // Nowhere to jump, as in a new file: scroll instead
                ds.scroll = ds.scroll.saturating_sub(1);
            }
            if !ds.hunks.is_empty() && ds.current_hunk > 0 {
                ds.current_hunk -= 1;
                let start = ds.hunks[ds.current_hunk].display_start;
                let offset = ds.viewport_height / 3;
                ds.scroll = start.saturating_sub(offset);
            }
        }
    }

    fn handle_next_hunk(&mut self) {
        if let Some(ds) = &mut self.diff_state {
            if ds.hunks.len() < 2 && ds.scroll + ds.viewport_height < ds.left_lines.len() {
                ds.scroll += 1;
            }
            if !ds.hunks.is_empty() && ds.current_hunk < ds.hunks.len() - 1 {
                ds.current_hunk += 1;
                let start = ds.hunks[ds.current_hunk].display_start;
                let offset = ds.viewport_height / 3;
                ds.scroll = start.saturating_sub(offset);
            }
        }
    }

    fn handle_scroll_left(&mut self) {
        if let Some(ds) = &mut self.diff_state {
            ds.h_scroll = ds.h_scroll.saturating_sub(4);
        }
    }

    fn handle_scroll_right(&mut self) {
        if let Some(ds) = &mut self.diff_state {
            ds.h_scroll += 4;
        }
    }

    fn handle_switch_panel(&mut self) {
        // There is no diff to go to without a file
        if self.active_panel == Panel::FileList
            && self.opened_file.is_none()
            && self.selected_file_entry().is_none()
        {
            return;
        }
        self.active_panel = match self.active_panel {
            Panel::FileList => Panel::DiffView,
            Panel::DiffView => Panel::FileList,
        };
    }

    fn handle_load_large_file(&mut self) -> Result<()> {
        if let Some((path, _, source)) = self.large_file_skipped.take() {
            self.large_file_approved = Some((path, source));
            self.load_selected_diff()?;
        }
        Ok(())
    }

    // ── Blame handlers ───────────────────────────────────────────────────────

    fn handle_toggle_blame(&mut self) {
        if self.show_blame {
            self.show_blame = false;
            self.blame_data = None;
            self.blame_source = None;
            self.status_message = Some("Blame off".into());
        } else if let Some(ds) = &self.diff_state {
            let (path, source) = (ds.file_path.clone(), ds.source);
            self.blame_source = None;
            self.load_blame(&path, source);
            if self.blame_data.is_some() {
                self.show_blame = true;
                self.status_message = Some("Blame on".into());
            }
        } else {
            self.status_message = Some("No file selected for blame".into());
        }
    }

    /// Load blame for the old side of a diff, unless it is already loaded.
    fn load_blame(&mut self, path: &str, source: DiffSource) {
        let at = match source {
            DiffSource::Commit(commit) => self.repo.first_parent(commit),
            _ => self.repo.head_oid(),
        };
        let blame_source = Some((path.to_string(), at));
        if self.blame_source == blame_source {
            return;
        }
        self.blame_source = blame_source;
        self.blame_data = match self.repo.get_blame(path, at) {
            Ok(data) => Some(data),
            Err(e) => {
                self.status_message = Some(format!("Blame failed: {e}"));
                None
            }
        };
    }

    /// Have the main loop open the editor at the selected line.
    fn handle_open_editor(&mut self) {
        let Some(ds) = &self.diff_state else {
            return;
        };
        let file = self.repo.workdir().join(&ds.file_path);
        if !file.exists() {
            self.status_message = Some(format!("{} was deleted", ds.file_path));
            return;
        }
        let row = ds.selection.map_or_else(|| ds.start_row(), |s| s.cursor);
        // Removed lines aren't in the file, so use the closest one that is
        let (before, after) = ds.right_lines.split_at(row);
        let line = after
            .iter()
            .chain(before.iter().rev())
            .find_map(|l| l.line_no);
        self.pending_editor = Some((file, line.unwrap_or(1)));
    }

    // ── Definition handlers ──────────────────────────────────────────────────

    /// Look up the name on the selected line, or let the user choose one.
    fn handle_go_to_definition(&mut self) -> Result<()> {
        let Some(ds) = &self.diff_state else {
            return Ok(());
        };
        let Some(line) = ds.selection.map(|s| &ds.right_lines[s.cursor]) else {
            return Ok(());
        };
        let file = self.repo.workdir().join(&ds.file_path);
        // The server reads the files as they are now. A commit, the staged
        // version, or a removed line can differ from that.
        let is_current = |n| file_line(&file, n).as_deref() == Some(line.source());
        let problem = if lsp::server_name(&file).is_none() {
            Some("Definitions work in Rust, Python, and C/C++ files")
        } else if !line.line_no.is_some_and(is_current) {
            Some("This line is not in the file any more, so it can't be looked up")
        } else {
            None
        };
        if let Some(problem) = problem {
            self.status_message = Some(problem.into());
            return Ok(());
        }
        let mut names = lsp::names(line.source());
        if names.len() > 1 {
            self.status_message = Some("Press the letter of a name (Esc: cancel)".into());
            self.names = Some(names);
            return Ok(());
        }
        match names.pop() {
            Some(name) => self.look_up(name),
            None => {
                self.status_message = Some("No names on this line".into());
                Ok(())
            }
        }
    }

    fn handle_name_event(&mut self, event: &crossterm::event::Event) -> Result<()> {
        use crossterm::event::{Event, KeyCode, KeyModifiers};
        let Event::Key(key) = event else {
            return Ok(());
        };
        let label = match key.code {
            KeyCode::Char(c) if key.modifiers == KeyModifiers::NONE => lsp::LABELS.find(c),
            _ => None,
        };
        self.status_message = None;
        let mut names = self.names.take().unwrap_or_default();
        match label.filter(|&i| i < names.len()) {
            Some(i) => self.look_up(names.swap_remove(i)),
            None => Ok(()),
        }
    }

    fn look_up(&mut self, name: Name) -> Result<()> {
        let Some(ds) = &self.diff_state else {
            return Ok(());
        };
        let Some(line) = ds.selection.map(|s| &ds.right_lines[s.cursor]) else {
            return Ok(());
        };
        let root = self.repo.workdir();
        let file = root.join(&ds.file_path);
        let changed = self.file_entries.iter().map(|e| root.join(&e.path));
        let tracked = self.repo.tracked_files().unwrap_or_default();
        self.status_message = Some(format!(
            "Looking up {} (the first time, {} has to read the project)",
            name.word,
            lsp::server_name(&file).unwrap_or_default()
        ));
        self.lsp.ask(Question {
            text: std::fs::read_to_string(&file)?,
            line: line.line_no.unwrap_or(1) - 1,
            before: line.source()[..name.start].to_string(),
            files: tracked
                .iter()
                .map(|f| root.join(f))
                .chain(changed)
                .collect(),
            file,
        });
        self.looking_up = Some(name.word);
        // Once the server is running, this is all it needs
        self.check_definition(Duration::from_millis(200))
    }

    /// Go to the definition that was asked for, if it has been found.
    pub fn check_definition(&mut self, wait: Duration) -> Result<()> {
        if self.looking_up.is_none() {
            return Ok(());
        }
        let Some(answer) = self.lsp.answer(wait) else {
            return Ok(());
        };
        let name = self.looking_up.take().unwrap_or_default();
        match answer {
            Ok(Some((file, line))) => self.show_definition(&name, &file, line)?,
            Ok(None) => self.status_message = Some(format!("No definition of {name} found")),
            Err(e) => self.status_message = Some(e.to_string()),
        }
        Ok(())
    }

    fn show_definition(&mut self, name: &str, file: &Path, line: usize) -> Result<()> {
        let Some(from) = self.place() else {
            return Ok(());
        };
        // A library's file is outside the repository, and keeps its full path
        let path = file.strip_prefix(self.repo.workdir()).unwrap_or(file);
        let path = path.to_string_lossy().into_owned();
        if from.path == path && from.line == line {
            self.status_message = Some(format!("This is the definition of {name}"));
            return Ok(());
        }
        self.trail.push(from);
        // Prefer the file's changes, unless they are of another version, where
        // the definition is on another line
        let text = file_line(file, line);
        let entries = self.file_entries.iter().enumerate();
        let entries = entries
            .filter(|(_, e)| e.path == path)
            .map(|(i, _)| Some(i));
        for entry in entries.chain([None]).collect::<Vec<_>>() {
            self.show_file(&path, entry)?;
            if self.select_line(line, text.as_deref()) {
                break;
            }
        }
        Ok(())
    }

    /// Whether a definition was looked up that can be gone back from.
    pub fn can_go_back(&self) -> bool {
        !self.trail.is_empty()
    }

    fn handle_go_back(&mut self) -> Result<()> {
        let Some(place) = self.trail.pop() else {
            return Ok(());
        };
        let entry = place
            .entry
            .and_then(|e| self.find_entry(&e.path, &e.status));
        self.show_file(&place.path, entry)?;
        self.select_line(place.line, None);
        Ok(())
    }

    /// The selected line.
    fn place(&self) -> Option<Place> {
        let ds = self.diff_state.as_ref()?;
        Some(Place {
            path: ds.file_path.clone(),
            entry: self.selected_file_entry().cloned(),
            line: ds.right_lines[ds.selection?.cursor].line_no?,
        })
    }

    /// Select a line of the file that is shown. False if it isn't there, or
    /// isn't the expected `text`.
    fn select_line(&mut self, line: usize, text: Option<&str>) -> bool {
        let Some(ds) = &mut self.diff_state else {
            return false;
        };
        let row = ds
            .right_lines
            .iter()
            .position(|l| l.line_no == Some(line) && text.is_none_or(|text| l.source() == text));
        let Some(row) = row else {
            return false;
        };
        ds.selection = Some(Selection {
            anchor: row,
            cursor: row,
        });
        ds.scroll = row.saturating_sub(ds.viewport_height / 3);
        Self::update_current_hunk_from_scroll(ds);
        true
    }

    // ── Review handlers ──────────────────────────────────────────────────────

    /// The keymap for the focused panel, when no overlay is open.
    pub fn panel_context(&self) -> InputContext {
        match self.active_panel {
            Panel::FileList => InputContext::FileList,
            Panel::DiffView if self.is_selecting() => InputContext::Select,
            Panel::DiffView => InputContext::DiffView,
        }
    }

    /// While lines are being selected, auto-refresh is paused so the code
    /// doesn't change under the reviewer.
    pub fn is_selecting(&self) -> bool {
        self.diff_state
            .as_ref()
            .is_some_and(|ds| ds.selection.is_some())
    }

    /// What is selected, such as "src/main.rs:12-14 (4 lines)".
    pub fn selection_label(&self) -> String {
        self.diff_state
            .as_ref()
            .and_then(|ds| Comment::on_rows(ds, ds.selection?.rows()))
            .map(|mut c| {
                // The header already says which commit is shown
                c.commit = None;
                c.label()
            })
            .unwrap_or_default()
    }

    fn handle_start_select(&mut self) {
        // An old message would crowd out the selection keys in the footer
        self.status_message = None;
        let Some(ds) = self
            .diff_state
            .as_mut()
            .filter(|d| !d.left_lines.is_empty())
        else {
            return;
        };
        let row = ds.start_row();
        ds.selection = Some(Selection {
            anchor: row,
            cursor: row,
        });
    }

    fn cancel_selection(&mut self) {
        if let Some(ds) = &mut self.diff_state {
            ds.selection = None;
        }
    }

    fn move_selection(&mut self, delta: isize, extend: bool) {
        let Some(ds) = &mut self.diff_state else {
            return;
        };
        let Some(selection) = &mut ds.selection else {
            return;
        };
        let last = ds.left_lines.len() - 1;
        let row = selection.cursor.saturating_add_signed(delta).min(last);
        selection.cursor = row;
        if !extend {
            selection.anchor = row;
        }
        self.status_message = None;
        // Keep the cursor on screen, and the hunk counter in step with it
        let last_visible_top = (row + 1).saturating_sub(ds.viewport_height);
        ds.scroll = ds.scroll.clamp(last_visible_top, row);
        let in_hunk = |h: &Hunk| (h.display_start..h.display_end).contains(&row);
        if let Some(i) = ds.hunks.iter().position(in_hunk) {
            ds.current_hunk = i;
        }
    }

    fn handle_page(&mut self, down: bool) {
        let Some(ds) = &mut self.diff_state else {
            return;
        };
        let page = ds.viewport_height.saturating_sub(1).max(1);
        if ds.selection.is_some() {
            let page = page as isize;
            self.move_selection(if down { page } else { -page }, false);
        } else {
            ds.scroll = if down {
                // Don't page past the end of the file
                let last_page = ds.left_lines.len().saturating_sub(ds.viewport_height);
                (ds.scroll + page).min(last_page.max(ds.scroll))
            } else {
                ds.scroll.saturating_sub(page)
            };
            Self::update_current_hunk_from_scroll(ds);
        }
    }

    fn handle_write_comment(&mut self) {
        let comment = self
            .diff_state
            .as_ref()
            .and_then(|ds| Comment::on_rows(ds, ds.selection?.rows()));
        self.draft = comment.map(CommentDraft::new);
    }

    /// Whether typing goes to a text field, or chooses a name, instead of
    /// going to the keymap.
    pub fn is_typing(&self) -> bool {
        self.draft.is_some()
            || self.names.is_some()
            || matches!(self.overlay, Overlay::FilePicker(_))
    }

    /// Handle terminal input for the comment box, the file picker, or the
    /// letters on names.
    pub fn handle_text_event(&mut self, event: &crossterm::event::Event) -> Result<()> {
        if self.draft.is_some() {
            self.handle_draft_event(event);
        } else if self.names.is_some() {
            self.handle_name_event(event)?;
        } else if let Overlay::FilePicker(state) = &mut self.overlay {
            match state.handle_event(event) {
                PickerAction::Continue => {}
                PickerAction::Cancel => self.overlay = Overlay::None,
                PickerAction::Open(path) => {
                    self.overlay = Overlay::None;
                    self.open_file(path)?;
                }
            }
        }
        Ok(())
    }

    fn handle_open_file_picker(&mut self) {
        match self.repo.tracked_files() {
            Ok(tracked) => {
                let changed = self.file_entries.iter().map(|e| e.path.clone()).collect();
                self.overlay = Overlay::FilePicker(FilePickerState::new(changed, tracked));
            }
            Err(e) => self.status_message = Some(format!("Cannot list files: {e}")),
        }
    }

    /// Show a file, whether or not it has changes.
    fn open_file(&mut self, path: String) -> Result<()> {
        let entry = self.file_entries.iter().position(|e| e.path == path);
        self.show_file(&path, entry)
    }

    /// Show the changes of a file in the list, or without an `entry` the file
    /// as it is now.
    fn show_file(&mut self, path: &str, entry: Option<usize>) -> Result<()> {
        self.status_message = None;
        self.opened_file = entry.is_none().then(|| path.to_string());
        self.selected_index = entry.unwrap_or(self.selected_index);
        self.load_selected_diff()?;
        // The large-file notice is answered from the file list
        self.active_panel = if self.large_file_skipped.is_some() {
            Panel::FileList
        } else {
            Panel::DiffView
        };
        Ok(())
    }

    fn handle_draft_event(&mut self, event: &crossterm::event::Event) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        match draft.handle_event(event) {
            DraftAction::Continue => {}
            DraftAction::Cancel => self.draft = None,
            DraftAction::Save => self.save_draft(),
        }
    }

    fn save_draft(&mut self) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        let mut comment = draft.comment.clone();
        comment.text = draft.input.to_string().trim().to_string();
        let replaces = draft.replaces.clone();
        let saved = self.change_comments(|comments| {
            match comments
                .iter_mut()
                .find(|c| Some(&**c) == replaces.as_ref())
            {
                Some(old) => *old = comment,
                None => comments.push(comment),
            }
        });
        match saved {
            Ok(()) => {
                self.cancel_selection();
                self.status_message = Some(format!(
                    "Comment saved, {} to send (Space, p: send review)",
                    self.comments.len()
                ));
            }
            // Keep the box open, so the text isn't lost
            Err(e) => {
                self.draft = Some(draft);
                self.status_message = Some(format!("Comment not saved: {e}"));
            }
        }
    }

    fn load_comments(&mut self) {
        self.agent_waiting = self.store.is_agent_waiting(self.repo.workdir());
        self.comments = match self.store.pending(self.repo.workdir()) {
            Ok(comments) => comments,
            Err(e) => {
                self.status_message = Some(format!("Cannot load review comments: {e}"));
                Vec::new()
            }
        };
    }

    /// Change the unsent comments. Works on what is on disk, since the same
    /// worktree may be open in another stage-rs.
    fn change_comments(&mut self, change: impl FnOnce(&mut Vec<Comment>)) -> Result<()> {
        let mut comments = self.store.pending(self.repo.workdir())?;
        change(&mut comments);
        self.store.save_pending(self.repo.workdir(), &comments)?;
        self.comments = comments;
        Ok(())
    }

    fn handle_open_comment_list(&mut self) {
        if self.comments.is_empty() {
            self.status_message = Some(NO_COMMENTS.into());
        } else {
            self.overlay = Overlay::CommentList { selected: 0 };
        }
    }

    fn selected_comment(&self) -> Option<&Comment> {
        match self.overlay {
            Overlay::CommentList { selected } => self.comments.get(selected),
            _ => None,
        }
    }

    /// Open the file a comment is on, scrolled to the commented lines.
    fn handle_go_to_comment(&mut self) -> Result<()> {
        let Some(comment) = self.selected_comment().cloned() else {
            return Ok(());
        };
        let commit = match &comment.commit {
            None => None,
            Some(hash) => match self.repo.find_commit(hash) {
                Ok(commit) => Some(commit),
                Err(e) => {
                    self.status_message = Some(format!("Cannot open the commit: {e}"));
                    return Ok(());
                }
            },
        };
        self.overlay = Overlay::None;
        if commit.as_ref().map(|c| c.oid) != self.commit.as_ref().map(|c| c.oid) {
            self.show_files_of(commit)?;
        }
        self.open_file(comment.path.clone())?;
        if let Some(ds) = &mut self.diff_state {
            let row = (0..ds.left_lines.len()).find(|&row| comment.covers(ds, row));
            match row {
                Some(row) => {
                    ds.scroll = row.saturating_sub(ds.viewport_height / 3);
                    Self::update_current_hunk_from_scroll(ds);
                }
                None => {
                    self.status_message = Some("The commented lines have changed".into());
                }
            }
        }
        Ok(())
    }

    fn handle_edit_comment(&mut self) {
        if let Some(comment) = self.selected_comment().cloned() {
            self.overlay = Overlay::None;
            self.draft = Some(CommentDraft::edit(comment));
        }
    }

    fn handle_delete_comment(&mut self) {
        let Some(comment) = self.selected_comment().cloned() else {
            return;
        };
        if let Err(e) = self.change_comments(|comments| comments.retain(|c| *c != comment)) {
            self.status_message = Some(format!("Comment not deleted: {e}"));
            return;
        }
        if self.comments.is_empty() {
            self.overlay = Overlay::None;
        } else if let Overlay::CommentList { selected } = &mut self.overlay {
            *selected = (*selected).min(self.comments.len() - 1);
        }
    }

    /// Send all comments as one prompt, and move them from the unsent list to
    /// the history. It goes to the agent if one is waiting, even without
    /// comments so that the agent can go on, and to the clipboard if not.
    /// Then, without new comments, copy the last prompt again: something else
    /// may have replaced it on the clipboard.
    fn handle_copy_review_prompt(&mut self) {
        let worktree = review::worktree_name(self.repo.workdir());
        // The last refresh may be a while ago
        self.agent_waiting = self.store.is_agent_waiting(self.repo.workdir());
        if self.comments.is_empty() && !self.agent_waiting {
            self.status_message = Some(match self.store.last_prompt(self.repo.workdir()) {
                Ok(last) => last.map_or(NO_COMMENTS.into(), |last| self.copy_again(&last)),
                Err(e) => format!("Cannot load prompts: {e}"),
            });
            return;
        }
        let sent = self.comments.clone();
        let prompt = review::build_prompt(&sent, &worktree, &self.branch_name);
        let head = self.repo.head_oid().map(|oid| oid.to_string());
        let meta = [
            ("worktree", worktree.as_str()),
            ("branch", self.branch_name.as_str()),
            ("head", head.as_deref().unwrap_or_default()),
            ("comments", &sent.len().to_string()),
        ];
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let saved = match self.store.save_prompt(&prompt, &meta, now) {
            Ok(saved) => saved,
            Err(e) => {
                self.status_message = Some(format!("Prompt not saved: {e}"));
                return;
            }
        };
        let count = review::count_label(sent.len());
        let handed_over = if std::mem::take(&mut self.agent_waiting) {
            self.store
                .release_agent(self.repo.workdir())
                .map(|()| match sent.len() {
                    0 => "Told the agent you have no comments".to_string(),
                    _ => format!("Sent {count} to the agent"),
                })
        } else {
            (self.clipboard)(&prompt)
                .map(|()| format!("Copied a prompt with {count} (Space p: copy again)"))
        };
        self.overlay = Overlay::None;
        self.status_message = Some(match handed_over {
            Ok(message) => message,
            Err(e) => format!("{e}. The prompt is in {}", saved.file.display()),
        });
        if let Err(e) = self.change_comments(|comments| comments.retain(|c| !sent.contains(c))) {
            self.status_message = Some(format!("Sent comments not cleared: {e}"));
        }
    }

    fn handle_open_prompt_history(&mut self) {
        match PromptHistoryState::open(&self.store) {
            Ok(Some(state)) => self.overlay = Overlay::PromptHistory(state),
            Ok(None) => self.status_message = Some("No prompts sent yet".into()),
            Err(e) => self.status_message = Some(format!("Cannot load prompts: {e}")),
        }
    }

    fn handle_copy_saved_prompt(&mut self) {
        let Overlay::PromptHistory(state) = &self.overlay else {
            return;
        };
        if let Some(entry) = state.selected_entry() {
            self.status_message = Some(self.copy_again(entry));
        }
    }

    /// Copy a prompt that was sent before. Returns what to tell the user.
    fn copy_again(&self, saved: &SavedPrompt) -> String {
        let count = saved.get("comments").parse().unwrap_or(0);
        match (self.clipboard)(&saved.prompt) {
            Ok(()) => format!(
                "Copied the prompt with {} again",
                review::count_label(count)
            ),
            Err(e) => format!("{e}. The prompt is in {}", saved.file.display()),
        }
    }

    fn handle_mark_prompt(&mut self, result: &str) {
        if let Overlay::PromptHistory(state) = &mut self.overlay {
            if let Err(e) = state.toggle_result(&self.store, result) {
                self.status_message = Some(format!("Result not saved: {e}"));
            }
        }
    }

    // ── Browser handlers ─────────────────────────────────────────────────────

    fn handle_open_git_log(&mut self) {
        match self.repo.get_log(100) {
            Ok(entries) => {
                // Continue from the commit that was opened last
                let viewed = self.commit.as_ref().map(|c| c.oid);
                let selected = entries.iter().position(|e| Some(e.oid) == viewed);
                self.overlay = Overlay::GitLog {
                    entries,
                    selected: selected.unwrap_or(0),
                };
            }
            Err(e) => {
                self.status_message = Some(format!("Log failed: {e}"));
            }
        }
    }

    fn handle_view_commit(&mut self) -> Result<()> {
        let Overlay::GitLog { entries, selected } = &self.overlay else {
            return Ok(());
        };
        let commit = entries.get(*selected).cloned();
        self.show_files_of(commit)
    }

    /// Fill the file list with a commit's files, or with the uncommitted
    /// changes.
    fn show_files_of(&mut self, commit: Option<LogEntry>) -> Result<()> {
        let files = match &commit {
            Some(commit) => self.repo.get_commit_files(commit.oid),
            None => self.repo.get_file_statuses(),
        };
        let files = match files {
            Ok(files) => files,
            Err(e) => {
                self.status_message = Some(format!("Cannot list files: {e}"));
                return Ok(());
            }
        };
        // Back from a commit, stay on the file if it has changed again
        let same_file = match (&commit, self.selected_file_entry()) {
            (None, Some(entry)) => files.iter().position(|f| f.path == entry.path),
            _ => None,
        };
        self.commit = commit;
        self.file_entries = files;
        self.selected_index = same_file.unwrap_or(0);
        self.opened_file = None;
        self.overlay = Overlay::None;
        self.active_panel = Panel::FileList;
        self.status_message = None;
        self.load_selected_diff()
    }

    fn handle_move_up(&mut self) -> Result<()> {
        match &mut self.overlay {
            Overlay::GitLog { selected, .. }
            | Overlay::CommentList { selected }
            | Overlay::PromptHistory(PromptHistoryState { selected, .. }) => {
                if *selected > 0 {
                    *selected -= 1;
                }
                return Ok(());
            }
            // Gets its keys through handle_text_event
            Overlay::FilePicker(_) => return Ok(()),
            Overlay::None => {}
        }

        if self.active_panel == Panel::FileList {
            return self.select_next_file(false);
        }
        if let Some(ds) = &mut self.diff_state {
            ds.scroll = ds.scroll.saturating_sub(1);
            Self::update_current_hunk_from_scroll(ds);
        }
        Ok(())
    }

    fn handle_move_down(&mut self) -> Result<()> {
        match &mut self.overlay {
            Overlay::GitLog { entries, selected } => {
                if *selected < entries.len().saturating_sub(1) {
                    *selected += 1;
                }
                return Ok(());
            }
            Overlay::CommentList { selected } => {
                if *selected < self.comments.len().saturating_sub(1) {
                    *selected += 1;
                }
                return Ok(());
            }
            Overlay::PromptHistory(PromptHistoryState { entries, selected }) => {
                if *selected < entries.len().saturating_sub(1) {
                    *selected += 1;
                }
                return Ok(());
            }
            Overlay::FilePicker(_) => return Ok(()),
            Overlay::None => {}
        }

        if self.active_panel == Panel::FileList {
            return self.select_next_file(true);
        }
        if let Some(ds) = &mut self.diff_state {
            if ds.scroll < ds.max_scroll {
                ds.scroll += 1;
            }
            Self::update_current_hunk_from_scroll(ds);
        }
        Ok(())
    }

    /// Move in the file list, around the ends. From a file that isn't in the
    /// list, go back to the one that was selected.
    fn select_next_file(&mut self, down: bool) -> Result<()> {
        let count = self.file_entries.len();
        if self.opened_file.take().is_none() && count > 0 {
            let step = if down { 1 } else { count - 1 };
            self.selected_index = (self.selected_index + step) % count;
        }
        self.load_selected_diff()
    }

    fn refresh(&mut self) -> Result<()> {
        if self.commit.is_some() {
            // The files of a commit stay the same, but the worktree can vanish
            ensure!(self.repo.workdir().exists(), "the worktree is gone");
            self.branch_name = self.repo.branch_name();
            return Ok(());
        }
        // Track the selection by file rather than position: staging or
        // committing reorders the list, and the viewer should stay put.
        let prev = self
            .file_entries
            .get(self.selected_index)
            .map(|e| (e.path.clone(), e.status.clone()));
        self.file_entries = self.repo.get_file_statuses()?;
        if std::mem::take(&mut self.refresh_failed) {
            self.status_message = None;
        }
        self.branch_name = self.repo.branch_name();
        if let Some((path, status)) = prev {
            if let Some(idx) = self.find_entry(&path, &status) {
                self.selected_index = idx;
                return Ok(());
            }
        }
        let last = self.file_entries.len().saturating_sub(1);
        self.selected_index = self.selected_index.min(last);
        Ok(())
    }

    /// Where a file is in the list now.
    fn find_entry(&self, path: &str, status: &FileStatus) -> Option<usize> {
        let mut entries = self.file_entries.iter();
        let same_entry = entries.position(|e| e.path == path && e.status == *status);
        // A file that moved sections (e.g. unstaged → staged) is still the same file
        same_entry.or_else(|| self.file_entries.iter().position(|e| e.path == path))
    }

    /// Update current_hunk to the hunk nearest the top visible area during scroll.
    fn update_current_hunk_from_scroll(ds: &mut DiffState) {
        // Use 1/3 offset only when there's room to scroll up; otherwise use the
        // actual top of the viewport so early hunks in short files aren't skipped.
        let offset = ds.viewport_height / 3;
        let focus_line = if ds.scroll >= offset {
            ds.scroll + offset
        } else {
            ds.scroll
        };
        // Find the hunk that contains focus_line, or the nearest one after it
        for (i, hunk) in ds.hunks.iter().enumerate() {
            if focus_line < hunk.display_end {
                ds.current_hunk = i;
                return;
            }
        }
        // Past all hunks — select the last one
        if !ds.hunks.is_empty() {
            ds.current_hunk = ds.hunks.len() - 1;
        }
    }

    /// Estimate the size of a file for the large-file check.
    fn estimate_file_size(&self, path: &str, source: DiffSource) -> u64 {
        match source {
            DiffSource::Staged => {
                let index = self.repo.repo.index().ok();
                let entry = index.and_then(|index| index.get_path(Path::new(path), 0));
                entry.map_or(0, |entry| entry.file_size as u64)
            }
            DiffSource::Commit(commit) => self.repo.commit_file_size(commit, path),
            DiffSource::WorkingTree => std::fs::symlink_metadata(self.repo.workdir().join(path))
                .map_or(0, |metadata| metadata.len()),
        }
    }

    fn load_selected_diff(&mut self) -> Result<()> {
        self.large_file_skipped = None;
        let (path, source) = if let Some(path) = &self.opened_file {
            (path.clone(), DiffSource::WorkingTree)
        } else if let Some(entry) = self.selected_file_entry() {
            let source = match (&self.commit, &entry.status) {
                (Some(commit), _) => DiffSource::Commit(commit.oid),
                (None, FileStatus::Staged(_)) => DiffSource::Staged,
                _ => DiffSource::WorkingTree,
            };
            (entry.path.clone(), source)
        } else {
            // Nothing selected (e.g. every change was committed) — drop stale views
            self.diff_state = None;
            return Ok(());
        };

        if self.show_blame {
            self.load_blame(&path, source);
        }

        // Check file size before loading to avoid freezing on huge files. The
        // approval lasts until another file is opened.
        let approved = self.large_file_approved.take() == Some((path.clone(), source));
        let file_size = self.estimate_file_size(&path, source);
        if approved {
            self.large_file_approved = Some((path.clone(), source));
        } else if file_size > LARGE_FILE_THRESHOLD {
            self.diff_state = None;
            self.large_file_skipped = Some((path, file_size, source));
            return Ok(());
        }

        match self.repo.get_diff_content(&path, source) {
            Ok((old, new)) => {
                let mut hasher = DefaultHasher::new();
                (&old, &new).hash(&mut hasher);
                let content_hash = hasher.finish();
                // Auto-refresh gets here every 2s; diffing is the slow part
                if self.diff_state.as_ref().is_some_and(|ds| {
                    ds.content_hash == content_hash && ds.file_path == path && ds.source == source
                }) {
                    return Ok(());
                }
                let (left_lines, right_lines, hunks) = git::compute_diff(&old, &new);
                let max_scroll = left_lines.len().max(right_lines.len());
                // Preserve scroll position when reloading the same file
                let prev = self
                    .diff_state
                    .as_ref()
                    .filter(|ds| ds.file_path == path && ds.source.commit() == source.commit());
                let prev_hunk = prev
                    .map(|ds| ds.current_hunk.min(hunks.len().saturating_sub(1)))
                    .unwrap_or(0);
                let prev_viewport = prev.map(|ds| ds.viewport_height).unwrap_or(24);
                let prev_h_scroll = prev.map(|ds| ds.h_scroll).unwrap_or(0);
                let prev_scroll = prev.map(|ds| ds.scroll);
                let offset = prev_viewport / 3;
                let scroll = prev_scroll.map(|s| s.min(max_scroll)).unwrap_or_else(|| {
                    hunks
                        .get(prev_hunk)
                        .map(|h| h.display_start.saturating_sub(offset))
                        .unwrap_or(0)
                });
                self.diff_state = Some(DiffState {
                    file_path: path,
                    left_lines,
                    right_lines,
                    hunks,
                    current_hunk: prev_hunk,
                    scroll,
                    max_scroll,
                    viewport_height: prev_viewport,
                    source,
                    h_scroll: prev_h_scroll,
                    content_hash,
                    selection: None,
                });
            }
            Err(_) => {
                self.diff_state = None;
                self.status_message = Some(format!("Cannot diff: {path}"));
            }
        }
        Ok(())
    }
}

/// A line of a file on disk, counted from 1.
fn file_line(file: &Path, line: usize) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    text.split('\n').nth(line.checked_sub(1)?).map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    fn select_path(app: &mut App, path: &str) {
        app.selected_index = app
            .file_entries
            .iter()
            .position(|e| e.path == path)
            .unwrap_or_else(|| panic!("{path} not in file list"));
        app.load_selected_diff().unwrap();
    }

    fn right_side_text(app: &App) -> Vec<String> {
        app.diff_state
            .as_ref()
            .expect("diff loaded")
            .right_lines
            .iter()
            .map(|l| l.content.clone())
            .collect()
    }

    /// Put `hello.txt` into a conflicted merge: HEAD writes "ours", the
    /// `feature` branch writes "theirs", and HEAD merges `feature`.
    fn make_conflict(tr: &TestRepo) {
        let base = tr.repo.head().unwrap().peel_to_commit().unwrap();

        // Commit "theirs" on feature without touching the workdir
        let blob = tr.repo.blob(b"theirs\n").unwrap();
        let mut builder = tr.repo.treebuilder(Some(&base.tree().unwrap())).unwrap();
        builder.insert("hello.txt", blob, 0o100644).unwrap();
        let tree = tr.repo.find_tree(builder.write().unwrap()).unwrap();
        let sig = git2::Signature::now("Test User", "test@example.com").unwrap();
        tr.repo
            .commit(
                Some("refs/heads/feature"),
                &sig,
                &sig,
                "theirs",
                &tree,
                &[&base],
            )
            .unwrap();

        tr.add_and_commit("hello.txt", "ours\n", "ours");

        let feature = tr.repo.find_reference("refs/heads/feature").unwrap();
        let theirs = tr.repo.reference_to_annotated_commit(&feature).unwrap();
        tr.repo.merge(&[&theirs], None, None).unwrap();
    }

    // ── Overlay ──

    #[test]
    fn test_overlay_is_active() {
        assert!(!Overlay::None.is_active());
        assert!(Overlay::GitLog {
            entries: Vec::new(),
            selected: 0,
        }
        .is_active());
    }

    // ── update_current_hunk_from_scroll ──

    fn make_diff_state_with_hunks() -> DiffState {
        DiffState {
            file_path: String::new(),
            left_lines: Vec::new(),
            right_lines: Vec::new(),
            hunks: vec![
                git::Hunk {
                    display_start: 5,
                    display_end: 10,
                },
                git::Hunk {
                    display_start: 20,
                    display_end: 25,
                },
                git::Hunk {
                    display_start: 40,
                    display_end: 50,
                },
            ],
            current_hunk: 0,
            scroll: 0,
            max_scroll: 1000,
            viewport_height: 30,
            source: DiffSource::WorkingTree,
            h_scroll: 0,
            content_hash: 0,
            selection: None,
        }
    }

    #[test]
    fn test_update_current_hunk_from_scroll() {
        let mut ds = make_diff_state_with_hunks();
        // With viewport=30, offset=10, scroll=6: focus_line = 6 (since 6 < 10)
        // focus_line 6 is inside hunk 0 (5..10)
        ds.scroll = 6;
        App::update_current_hunk_from_scroll(&mut ds);
        assert_eq!(ds.current_hunk, 0);

        // scroll=15, offset=10: focus_line = 15+10 = 25, past hunk 1 (20..25), so hunk 2
        ds.scroll = 15;
        App::update_current_hunk_from_scroll(&mut ds);
        assert_eq!(ds.current_hunk, 2);
    }

    #[test]
    fn test_update_current_hunk_past_all() {
        let mut ds = make_diff_state_with_hunks();
        ds.scroll = 100;
        App::update_current_hunk_from_scroll(&mut ds);
        assert_eq!(ds.current_hunk, 2); // last hunk
    }

    // ── App::update() round-trip tests ──

    #[test]
    fn test_update_quit_closes_overlay() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.update(Message::OpenGitLog).unwrap();
        assert!(app.overlay.is_active());
        app.update(Message::Quit).unwrap();
        assert!(!app.overlay.is_active());
        assert!(!app.should_quit);
    }

    #[test]
    fn test_update_quit_exits() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.update(Message::Quit).unwrap();
        assert!(app.should_quit);
    }

    #[test]
    fn test_update_switch_panel() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "changed\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        assert_eq!(app.active_panel, Panel::FileList);
        app.update(Message::SwitchPanel).unwrap();
        assert_eq!(app.active_panel, Panel::DiffView);
        app.update(Message::SwitchPanel).unwrap();
        assert_eq!(app.active_panel, Panel::FileList);
    }

    // ── Picking up changes made outside the viewer ──

    #[test]
    fn test_auto_refresh_picks_up_new_file() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        assert!(app.file_entries.is_empty());

        tr.write_file("agent.txt", "written by agent\n");
        app.update(Message::AutoRefresh).unwrap();

        assert!(app.file_entries.iter().any(|e| e.path == "agent.txt"));
    }

    #[test]
    fn test_auto_refresh_reloads_open_diff() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "first edit\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");
        assert!(right_side_text(&app).contains(&"first edit".to_string()));

        tr.write_file("hello.txt", "second edit\n");
        app.update(Message::AutoRefresh).unwrap();

        assert!(right_side_text(&app).contains(&"second edit".to_string()));
    }

    #[test]
    fn test_selection_follows_file_when_it_gets_staged() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.txt", "a\n", "add a");
        tr.add_and_commit("b.txt", "b\n", "add b");
        tr.write_file("a.txt", "a changed\n");
        tr.write_file("b.txt", "b changed\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "a.txt");

        // Staging a.txt moves it below b.txt in the list
        let mut index = tr.repo.index().unwrap();
        index.add_path(Path::new("a.txt")).unwrap();
        index.write().unwrap();
        app.update(Message::AutoRefresh).unwrap();

        let entry = app.selected_file_entry().unwrap();
        assert_eq!(entry.path, "a.txt");
        assert!(matches!(entry.status, FileStatus::Staged(_)));
        let ds = app.diff_state.as_ref().unwrap();
        assert_eq!(ds.file_path, "a.txt");
        assert_eq!(ds.source, DiffSource::Staged);
    }

    #[test]
    fn test_refresh_clears_diff_after_everything_is_committed() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "changed\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");
        assert!(app.diff_state.is_some());

        tr.add_and_commit("hello.txt", "changed\n", "agent commit");
        app.update(Message::Refresh).unwrap();

        assert!(app.file_entries.is_empty());
        assert!(app.diff_state.is_none());
    }

    #[test]
    fn test_viewed_worktree_deleted_keeps_running() {
        // `rm -rf` leaves git's metadata behind, `git worktree remove` doesn't
        for remove_metadata in [false, true] {
            let tr = TestRepo::with_initial_commit();
            let (_dir, wt_path) = tr.add_worktree("feature-wt");
            std::fs::write(wt_path.join("agent.txt"), "agent work\n").unwrap();
            let mut app = App::new(&wt_path.to_string_lossy()).unwrap();
            select_path(&mut app, "agent.txt");
            app.update(Message::SwitchPanel).unwrap();

            std::fs::remove_dir_all(&wt_path).unwrap();
            if remove_metadata {
                let wt = tr.repo.find_worktree("feature-wt").unwrap();
                wt.prune(None).unwrap();
            }
            app.update(Message::AutoRefresh).unwrap();

            assert!(!app.should_quit);
            assert!(app.file_entries.is_empty());
            assert!(app.diff_state.is_none());
            let msg = app.status_message.as_deref().unwrap();
            assert!(msg.contains("no longer exists"), "{msg}");
        }
    }

    #[test]
    fn test_failed_refresh_keeps_view_until_it_recovers() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "changed\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");
        let head_path = tr.repo.path().join("HEAD");
        let good_head = std::fs::read(&head_path).unwrap();

        std::fs::write(&head_path, "not a ref").unwrap();
        app.update(Message::AutoRefresh).unwrap();

        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.starts_with("Refresh failed"), "{msg}");
        assert_eq!(app.selected_file_entry().unwrap().path, "hello.txt");
        assert!(right_side_text(&app).contains(&"changed".to_string()));

        std::fs::write(&head_path, good_head).unwrap();
        app.update(Message::AutoRefresh).unwrap();

        assert_eq!(app.status_message, None);
        assert_eq!(app.selected_file_entry().unwrap().path, "hello.txt");
    }

    #[test]
    fn test_large_file_stays_open_across_refresh() {
        let tr = TestRepo::with_initial_commit();
        let line = "a line of agent output\n";
        let big = line.repeat(LARGE_FILE_THRESHOLD as usize / line.len() + 1);
        tr.write_file("big.txt", &big);
        let mut app = App::new(&tr.path_str()).unwrap();
        assert!(app.large_file_skipped.is_some(), "asks before loading");

        app.update(Message::SwitchPanel).unwrap();
        app.update(Message::AutoRefresh).unwrap();
        assert!(app.large_file_skipped.is_none());
        assert!(app.diff_state.is_some());

        // Still picks up changes
        tr.write_file("big.txt", &format!("{big}the last line\n"));
        app.update(Message::AutoRefresh).unwrap();
        assert_eq!(right_side_text(&app).last().unwrap(), "the last line");
    }

    #[test]
    fn test_large_file_notice_goes_away_with_its_file() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("big.txt", &"x".repeat(LARGE_FILE_THRESHOLD as usize + 1));
        tr.write_file("small.txt", "x\n");

        let mut app = App::new(&tr.path_str()).unwrap();
        assert!(app.large_file_skipped.is_some());
        app.update(Message::MoveDown).unwrap();
        assert!(app.large_file_skipped.is_none(), "moved to another file");

        app.update(Message::MoveUp).unwrap();
        assert!(app.large_file_skipped.is_some());
        std::fs::remove_file(tr.workdir().join("big.txt")).unwrap();
        app.update(Message::AutoRefresh).unwrap();
        assert!(app.large_file_skipped.is_none(), "file deleted");
    }

    #[test]
    fn test_file_list_wraps_and_returns_from_an_opened_file() {
        let tr = TestRepo::with_initial_commit();
        for name in ["a.txt", "b.txt", "c.txt"] {
            tr.write_file(name, name);
        }
        let mut app = App::new(&tr.path_str()).unwrap();
        let selected = |app: &App| app.selected_file_entry().map(|e| e.path.clone());
        let mut press = |message, expected: &str| {
            app.update(message).unwrap();
            assert_eq!(selected(&app).as_deref(), Some(expected), "{message:?}");
            assert_eq!(app.diff_state.as_ref().unwrap().file_path, expected);
        };
        use Message::*;
        press(MoveUp, "c.txt");
        press(MoveDown, "a.txt");
        press(MoveDown, "b.txt");

        // hello.txt has no changes, so it isn't in the list
        app.open_file("hello.txt".into()).unwrap();
        assert_eq!(selected(&app), None);
        std::fs::remove_file(tr.workdir().join("a.txt")).unwrap();
        update_all(&mut app, &[AutoRefresh, SwitchPanel, MoveDown]);
        assert_eq!(selected(&app).as_deref(), Some("b.txt"), "back to it");
    }

    #[test]
    fn test_first_change_is_shown_without_a_key_press() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        update_all(&mut app, &[Message::MoveDown, Message::SwitchPanel]);
        assert_eq!(app.active_panel, Panel::FileList, "nothing to go to");

        tr.write_file("agent.txt", "new\n");
        app.update(Message::AutoRefresh).unwrap();
        assert_eq!(right_side_text(&app), ["new"]);
    }

    #[test]
    fn test_blame_follows_commits_and_reports_errors() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "hello\nedit\n");
        tr.write_file("untracked.txt", "no history\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");
        app.update(Message::ToggleBlame).unwrap();
        assert_eq!(app.blame_data.as_ref().unwrap().len(), 1);

        tr.add_and_commit("hello.txt", "hello\nedit\n", "agent commit");
        tr.write_file("hello.txt", "hello\nedit\nmore\n");
        app.update(Message::AutoRefresh).unwrap();

        let head = tr.repo.head().unwrap().target().unwrap().to_string();
        let blame = app.blame_data.as_ref().unwrap();
        assert_eq!(blame.len(), 2);
        assert!(head.starts_with(&blame[1].hash));

        select_path(&mut app, "untracked.txt");
        assert!(app.blame_data.is_none());
        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.starts_with("Blame failed"), "{msg}");
    }

    #[test]
    fn test_finding_a_changed_file_selects_it_in_the_list() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("first.txt", "first\n");
        tr.write_file("second.txt", "second\n");
        let mut app = App::new(&tr.path_str()).unwrap();

        app.update(Message::OpenFilePicker).unwrap();
        use crossterm::event::{Event, KeyCode, KeyEvent};
        for code in ['s', 'e', 'c']
            .map(KeyCode::Char)
            .into_iter()
            .chain([KeyCode::Enter])
        {
            app.handle_text_event(&Event::Key(KeyEvent::from(code)))
                .unwrap();
        }

        assert_eq!(app.selected_file_entry().unwrap().path, "second.txt");
        assert_eq!(app.active_panel, Panel::DiffView);
        assert_eq!(right_side_text(&app), ["second"]);
    }

    #[test]
    fn test_conflicted_file_shows_a_diff_with_its_markers() {
        let tr = TestRepo::with_initial_commit();
        make_conflict(&tr);
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");

        let ds = app.diff_state.as_ref().unwrap();
        assert!(ds.left_lines.iter().any(|l| l.content == "ours"));
        let right = right_side_text(&app);
        assert!(right.iter().any(|l| l.starts_with("<<<<<<<")), "{right:?}");
        assert!(right.contains(&"theirs".to_string()));

        // Resolved on disk but not yet staged: still a conflict entry in git
        tr.write_file("hello.txt", "resolved\n");
        app.update(Message::AutoRefresh).unwrap();
        assert!(right_side_text(&app).contains(&"resolved".to_string()));
    }

    #[test]
    fn test_open_editor_at_the_selected_line() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "one\ntwo\nthree\n", "add");
        tr.add_and_commit("gone.rs", "x\n", "add");
        tr.write_file("a.rs", "new\none\nthree\n");
        std::fs::remove_file(tr.workdir().join("gone.rs")).unwrap();
        let mut app = App::new(&tr.path_str()).unwrap();
        let mut line_after = |messages: &[Message]| {
            update_all(&mut app, messages);
            let (file, line) = app.pending_editor.take().unwrap();
            assert_eq!(file, tr.workdir().join("a.rs"));
            line
        };

        // Rows: +new, one, -two, three
        use Message::*;
        assert_eq!(line_after(&[SwitchPanel, OpenEditor]), 1);
        assert_eq!(line_after(&[StartSelect, SelectDown, OpenEditor]), 2);
        assert_eq!(line_after(&[SelectDown, OpenEditor]), 3, "removed line");
        assert!(
            app.is_selecting(),
            "the selection is still there afterwards"
        );

        select_path(&mut app, "gone.rs");
        app.update(OpenEditor).unwrap();
        assert!(app.pending_editor.is_none());
        assert_eq!(app.status_message.as_deref(), Some("gone.rs was deleted"));
    }

    // ── Review ──

    thread_local! {
        /// What the last `review_app` on this test's thread copied
        static COPIED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }

    fn no_clipboard(_: &str) -> Result<()> {
        Err(color_eyre::eyre::eyre!("No clipboard tool found"))
    }

    /// An app viewing `path`, with its reviews kept in `data`.
    fn review_app(path: &str, data: &tempfile::TempDir) -> App {
        let mut app = App::new(path).unwrap();
        app.store = Store::at(data.path().to_path_buf());
        app.clipboard = |text| {
            COPIED.set(text.into());
            Ok(())
        };
        app.load_comments();
        app
    }

    fn write_comment(app: &mut App, text: &str) {
        app.update(Message::WriteComment).unwrap();
        type_and_save(app, text);
    }

    fn type_and_save(app: &mut App, text: &str) {
        use crossterm::event::{Event, KeyCode, KeyModifiers};
        app.handle_draft_event(&Event::Paste(text.into()));
        let enter = crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.handle_draft_event(&Event::Key(enter));
    }

    fn update_all(app: &mut App, messages: &[Message]) {
        for msg in messages {
            app.update(*msg).unwrap();
        }
    }

    #[test]
    fn test_review_from_selection_to_prompt_history() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "one\ntwo\nthree\nfour\n", "add a");
        tr.write_file("a.rs", "one\nTWO\n\tnew\nthree\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);

        // Rows: one, -two, +TWO, +new, three, -four
        use Message::*;
        update_all(
            &mut app,
            &[SwitchPanel, StartSelect, ExtendDown, ExtendDown],
        );
        write_comment(&mut app, "Why uppercase?");
        assert!(!app.is_selecting());
        assert_eq!(app.comments[0].location(), "a.rs:2-3");
        assert_eq!(app.comments[0].excerpt, ["-two", "+TWO", "+\tnew"]);

        update_all(&mut app, &[NextHunk, StartSelect]);
        write_comment(&mut app, "Keep this.");
        assert_eq!(app.comments[1].location(), "a.rs (removed, old line 4)");

        // Unsent comments survive a restart
        let mut app = review_app(&tr.path_str(), &data);
        assert_eq!(app.comments.len(), 2);

        app.update(CopyReviewPrompt).unwrap();
        assert!(app.comments.is_empty());
        assert_eq!(
            app.status_message.as_deref(),
            Some("Copied a prompt with 2 comments (Space p: copy again)")
        );

        update_all(&mut app, &[OpenPromptHistory, MarkWorked]);
        let saved = &app.store.prompts().unwrap()[0];
        assert!(saved.prompt.contains("Why uppercase?") && saved.prompt.contains("Keep this."));
        assert_eq!(saved.get("comments"), "2");
        assert_eq!(saved.get("result"), "worked");
        assert_eq!(COPIED.take(), saved.prompt);
        app.update(CopySavedPrompt).unwrap();
        assert_eq!(COPIED.take(), saved.prompt, "copied again");

        update_all(&mut app, &[MarkWorked]);
        assert_eq!(app.store.prompts().unwrap()[0].get("result"), "");
    }

    #[test]
    fn test_selection_stays_in_bounds_and_on_screen() {
        let tr = TestRepo::with_initial_commit();
        let lines: String = (1..=50).map(|i| format!("{i}\n")).collect();
        tr.write_file("long.txt", &lines);
        let mut app = App::new(&tr.path_str()).unwrap();
        app.diff_state.as_mut().unwrap().viewport_height = 10;
        use Message::*;
        update_all(&mut app, &[SwitchPanel, StartSelect, SelectUp]);

        let state = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            (ds.selection.unwrap().rows(), ds.scroll)
        };
        assert_eq!(state(&app), (0..1, 0));
        update_all(&mut app, &[SelectDown; 12]);
        assert_eq!(state(&app), (12..13, 3));
        update_all(&mut app, &[ExtendUp; 11]);
        assert_eq!(state(&app), (1..13, 1));
        update_all(&mut app, &[SelectDown; 60]);
        assert_eq!(state(&app), (49..50, 40));
        app.update(PageUp).unwrap();
        assert_eq!(state(&app), (40..41, 40));
    }

    #[test]
    fn test_comment_list_edits_deletes_and_finds_lines() {
        let tr = TestRepo::with_initial_commit();
        let lines: String = (1..=50).map(|i| format!("{i}\n")).collect();
        tr.write_file("long.txt", &lines);
        tr.write_file("other.txt", "other\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        use Message::*;
        select_path(&mut app, "long.txt");
        update_all(&mut app, &[SwitchPanel, StartSelect]);
        update_all(&mut app, &[SelectDown; 39]);
        write_comment(&mut app, "typo");
        select_path(&mut app, "other.txt");
        update_all(&mut app, &[StartSelect]);
        write_comment(&mut app, "second");

        update_all(&mut app, &[OpenCommentList, EditComment]);
        type_and_save(&mut app, " fixed");
        let texts: Vec<_> = app.comments.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["typo fixed", "second"]);

        update_all(&mut app, &[OpenCommentList, GoToComment]);
        let ds = app.diff_state.as_ref().unwrap();
        assert_eq!(ds.file_path, "long.txt");
        assert!((ds.scroll..ds.scroll + ds.viewport_height).contains(&39));

        // The agent rewrites the file: the comment stays, but can't be located
        tr.write_file("long.txt", "rewritten\n");
        update_all(&mut app, &[AutoRefresh, OpenCommentList, GoToComment]);
        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.contains("have changed"), "{msg}");

        update_all(&mut app, &[OpenCommentList, MoveDown, DeleteComment]);
        assert_eq!(app.selected_comment().unwrap().text, "typo fixed");
        app.update(DeleteComment).unwrap();
        assert!(!app.overlay.is_active());
        assert!(app.store.pending(app.repo.workdir()).unwrap().is_empty());
    }

    #[test]
    fn test_comment_in_the_middle_of_a_new_file() {
        let tr = TestRepo::with_initial_commit();
        let lines: String = (1..=50).map(|i| format!("line {i}\n")).collect();
        tr.write_file("new.rs", &lines);
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        app.diff_state.as_mut().unwrap().viewport_height = 10;
        use Message::*;

        // The whole file is one hunk, so the arrows scroll
        update_all(
            &mut app,
            &[SwitchPanel, PageDown, NextHunk, NextHunk, PrevHunk],
        );
        assert_eq!(app.diff_state.as_ref().unwrap().scroll, 10);
        // Selecting starts on screen, not back at the start of the hunk
        update_all(&mut app, &[StartSelect, SelectDown, ExtendDown]);
        write_comment(&mut app, "Does this exist already?");
        assert_eq!(app.comments[0].location(), "new.rs:12-13");
        assert_eq!(app.comments[0].excerpt, ["+line 12", "+line 13"]);

        update_all(&mut app, &[PageDown; 9]);
        assert_eq!(
            app.diff_state.as_ref().unwrap().scroll,
            40,
            "stops at the end"
        );
    }

    #[test]
    fn test_comment_on_unchanged_code() {
        use crossterm::event::{Event, KeyCode, KeyEvent};
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("changed.rs", "let a = 1;\nold\n", "add");
        tr.add_and_commit("lib/untouched.rs", "one\n\ttwo\nthree\n", "add");
        tr.write_file("changed.rs", "let a = 1;\nnew\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        use Message::*;

        // An unchanged line in a changed file
        update_all(&mut app, &[SwitchPanel, StartSelect, SelectUp]);
        write_comment(&mut app, "Can we reuse a?");
        assert_eq!(app.comments[0].location(), "changed.rs:1");

        // A file without changes
        let pick = |app: &mut App, query: &str| {
            app.update(OpenFilePicker).unwrap();
            assert!(app.is_typing());
            for ch in query.chars() {
                let key = KeyEvent::from(KeyCode::Char(ch));
                app.handle_text_event(&Event::Key(key)).unwrap();
            }
            let enter = KeyEvent::from(KeyCode::Enter);
            app.handle_text_event(&Event::Key(enter)).unwrap();
        };
        pick(&mut app, "untouched");
        assert_eq!(right_side_text(&app), ["one", "    two", "three"]);
        update_all(&mut app, &[StartSelect, SelectDown]);
        write_comment(&mut app, "And this?");
        assert_eq!(app.comments[1].location(), "lib/untouched.rs:2");
        assert_eq!(app.comments[1].excerpt, [" \ttwo"]);

        // It stays open, and turns into a diff when the agent changes it
        app.update(AutoRefresh).unwrap();
        assert!(app.diff_state.as_ref().unwrap().hunks.is_empty());
        tr.write_file("lib/untouched.rs", "one\n\ttwo\nTHREE\n");
        app.update(AutoRefresh).unwrap();
        assert_eq!(app.diff_state.as_ref().unwrap().hunks.len(), 1);

        // Moving in the file list goes back to the list
        update_all(&mut app, &[SwitchPanel, MoveDown]);
        assert_eq!(app.diff_state.as_ref().unwrap().file_path, "changed.rs");

        // Files from the list of changes are selected there
        pick(&mut app, "changed.rs");
        assert_eq!(app.selected_file_entry().unwrap().path, "changed.rs");

        // Comments on files without changes can be opened too
        tr.write_file("lib/untouched.rs", "one\n\ttwo\nthree\n");
        update_all(&mut app, &[Refresh, OpenCommentList, MoveDown, GoToComment]);
        assert_eq!(
            app.diff_state.as_ref().unwrap().file_path,
            "lib/untouched.rs"
        );
    }

    #[test]
    fn test_comments_belong_to_their_worktree() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("main.txt", "main\n");
        let (_dir, wt_path) = tr.add_worktree("feature-wt");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        use Message::*;
        update_all(&mut app, &[SwitchPanel, StartSelect]);
        write_comment(&mut app, "about main");

        let other = review_app(&wt_path.to_string_lossy(), &data);
        assert!(other.comments.is_empty());
        assert_eq!(review_app(&tr.path_str(), &data).comments.len(), 1);
    }

    #[test]
    fn test_copying_again_repeats_the_last_prompt_of_this_worktree() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("a.txt", "a\n");
        let (_dir, wt_path) = tr.add_worktree("feature-wt");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        use Message::*;
        update_all(&mut app, &[SwitchPanel, StartSelect]);
        write_comment(&mut app, "Why?");
        app.update(CopyReviewPrompt).unwrap();
        let prompt = COPIED.take();

        // Also after a restart
        for mut app in [app, review_app(&tr.path_str(), &data)] {
            app.update(CopyReviewPrompt).unwrap();
            assert_eq!(COPIED.take(), prompt);
            assert_eq!(
                app.status_message.as_deref(),
                Some("Copied the prompt with 1 comment again")
            );
            assert_eq!(app.store.prompts().unwrap().len(), 1, "not saved twice");
        }

        let mut other = review_app(&wt_path.to_string_lossy(), &data);
        other.update(CopyReviewPrompt).unwrap();
        assert_eq!(COPIED.take(), "");
        assert_eq!(other.status_message.as_deref(), Some(NO_COMMENTS));
    }

    #[test]
    fn test_waiting_agent_gets_the_review_instead_of_the_clipboard() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("a.txt", "a\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        let waiting = data.path().join("waiting");
        let agent_waits = |app: &mut App| {
            let name = review::worktree_name(&tr.workdir()).replace('/', "%");
            std::fs::create_dir_all(&waiting).unwrap();
            std::fs::write(waiting.join(format!("{name}.pid")), "1").unwrap();
            app.update(Message::AutoRefresh).unwrap();
            assert!(app.agent_waiting);
        };
        let last = |app: &App| app.store.last_prompt(&tr.workdir()).unwrap().unwrap();
        use Message::*;

        agent_waits(&mut app);
        update_all(&mut app, &[SwitchPanel, StartSelect]);
        write_comment(&mut app, "Why?");
        app.update(CopyReviewPrompt).unwrap();
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("Sent 1 comment to the agent"));
        assert!(last(&app).prompt.contains("Why?"));
        assert_eq!(COPIED.take(), "");
        assert!(!app.agent_waiting && app.comments.is_empty());
        assert_eq!(std::fs::read_dir(&waiting).unwrap().count(), 0);

        // Nothing to say about the next round
        agent_waits(&mut app);
        app.update(CopyReviewPrompt).unwrap();
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("Told the agent you have no comments"));
        assert!(last(&app).prompt.contains("no comments"));
        assert_eq!(COPIED.take(), "");
    }

    #[test]
    fn test_go_to_definition_comment_there_and_go_back() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "one\n", "add a");
        tr.add_and_commit("lib.rs", "1\n2\nfn f() {}\n", "add lib");
        tr.write_file("a.rs", "one\n\tf();\n");
        // Staged and then changed again, so it is in the list twice
        tr.write_file("lib.rs", "0\n1\n2\nfn f() {}\n");
        let mut index = tr.repo.index().unwrap();
        index.add_path(Path::new("lib.rs")).unwrap();
        index.write().unwrap();
        tr.write_file("lib.rs", "-1\n0\n1\n2\nfn f() {}\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        let shown = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            let line = &ds.right_lines[ds.selection.unwrap().cursor];
            (
                ds.file_path.clone(),
                line.line_no,
                line.source().to_string(),
            )
        };
        let unstaged = |e: &FileEntry| !matches!(e.status, FileStatus::Staged(_));
        use Message::*;

        app.selected_index = app
            .file_entries
            .iter()
            .position(|e| e.path == "a.rs" && unstaged(e))
            .unwrap();
        app.load_selected_diff().unwrap();
        update_all(&mut app, &[SwitchPanel, StartSelect]);
        let call = shown(&app);
        assert_eq!(call, ("a.rs".into(), Some(2), "\tf();".into()));

        let lib = tr.workdir().join("lib.rs");
        app.show_definition("f", &lib, 5).unwrap();
        assert_eq!(shown(&app), ("lib.rs".into(), Some(5), "fn f() {}".into()));
        assert!(app.selected_file_entry().is_some_and(unstaged));
        app.show_definition("f", &lib, 5).unwrap();
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("This is the definition of f"));

        // On to a library, which has no changes and can be commented on
        let library = data.path().join("dep.rs");
        std::fs::write(&library, "x\ny\n").unwrap();
        app.show_definition("y", &library, 2).unwrap();
        let path = library.to_string_lossy().into_owned();
        assert_eq!(shown(&app), (path.clone(), Some(2), "y".into()));
        assert!(app.diff_state.as_ref().unwrap().hunks.is_empty());
        write_comment(&mut app, "Use this");
        assert_eq!(app.comments[0].path, path);

        let offers_back = |app: &App| {
            let entries = app.build_which_key_entries();
            entries.iter().any(|e| matches!(e.message, GoBack))
        };
        assert!(offers_back(&app));
        app.update(GoBack).unwrap();
        assert_eq!(shown(&app).0, "lib.rs");
        assert!(app.selected_file_entry().is_some_and(unstaged));
        app.update(GoBack).unwrap();
        assert_eq!(shown(&app), call);
        assert!(!offers_back(&app));
    }

    #[test]
    fn test_only_current_code_can_be_looked_up() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "old(x);\n", "add a");
        tr.write_file("a.rs", "new(x);\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        use Message::*;

        // Rows: -old(x), +new(x)
        update_all(&mut app, &[SwitchPanel, StartSelect, GoToDefinition]);
        assert!(app.names.is_none());
        assert!(app
            .status_message
            .as_deref()
            .unwrap()
            .contains("not in the file"));

        update_all(&mut app, &[SelectDown, GoToDefinition]);
        assert_eq!(app.names.as_ref().unwrap().len(), 2);
        assert!(app.is_typing());
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        app.handle_text_event(&Event::Key(esc)).unwrap();
        assert!(app.names.is_none() && app.looking_up.is_none() && app.is_selecting());
    }

    #[test]
    fn test_review_a_commit() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "one\n", "Add a");
        tr.add_and_commit("a.rs", "one\ntwo\n", "Extend a");
        let commit = tr.repo.head().unwrap().target().unwrap().to_string();
        tr.add_and_commit("b.rs", "b\n", "Add b");
        tr.write_file("a.rs", "one\ntwo\nthree\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        let commented_rows = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            let covered = |&row: &usize| app.comments[0].covers(ds, row);
            (0..ds.left_lines.len()).filter(covered).count()
        };
        use Message::*;

        // The log can list commits from the same second in any order
        app.update(OpenGitLog).unwrap();
        let Overlay::GitLog { entries, selected } = &mut app.overlay else {
            panic!("expected the log");
        };
        *selected = entries
            .iter()
            .position(|e| e.message == "Extend a")
            .unwrap();
        app.update(ViewCommit).unwrap();
        assert!(!app.overlay.is_active());
        assert_eq!(app.file_entries.len(), 1);
        assert_eq!(right_side_text(&app), ["one", "two"], "not the later edit");

        update_all(&mut app, &[SwitchPanel, StartSelect]);
        write_comment(&mut app, "Why two?");
        assert_eq!(app.comments[0].commit.as_ref(), Some(&commit));
        assert_eq!(commented_rows(&app), 1);

        // Auto-refresh doesn't replace the commit with the current changes
        app.update(AutoRefresh).unwrap();
        assert_eq!(right_side_text(&app), ["one", "two"]);

        // Back to the changes, where the same line has no comment
        update_all(&mut app, &[SwitchPanel, CloseCommit]);
        assert_eq!(right_side_text(&app), ["one", "two", "three"]);
        assert_eq!(commented_rows(&app), 0);
        app.update(CloseCommit).unwrap();
        assert!(!app.should_quit);

        // The comment leads back to its commit, and so does the log
        update_all(&mut app, &[OpenCommentList, GoToComment]);
        assert_eq!(right_side_text(&app), ["one", "two"]);
        assert_eq!(commented_rows(&app), 1);
        app.update(OpenGitLog).unwrap();
        let Overlay::GitLog { entries, selected } = &app.overlay else {
            panic!("expected the log");
        };
        assert_eq!(entries[*selected].message, "Extend a");
        update_all(&mut app, &[CloseOverlay, CopyReviewPrompt]);
        let expected = format!("## 1. a.rs:2 in commit {}\n", &commit[..10]);
        assert!(COPIED.take().contains(&expected));
    }

    #[test]
    fn test_blame_in_a_commit_is_about_the_version_before_it() {
        let tr = TestRepo::with_initial_commit();
        let first = tr.repo.head().unwrap().target().unwrap().to_string();
        tr.add_and_commit("hello.txt", "changed\n", "Change it");
        tr.add_and_commit("hello.txt", "again\n", "Change it again");
        let mut app = App::new(&tr.path_str()).unwrap();
        let open = |app: &mut App, message: &str| {
            let entries = app.repo.get_log(10).unwrap();
            let commit = entries.into_iter().find(|e| e.message == message);
            app.show_files_of(Some(commit.unwrap())).unwrap();
        };

        open(&mut app, "Change it");
        app.update(Message::ToggleBlame).unwrap();
        let blame = app.blame_data.as_ref().unwrap();
        assert!(first.starts_with(&blame[0].hash));

        open(&mut app, "Initial commit");
        assert!(app.blame_data.is_none());
        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.contains("no earlier commit"), "{msg}");
    }

    #[test]
    fn test_worktree_deleted_while_viewing_a_commit() {
        let tr = TestRepo::with_initial_commit();
        let (_dir, wt_path) = tr.add_worktree("feature-wt");
        let mut app = App::new(&wt_path.to_string_lossy()).unwrap();
        update_all(&mut app, &[Message::OpenGitLog, Message::ViewCommit]);
        assert_eq!(app.file_entries.len(), 1);

        std::fs::remove_dir_all(&wt_path).unwrap();
        app.update(Message::AutoRefresh).unwrap();
        assert!(app.commit.is_none() && app.file_entries.is_empty());
        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.contains("no longer exists"), "{msg}");
    }

    #[test]
    fn test_review_text_is_never_lost_on_failure() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("a.txt", "a\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        use Message::*;

        // Comments can't be stored: the text box stays open
        let blocked = data.path().join("file");
        std::fs::write(&blocked, "").unwrap();
        app.store = Store::at(blocked);
        update_all(&mut app, &[SwitchPanel, StartSelect]);
        write_comment(&mut app, "precious");
        assert_eq!(app.draft.as_ref().unwrap().input.to_string(), "precious");
        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.starts_with("Comment not saved"), "{msg}");

        // No clipboard: say where the prompt is
        app.store = Store::at(data.path().to_path_buf());
        app.clipboard = no_clipboard;
        app.save_draft();
        app.update(CopyReviewPrompt).unwrap();
        let file = app.store.prompts().unwrap()[0].file.display().to_string();
        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.ends_with(&file), "{msg}");
    }
}
