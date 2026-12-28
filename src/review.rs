//! Review comments on diff lines, and the prompts they are sent as.
//!
//! Everything here is stored under the user's data directory. The repository
//! being reviewed is never written to.

use crate::app::DiffState;
use crate::git::{format_timestamp, DiffLine, DiffLineKind};
use color_eyre::eyre::{eyre, WrapErr};
use color_eyre::Result;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Longer selections are cut off in the prompt; the line range still says it all.
const MAX_QUOTED_LINES: usize = 40;

// ── Comments ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub path: String,
    /// Full hash of the commit it is about (None = the uncommitted changes)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// First and last line commented on, in the new version of the file, or in
    /// the old version when `removed` is set
    pub start: usize,
    pub end: usize,
    /// Only removed lines were selected
    pub removed: bool,
    /// The selected lines in diff format: ' ', '+' or '-', then the source text
    pub excerpt: Vec<String>,
    pub text: String,
}

/// One row of the side-by-side diff in unified diff format.
fn diff_format(left: &DiffLine, right: &DiffLine) -> String {
    match (&left.kind, &right.kind) {
        (DiffLineKind::Removed, _) => format!("-{}", left.source()),
        (_, DiffLineKind::Added) => format!("+{}", right.source()),
        _ => format!(" {}", right.source()),
    }
}

impl Comment {
    /// An empty comment on the given display rows, or None if there are no
    /// lines there.
    pub fn on_rows(ds: &DiffState, rows: Range<usize>) -> Option<Self> {
        let left = ds.left_lines.get(rows.clone())?;
        let right = ds.right_lines.get(rows)?;
        let new_lines: Vec<usize> = right.iter().filter_map(|l| l.line_no).collect();
        let old_lines: Vec<usize> = left.iter().filter_map(|l| l.line_no).collect();
        let removed = new_lines.is_empty();
        let numbers = if removed { old_lines } else { new_lines };
        Some(Self {
            path: ds.file_path.clone(),
            commit: ds.source.commit().map(|oid| oid.to_string()),
            start: *numbers.first()?,
            end: *numbers.last()?,
            removed,
            excerpt: left
                .iter()
                .zip(right)
                .map(|(l, r)| diff_format(l, r))
                .collect(),
            text: String::new(),
        })
    }

    /// Whether this comment is about the given diff row. The text has to match
    /// too, so the marker disappears rather than moves to unrelated code. It can
    /// have been added then, and be unchanged now that it is committed.
    pub fn covers(&self, ds: &DiffState, row: usize) -> bool {
        let lines = if self.removed {
            &ds.left_lines
        } else {
            &ds.right_lines
        };
        let line = &lines[row];
        let is_line = |quoted: &String| {
            quoted.starts_with('-') == self.removed && quoted.get(1..) == Some(line.source())
        };
        self.path == ds.file_path
            && line
                .line_no
                .is_some_and(|n| (self.start..=self.end).contains(&n))
            && self.excerpt.iter().any(is_line)
            && self.commit == ds.source.commit().map(|oid| oid.to_string())
    }

    /// The location and how much was selected, such as "a.rs:12-14 (4 lines)".
    /// Removed lines count too, so there can be more lines than the numbers span.
    pub fn label(&self) -> String {
        match self.excerpt.len() {
            1 => self.short_location(),
            n => format!("{} ({n} lines)", self.short_location()),
        }
    }

    /// The location and the code, to paste in a message to someone.
    pub fn snippet(&self) -> String {
        // Only removed code next to other code needs the diff column
        let removed = self.excerpt.iter().filter(|l| l.starts_with('-')).count();
        let (language, column) = if removed == 0 || removed == self.excerpt.len() {
            ("", 1)
        } else {
            ("diff", 0)
        };
        let code: Vec<&str> = self.excerpt.iter().map(|l| &l[column..]).collect();
        format!(
            "{}\n{}",
            self.location(),
            fenced(&code.join("\n"), language)
        )
    }

