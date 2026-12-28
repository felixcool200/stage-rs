use color_eyre::Result;
use std::io::Write;
use std::process::{Command, Stdio};

/// A command that reads the clipboard text on stdin, and its arguments.
type Tool<'a> = (&'a str, &'a [&'a str]);

/// Wayland first, then X11.
const TOOLS: &[Tool] = &[
    ("wl-copy", &[]),
    ("xclip", &["-selection", "clipboard"]),
    ("xsel", &["--clipboard", "--input"]),
];

/// Copy with a tool, or else through the terminal. Returns how, to add to a
/// message: a terminal doesn't tell if it refuses.
pub fn copy_to_clipboard(text: &str) -> Result<&'static str> {
    let is_remote = ["SSH_CONNECTION", "SSH_TTY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some());
    copy(TOOLS, &mut std::io::stdout(), is_remote, text)
}

fn copy(
    tools: &[Tool],
    terminal: &mut impl Write,
    is_remote: bool,
    text: &str,
) -> Result<&'static str> {
    // Over SSH, a tool may only reach the clipboard of the remote computer
    if copy_with(tools, text) && !is_remote {
        return Ok("");
    }
    copy_through_terminal(terminal, text)?;
    Ok(" through the terminal")
}

/// The escape sequence OSC 52 puts text on the clipboard of the computer that
/// the terminal runs on.
fn copy_through_terminal(terminal: &mut impl Write, text: &str) -> std::io::Result<()> {
    write!(terminal, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    terminal.flush()
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let byte = |i| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * i)) as usize & 63];
            out.push(if i > chunk.len() { '=' } else { letter as char });
        }
    }
    out
}

/// Try each tool until one succeeds. An installed tool can still fail, such as
/// `wl-copy` in an X11 session.
fn copy_with(tools: &[Tool], text: &str) -> bool {
    for (cmd, args) in tools {
        let Ok(mut child) = Command::new(cmd)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        let written = child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
        if child.wait().is_ok_and(|status| status.success()) && written {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_failing_tool_falls_through_to_the_next() {
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("clipboard");
        let save = format!("cat > '{}'", out.display());
        let missing: Tool = ("stage-rs-no-such-tool", &[]);
        let failing: Tool = ("sh", &["-c", "cat > /dev/null; exit 1"]);

        assert!(copy_with(
            &[missing, failing, ("sh", &["-c", &save])],
            "text"
        ));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "text");

        assert!(!copy_with(&[missing, failing], "text"));
    }

    #[test]
    fn test_the_terminal_is_used_over_ssh_or_without_a_tool() {
        let works: Tool = ("true", &[]);
        for (tools, is_remote, expected) in [
            (&[works][..], false, ""),
            (&[works], true, " through the terminal"),
            (&[], false, " through the terminal"),
        ] {
            let mut sent = Vec::new();
            let how = copy(tools, &mut sent, is_remote, "").unwrap();
            assert_eq!(how, expected);
            assert_eq!(sent.is_empty(), expected.is_empty());
        }
    }

    #[test]
    fn test_copy_through_the_terminal() {
        let sent = |text| {
            let mut out = Vec::new();
            copy_through_terminal(&mut out, text).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(sent(""), "\x1b]52;c;\x07");
        assert_eq!(sent("f"), "\x1b]52;c;Zg==\x07");
        assert_eq!(sent("fo"), "\x1b]52;c;Zm8=\x07");
        assert_eq!(sent("foo"), "\x1b]52;c;Zm9v\x07");
        assert_eq!(sent("ö?>\n"), "\x1b]52;c;w7Y/Pgo=\x07");
    }
}
