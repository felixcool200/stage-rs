use color_eyre::{eyre::eyre, Result};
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

pub fn copy_to_clipboard(text: &str) -> Result<()> {
    copy_with(TOOLS, text)
}

/// Try each tool until one succeeds. An installed tool can still fail, such as
/// `wl-copy` in an X11 session.
fn copy_with(tools: &[Tool], text: &str) -> Result<()> {
    let mut failed = Vec::new();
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
        if child.wait()?.success() && written {
            return Ok(());
        }
        failed.push(*cmd);
    }
    if failed.is_empty() {
        return Err(eyre!(
            "No clipboard tool found (install xclip, xsel, or wl-copy)"
        ));
    }
    Err(eyre!("{} failed", failed.join(" and ")))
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

        copy_with(&[missing, failing, ("sh", &["-c", &save])], "text").unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "text");

        assert!(copy_with(&[missing, failing], "text").is_err());
    }
}