    /// The location for the screen, where a long path would hide what follows.
    pub fn short_location(&self) -> String {
        self.location_in(&short_path(&self.path))
    }

    pub fn location(&self) -> String {
        self.location_in(&self.path)
    }

    fn location_in(&self, path: &str) -> String {
        let lines = if self.start == self.end {
            self.start.to_string()
        } else {
            format!("{}-{}", self.start, self.end)
        };
        let location = if self.removed {
            format!("{path} (removed, old line {lines})")
        } else {
            format!("{path}:{lines}")
        };
        match &self.commit {
            Some(commit) => format!("{location} in commit {commit:.10}"),
            None => location,
        }
    }
}

/// Only the last folders of a long path, such as "…/core/src/option.rs".
pub fn short_path(path: &str) -> String {
    const MAX: usize = 40;
    if path.chars().count() <= MAX {
        return path.to_string();
    }
    let mut ends = path.match_indices('/').map(|(i, _)| &path[i..]);
    let fits = ends.clone().find(|end| end.chars().count() < MAX);
    // A file name that is too long by itself is still shown whole
    fits.or(ends.next_back())
        .map_or(path.to_string(), |end| format!("…{end}"))
}

pub fn count_label(n: usize) -> String {
    format!("{n} comment{}", if n == 1 { "" } else { "s" })
}

// ── Prompt ───────────────────────────────────────────────────────────────────

/// Turn review comments into a prompt for the agent that wrote the code.
pub fn build_prompt(comments: &[Comment], worktree: &str, branch: &str) -> String {
    if comments.is_empty() {
        return format!(
            "I reviewed the code in `{worktree}` (branch `{branch}`) and have no comments.\n"
        );
    }
    let mut out = format!(
        "I reviewed the code in `{worktree}` (branch `{branch}`). Address every comment below. \
         If a comment asks a question, answer it before you change anything. \
         If it asks for a change, make the change.\n\n\
         Line numbers are from when I read the code. If they have moved, look for the quoted \
         lines instead.\n"
    );
    if comments.iter().any(|c| c.commit.is_some()) {
        out.push_str(
            "\nWhere a commit is given, the comment is about the code as it was in that commit. \
             Later commits may have changed it.\n",
        );
    }
    for (i, c) in comments.iter().enumerate() {
        // Unchanged code reads better without the diff column
        let changed = c.excerpt.iter().any(|l| !l.starts_with(' '));
        let (language, column) = if changed { ("diff", 0) } else { ("", 1) };
        let mut quoted = c
            .excerpt
            .iter()
            .take(MAX_QUOTED_LINES)
            .map(|l| &l[column..])
            .collect::<Vec<_>>()
            .join("\n");
        let cut = c.excerpt.len().saturating_sub(MAX_QUOTED_LINES);
        if cut > 0 {
            let _ = write!(quoted, "\n... ({cut} more lines)");
        }
        let _ = write!(
            out,
            "\n## {}. {}\n\n{}\n\n{}\n",
            i + 1,
            c.location(),
            fenced(&quoted, language),
            c.text
        );
    }
    out
}

/// A Markdown code block.
fn fenced(code: &str, language: &str) -> String {
    // The fence must be longer than any run of backticks in the code
    let runs = code.split(|ch| ch != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or(0).max(2) + 1);
    format!("{fence}{language}\n{code}\n{fence}")
}

// ── Storage ──────────────────────────────────────────────────────────────────

/// Unsent comments (one JSON file per worktree) and sent prompts (one Markdown
/// file each, so they are easy to read, search, and hand to an agent).
pub struct Store {
    root: PathBuf,
}

/// A prompt that was sent, with the metadata from the top of its file.
#[derive(Debug, Clone)]
pub struct SavedPrompt {
    pub file: PathBuf,
    /// Kept as is, so notes the user adds to a file survive rating it here
    meta: Vec<(String, String)>,
    pub prompt: String,
}

impl SavedPrompt {
    pub fn get(&self, key: &str) -> &str {
        self.meta
            .iter()
            .find(|(k, _)| k == key)
            .map_or("", |(_, v)| v)
    }

    fn set(&mut self, key: &str, value: &str) {
        match self.meta.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value.to_string(),
            None => self.meta.push((key.to_string(), value.to_string())),
        }
    }

    /// None if the file isn't one of ours.
    fn parse(file: PathBuf, content: &str) -> Option<Self> {
        let (head, prompt) = content.strip_prefix("---\n")?.split_once("\n---\n")?;
        let meta = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        Some(Self {
            file,
            meta,
            prompt: prompt.trim_start_matches('\n').to_string(),
        })
    }

    fn to_file(&self) -> String {
        let mut out = String::from("---\n");
        for (key, value) in &self.meta {
            let _ = writeln!(out, "{key}: {value}");
        }
        let _ = write!(out, "---\n\n{}", self.prompt);
        out
    }
}

/// How often a waiting agent looks for its review, and shows that it is there.
const WAIT_POLL: Duration = Duration::from_millis(500);
/// An agent that was silent for this long has been stopped.
const WAIT_LOST: Duration = Duration::from_secs(5);

/// The path of a worktree as it is written in prompts and file names.
pub fn worktree_name(worktree: &Path) -> String {
    let name = worktree.to_string_lossy();
    name.trim_end_matches('/').to_string()
}

impl Store {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    /// `$XDG_DATA_HOME/stage-rs`, normally `~/.local/share/stage-rs`.
    #[cfg(not(test))]
    pub fn open_default() -> Self {
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share")))
            .unwrap_or_else(std::env::temp_dir);
        Self::at(data_home.join("stage-rs"))
    }

    /// Tests must never see or touch the user's own reviews.
    #[cfg(test)]
    pub fn open_default() -> Self {
        Self::at(std::env::temp_dir().join("stage-rs-tests-unused"))
    }

    pub fn prompt_dir(&self) -> PathBuf {
        self.root.join("prompts")
    }

    fn pending_file(&self, worktree: &Path) -> PathBuf {
        let name = worktree_name(worktree).replace('/', "%");
        self.root.join("pending").join(format!("{name}.json"))
    }

    /// Exists while an agent waits for a review of `worktree`. Sending the
    /// review turns it into the `unread_file`.
    fn waiting_file(&self, worktree: &Path) -> PathBuf {
        let name = worktree_name(worktree).replace('/', "%");
        self.root.join("waiting").join(format!("{name}.pid"))
    }

    /// Exists from when a review is sent to an agent until an agent has it. The
    /// one that waited may have been stopped just before.
    fn unread_file(&self, worktree: &Path) -> PathBuf {
        self.waiting_file(worktree).with_extension("unread")
    }

    /// Comments on `worktree` that haven't been sent yet.
    pub fn pending(&self, worktree: &Path) -> Result<Vec<Comment>> {
        let file = self.pending_file(worktree);
        let json = match std::fs::read_to_string(&file) {
            Ok(json) => json,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).wrap_err_with(|| format!("read {}", file.display())),
        };
        serde_json::from_str(&json).wrap_err_with(|| format!("parse {}", file.display()))
    }

    pub fn save_pending(&self, worktree: &Path, comments: &[Comment]) -> Result<()> {
        let json = serde_json::to_string_pretty(comments)?;
        write_file(&self.pending_file(worktree), &json)
    }

    /// Record a prompt that is about to be sent.
    pub fn save_prompt(
        &self,
        prompt: &str,
        meta: &[(&str, &str)],
        sent_at: i64,
    ) -> Result<SavedPrompt> {
        let minute = format_timestamp(sent_at);
        let name = format!(
            "{}-{:02}",
            minute.replace(' ', "T").replace(':', "-"),
            sent_at % 60
        );
        let dir = self.prompt_dir();
        let mut file = dir.join(format!("{name}.md"));
        let mut n = 2;
        while file.exists() {
            file = dir.join(format!("{name}_{n}.md"));
            n += 1;
        }
        let mut saved = SavedPrompt {
            file,
            meta: vec![("sent".into(), format!("{minute} UTC"))],
            prompt: prompt.to_string(),
        };
        for (key, value) in meta {
            saved.set(key, value);
        }
        saved.set("result", "");
        write_file(&saved.file, &saved.to_file())?;
        Ok(saved)
    }

    /// All sent prompts, newest first.
    pub fn prompts(&self) -> Result<Vec<SavedPrompt>> {
        let dir = self.prompt_dir();
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).wrap_err_with(|| format!("read {}", dir.display())),
        };
        let mut prompts = Vec::new();
        for entry in entries {
            let file = entry?.path();
            if file.extension().is_some_and(|ext| ext == "md") {
                let content = match std::fs::read(&file) {
                    // Deleted just now, or an editor's lock file: a link to nothing
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    content => content.wrap_err_with(|| format!("read {}", file.display()))?,
                };
                let content = String::from_utf8_lossy(&content);
                prompts.extend(SavedPrompt::parse(file, &content));
            }
        }
        prompts.sort_by(|a, b| b.file.cmp(&a.file));
        Ok(prompts)
    }

    /// The prompt that was sent last from `worktree`.
    pub fn last_prompt(&self, worktree: &Path) -> Result<Option<SavedPrompt>> {
        let name = worktree_name(worktree);
        let mut prompts = self.prompts()?.into_iter();
        Ok(prompts.find(|p| p.get("worktree") == name))
    }

    /// Block until there is a review of `worktree` that no agent has read. It is
    /// then the last prompt.
    pub fn wait_for_review(&self, worktree: &Path) -> Result<()> {
        if self.unread_file(worktree).exists() {
            return Ok(());
        }
        self.start_waiting(worktree)?;
        while self.keep_waiting(worktree)? {
            std::thread::sleep(WAIT_POLL);
        }
        Ok(())
    }

    fn start_waiting(&self, worktree: &Path) -> Result<()> {
        let pid = std::process::id().to_string();
        write_file(&self.waiting_file(worktree), &pid)
    }

    /// Show that this process still waits. False once the review is sent.
    fn keep_waiting(&self, worktree: &Path) -> Result<bool> {
        let path = self.waiting_file(worktree);
        // Never creates the file, which would undo a review sent just now
        let touched = std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()))
            .and_then(|()| std::fs::read_to_string(&path));
        match touched {
            Ok(pid) if pid == std::process::id().to_string() => Ok(true),
            Ok(_) => Err(eyre!("another `stage-rs wait` took over in this worktree")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e).wrap_err_with(|| format!("update {}", path.display())),
        }
    }

    pub fn is_agent_waiting(&self, worktree: &Path) -> bool {
        std::fs::metadata(self.waiting_file(worktree))
            .and_then(|m| m.modified())
            .is_ok_and(|seen| seen.elapsed().is_ok_and(|age| age < WAIT_LOST))
    }

    /// Let the waiting agent have the prompt that was saved last.
    pub fn release_agent(&self, worktree: &Path) -> Result<()> {
        let path = self.waiting_file(worktree);
        std::fs::rename(&path, self.unread_file(worktree))
            .wrap_err_with(|| format!("rename {}", path.display()))
    }

    /// The last prompt has reached the agent, or the user copied it.
    pub fn mark_read(&self, worktree: &Path) {
        let _ = std::fs::remove_file(self.unread_file(worktree));
    }

    /// Record how a prompt turned out. Rereads the file first, to keep edits
    /// made to it in the meantime.
    pub fn rate(&self, saved: &mut SavedPrompt, result: &str) -> Result<()> {
        let content = std::fs::read_to_string(&saved.file)
            .wrap_err_with(|| format!("read {}", saved.file.display()))?;
        if let Some(current) = SavedPrompt::parse(saved.file.clone(), &content) {
            *saved = current;
        }
        saved.set("result", result);
        write_file(&saved.file, &saved.to_file())
    }
}

/// Write via a temporary file, so a crash can't leave half a review behind.
fn write_file(file: &Path, content: &str) -> Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).wrap_err_with(|| format!("create {}", dir.display()))?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, content).wrap_err_with(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, file).wrap_err_with(|| format!("write {}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(excerpt: &[&str], text: &str) -> Comment {
        Comment {
            path: "src/a.rs".into(),
            commit: None,
            start: 3,
            end: 4,
            removed: false,
            excerpt: excerpt.iter().map(|s| s.to_string()).collect(),
            text: text.into(),
        }
    }

    #[test]
    fn test_prompt_quotes_code_and_location() {
        let mut second = comment(&["-gone"], "Why remove this?");
        (second.start, second.end, second.removed) = (9, 9, true);
        let comments = [comment(&["-old", "+new"], "Rename it."), second];

        let prompt = build_prompt(&comments, "/work/tree", "agent/fix");

        assert!(prompt.contains("`/work/tree` (branch `agent/fix`)"));
        assert!(
            prompt.contains("## 1. src/a.rs:3-4\n\n```diff\n-old\n+new\n```\n\nRename it.\n"),
            "{prompt}"
        );
        assert!(prompt.contains("## 2. src/a.rs (removed, old line 9)\n"));
    }

    #[test]
    fn test_long_paths_are_short_on_screen_but_not_in_the_prompt() {
        let library = "/home/me/.rustup/toolchains/stable/lib/library/core/src/option.rs";
        assert_eq!(short_path("src/a.rs"), "src/a.rs");
        assert_eq!(
            short_path(library),
            "…/stable/lib/library/core/src/option.rs"
        );
        let name = "x".repeat(50);
        assert_eq!(short_path(&name), name);
        assert_eq!(short_path(&format!("a/{name}")), format!("…/{name}"));

        let mut c = comment(&["+x"], "Why?");
        c.path = library.into();
        assert!(c.label().starts_with("…/stable"));
        assert!(build_prompt(&[c], "/w", "b").contains(library));
    }

    #[test]
    fn test_prompt_fence_is_longer_than_backticks_in_code() {
        let prompt = build_prompt(&[comment(&["+````md"], "x")], "/w", "b");
        assert!(prompt.contains("`````diff\n+````md\n`````\n"), "{prompt}");
    }

    #[test]
    fn test_prompt_quotes_unchanged_code_as_plain_code() {
        let unchanged = comment(&[" let a = 1;", "     - b"], "Reuse a?");
        let prompt = build_prompt(&[unchanged], "/w", "b");
        assert!(
            prompt.contains("\n```\nlet a = 1;\n    - b\n```\n"),
            "{prompt}"
        );
    }

    #[test]
    fn test_prompt_cuts_long_selections() {
        let lines: Vec<String> = (0..MAX_QUOTED_LINES + 5).map(|i| format!("+{i}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let prompt = build_prompt(&[comment(&lines, "x")], "/w", "b");
        assert!(prompt.contains("+39\n... (5 more lines)\n```"), "{prompt}");
    }

    #[test]
    fn test_comments_saved_before_commits_could_be_reviewed_still_load() {
        let old =
            r#"{"path":"a.rs","start":1,"end":2,"removed":false,"excerpt":["+x"],"text":"hi"}"#;
        let comment: Comment = serde_json::from_str(old).unwrap();
        assert_eq!(comment.commit, None);
        assert_eq!(comment.location(), "a.rs:1-2");
    }

    #[test]
    fn test_pending_is_kept_per_worktree() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::at(dir.path().to_path_buf());
        let comments = [comment(&["+x"], "multi\nline \"text\"")];

        store.save_pending(Path::new("/a/b/"), &comments).unwrap();

        assert_eq!(store.pending(Path::new("/a/b")).unwrap(), comments);
        assert!(store.pending(Path::new("/a/c")).unwrap().is_empty());
    }

    #[test]
    fn test_waiting_for_a_review() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::at(dir.path().to_path_buf());
        let worktree = Path::new("/a/b/");
        assert!(!store.is_agent_waiting(worktree));

        store.start_waiting(worktree).unwrap();
        assert!(store.keep_waiting(worktree).unwrap());
        assert!(store.is_agent_waiting(Path::new("/a/b")));
        assert!(!store.is_agent_waiting(Path::new("/a/c")));

        store.release_agent(worktree).unwrap();
        assert!(!store.keep_waiting(worktree).unwrap(), "review sent");
        assert!(!store.is_agent_waiting(worktree), "not created again");

        // Stopped before it saw that: the next one gets the review at once
        store.wait_for_review(worktree).unwrap();
        store.mark_read(worktree);
        assert!(!store.unread_file(worktree).exists());

        // Killed while waiting: the file stays, but nobody touches it
        store.start_waiting(worktree).unwrap();
        let file = std::fs::File::options()
            .write(true)
            .open(store.waiting_file(worktree))
            .unwrap();
        file.set_modified(SystemTime::now() - WAIT_LOST).unwrap();
        assert!(!store.is_agent_waiting(worktree));

        // A newer `wait` replaces this one
        write_file(&store.waiting_file(worktree), "other").unwrap();
        let err = store.keep_waiting(worktree).unwrap_err().to_string();
        assert!(err.contains("took over"), "{err}");
    }

    #[test]
    fn test_unreadable_pending_file_is_an_error() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::at(dir.path().to_path_buf());
        write_file(&store.pending_file(Path::new("/a")), "{oops").unwrap();
        assert!(store.pending(Path::new("/a")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn test_prompts_are_found_while_one_is_edited() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::at(dir.path().to_path_buf());
        let meta = [("worktree", "/a")];
        store.save_prompt("one", &meta, 0).unwrap();
        // The lock file that Emacs makes, and a note in another encoding
        let lock = store.prompt_dir().join(".#1970-01-01T00-00-00.md");
        std::os::unix::fs::symlink("someone@host.1:2", lock).unwrap();
        let mut two = store.save_prompt("two", &meta, 60).unwrap().to_file();
        two.push_str("note: f");
        let two = [two.as_bytes(), b"\xf6r"].concat();
        std::fs::write(store.prompt_dir().join("1970-01-01T00-01-00.md"), two).unwrap();

        let last = store.last_prompt(Path::new("/a")).unwrap().unwrap();
        assert_eq!(last.prompt, "twonote: f\u{fffd}r");
        assert_eq!(store.prompts().unwrap().len(), 2);
    }

    #[test]
    fn test_prompts_newest_first_and_rating_keeps_user_notes() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::at(dir.path().to_path_buf());
        assert!(store.prompts().unwrap().is_empty());

        let meta = [("branch", "agent/fix: a")];
        store.save_prompt("first\n---\nbody", &meta, 60).unwrap();
        store.save_prompt("same second", &meta, 60).unwrap();
        store.save_prompt("last", &meta, 120).unwrap();
        let mut prompts = store.prompts().unwrap();
        let texts: Vec<_> = prompts.iter().map(|p| p.prompt.as_str()).collect();
        assert_eq!(texts, ["last", "same second", "first\n---\nbody"]);
        assert_eq!(prompts[2].get("sent"), "1970-01-01 00:01 UTC");

        // The user adds a note in an editor while the list is open
        let first = &mut prompts[2];
        let edited = first
            .to_file()
            .replacen("result:", "note: too vague\nresult:", 1);
        std::fs::write(&first.file, edited).unwrap();
        store.rate(first, "worked").unwrap();

        let first = &store.prompts().unwrap()[2];
        assert_eq!(first.get("result"), "worked");
        assert_eq!(first.get("note"), "too vague");
        assert_eq!(first.get("branch"), "agent/fix: a");
        assert_eq!(first.prompt, "first\n---\nbody");
    }
}
