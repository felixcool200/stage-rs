use crate::clipboard::copy_to_clipboard;
use crate::git::{
    self, BlameLine, DiffLine, DiffSource, FileEntry, FileStatus, GitRepo, Hunk, LogEntry,
};
use crate::keymap::InputContext;
use crate::lsp::{self, Found, Location, Lookup, Lsp, Name, Question};
use crate::overlays::comment_draft::{CommentDraft, DraftAction};
use crate::overlays::file_picker::FilePickerState;
use crate::overlays::hover::HoverState;
use crate::overlays::picker::{self, PickerAction};
use crate::overlays::prompt_history::{self, PromptHistoryState};
use crate::overlays::references::{self, Reference, ReferencesState};
use crate::review::{self, Comment, SavedPrompt, Store};
use crate::search;
use crate::syntax::Highlighter;
use crate::theme::Theme;
use color_eyre::{eyre::ensure, Result};
use ratatui::layout::Size;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Files larger than this (1 MB) require explicit confirmation to diff.
const LARGE_FILE_THRESHOLD: u64 = 1_048_576;

const LINE_IS_GONE: &str = "This line is not in the file any more, so it can't be looked up";

const NO_COMMENTS: &str = "No review comments (Enter on a line writes one)";

/// Lines kept visible above and below the cursor.
const SCROLL_MARGIN: usize = 5;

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
    /// File, commit, and staged version that `blame_data` was loaded for
    pub blame_source: Option<(String, Option<git2::Oid>, Option<git2::Oid>)>,
    pub show_blame: bool,
    /// Which-key popup entries (None = popup closed)
    pub which_key: Option<Vec<WhichKeyEntry>>,
    /// Syntax highlighter
    pub highlighter: Highlighter,
    /// UI color theme
    pub theme: Theme,
    /// Updated each frame by the main loop
    pub term_size: Size,
    /// Large file that was skipped during auto-load (path, size_bytes, source)
    pub large_file_skipped: Option<(String, u64, DiffSource)>,
    /// Line to go to once a skipped file is loaded (path, line)
    large_file_line: Option<(String, usize)>,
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
    /// Names on the cursor line, while one is being chosen to look up
    pub names: Option<(Lookup, Vec<Name>)>,
    lsp: Lsp,
    /// The name that a language server is looking for, or the text that is
    /// searched for
    looking_up: Option<String>,
    /// Where names were looked up, to go back to
    trail: Vec<Place>,
    clipboard: fn(&str) -> Result<&'static str>,
}

/// A line to go back to.
struct Place {
    /// None if the file wasn't shown from the file list
    entry: Option<FileEntry>,
    /// The file as it was, to find the line again if the agent changes it. None
    /// if no file was shown
    diff: Option<DiffState>,
    /// A search can begin in the file list
    panel: Panel,
    /// The list that a line was chosen from, to go on with the next one
    list: Option<ReferencesState>,
}

#[derive(Clone)]
pub struct DiffState {
    pub file_path: String,
    /// Where the file was, if it was renamed
    pub old_path: Option<String>,
    pub left_lines: Vec<DiffLine>,
    pub right_lines: Vec<DiffLine>,
    pub hunks: Vec<Hunk>,
    pub scroll: usize,
    /// Last known viewport height (updated during render)
    pub viewport_height: usize,
    pub source: DiffSource,
    /// Horizontal scroll offset (columns)
    pub h_scroll: usize,
    /// Hash of the old and new content, to skip diffing unchanged files
    pub content_hash: u64,
    /// The cursor, and the rows selected with it
    pub selection: Selection,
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

    /// The change the cursor is in, or the closest one above it.
    pub fn current_hunk(&self) -> usize {
        let cursor = self.selection.cursor;
        let begun = self.hunks.partition_point(|h| h.display_start <= cursor);
        begun.saturating_sub(1)
    }

    /// Put the cursor on a row, with some of the code above it in view.
    fn go_to(&mut self, row: usize) {
        self.selection = Selection::at(row);
        self.scroll = row.saturating_sub(self.viewport_height / 3);
        self.keep_cursor_in_view();
    }

    /// The first new line of a change, or its start if it only removes lines.
    fn hunk_row(&self, hunk: &Hunk) -> usize {
        (hunk.display_start..hunk.display_end)
            .find(|&row| self.right_lines[row].line_no.is_some())
            .unwrap_or(hunk.display_start)
    }

    /// Go to a change, with the lines it removes in view.
    fn go_to_hunk(&mut self, index: usize) {
        let Some(hunk) = self.hunks.get(index) else {
            return self.go_to(0);
        };
        let (start, row) = (hunk.display_start, self.hunk_row(hunk));
        self.go_to(start);
        self.selection = Selection::at(row);
        self.keep_cursor_in_view();
    }

    pub fn set_viewport_height(&mut self, height: usize) {
        if self.viewport_height != height {
            self.viewport_height = height;
            self.keep_cursor_in_view();
        }
    }

    fn scroll_margin(&self) -> usize {
        SCROLL_MARGIN.min(self.viewport_height / 3)
    }

    /// The scroll offset that shows the end of the file.
    fn last_scroll(&self) -> usize {
        self.left_lines.len().saturating_sub(self.viewport_height)
    }

    fn keep_cursor_in_view(&mut self) {
        let (cursor, margin) = (self.selection.cursor, self.scroll_margin());
        let lowest = (cursor + margin + 1).saturating_sub(self.viewport_height);
        let highest = cursor.saturating_sub(margin);
        self.scroll = self.scroll.max(lowest).min(highest).min(self.last_scroll());
    }

    fn side(&self, old: bool) -> &[DiffLine] {
        if old {
            &self.left_lines
        } else {
            &self.right_lines
        }
    }

    /// Where the code at the cursor is in a newer version of this file.
    fn cursor_in(&self, newer: &DiffState) -> usize {
        let row = self.selection.cursor;
        let removed = self
            .right_lines
            .get(row)
            .is_none_or(|l| l.line_no.is_none());
        let texts = |ds: &DiffState| -> Vec<String> {
            let lines = ds.side(removed).iter().filter(|l| l.line_no.is_some());
            lines.map(|l| l.source().to_string()).collect()
        };
        let Some(line) = self.side(removed).get(row).and_then(|l| l.line_no) else {
            return 0;
        };
        let line = git::follow_lines(&texts(self), &texts(newer))(line - 1) + 1;
        let mut rows = newer.side(removed).iter();
        rows.position(|l| l.line_no == Some(line))
            .unwrap_or(newer.left_lines.len().saturating_sub(1))
    }
}

/// Selected display rows. The cursor moves; the anchor stays where it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub cursor: usize,
}

impl Selection {
    fn at(row: usize) -> Self {
        Self {
            anchor: row,
            cursor: row,
        }
    }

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
    /// The uses of a name, or the lines with what is typed
    References(ReferencesState),
    Hover(HoverState),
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
    PrevChange,
    NextChange,
    SwitchPanel,
    Back,
    AutoRefresh,
    ToggleBlame,
    OpenEditor,
    GoToDefinition,
    FindReferences,
    GoToReference,
    Hover,
    OpenSearch,
    SearchThisFile,
    // Read-only browsers
    OpenFilePicker,
    OpenGitLog,
    ViewCommit,
    CloseCommit,
    // Which-key
    OpenWhichKey,
    // Review
    ExtendUp,
    ExtendDown,
    WriteComment,
    CopyLines,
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
        let highlighter = Highlighter::new();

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
            term_size: Size::new(80, 24),
            large_file_skipped: None,
            large_file_line: None,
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
        // Hover has a key of its own, but is here in Helix
        [('k', "hover", Hover), ('B', "blame", ToggleBlame)]
            .into_iter()
            .filter(|_| in_diff)
            .chain([
                ('f', "find file", OpenFilePicker),
                ('/', "search in files", OpenSearch),
                ('s', "send review", CopyReviewPrompt),
                ('c', "review comments", OpenCommentList),
                ('h', "prompt history", OpenPromptHistory),
                ('l', "log", OpenGitLog),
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
        // Don't show what was looked up when the user has gone on with something else
        if !matches!(msg, Message::AutoRefresh) && self.looking_up.take().is_some() {
            self.status_message = None;
        }
        match msg {
            // ── General ──────────────────────────────────────────────────
            Message::OpenWhichKey => self.which_key = Some(self.build_which_key_entries()),
            Message::CycleTheme => self.handle_cycle_theme(),
            Message::Quit => self.handle_quit(),
            Message::CloseOverlay => self.overlay = Overlay::None,
            Message::AutoRefresh => {
                self.handle_refresh()?;
                self.last_refresh = Instant::now();
            }

            // ── Navigation ───────────────────────────────────────────────
            Message::MoveUp => self.handle_move(false)?,
            Message::MoveDown => self.handle_move(true)?,
            Message::PageUp => self.handle_page(false),
            Message::PageDown => self.handle_page(true),
            Message::ScrollLeft => self.handle_scroll_left(),
            Message::ScrollRight => self.handle_scroll_right(),
            Message::PrevChange => self.handle_go_to_change(false)?,
            Message::NextChange => self.handle_go_to_change(true)?,
            Message::Back => self.handle_back()?,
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
            Message::GoToDefinition => self.handle_look_up(Lookup::Definition)?,
            Message::FindReferences => self.handle_look_up(Lookup::References)?,
            Message::GoToReference => self.handle_go_to_reference()?,
            Message::Hover => self.handle_look_up(Lookup::Hover)?,
            Message::OpenSearch => {
                let list = ReferencesState::search(None, self.project_files());
                self.overlay = Overlay::References(list);
            }
            Message::SearchThisFile => {
                if let Some(ds) = &self.diff_state {
                    let file = self.repo.workdir().join(&ds.file_path);
                    let list = ReferencesState::search(Some(ds.file_path.clone()), vec![file]);
                    self.overlay = Overlay::References(list);
                }
            }

            // ── Read-only browsers ───────────────────────────────────────
            Message::OpenFilePicker => self.handle_open_file_picker(),
            Message::OpenGitLog => self.handle_open_git_log(),

            Message::ViewCommit => self.handle_view_commit()?,
            Message::CloseCommit => {
                // The large-file notice is answered from the file list
                if self.large_file_skipped.is_some() && !self.trail.is_empty() {
                    self.handle_back()?;
                } else if self.commit.is_some() {
                    self.show_files_of(None)?;
                }
            }

            // ── Review ───────────────────────────────────────────────────
            Message::ExtendUp => self.move_cursor(-1, true),
            Message::ExtendDown => self.move_cursor(1, true),
            Message::WriteComment => self.handle_write_comment(),
            Message::CopyLines => self.handle_copy_lines(),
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
        self.load_comments();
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
            self.opened_file = None;
            self.trail.clear();
            self.active_panel = Panel::FileList;
            return self.load_selected_diff();
        }
        self.load_selected_diff()
    }

    // ── Navigation handlers ──────────────────────────────────────────────────

    /// Go to the next or previous change, on through the other files.
    fn handle_go_to_change(&mut self, next: bool) -> Result<()> {
        self.status_message = None;
        if let Some(ds) = &mut self.diff_state {
            if self.active_panel == Panel::FileList {
                // Begin with the file that is shown
                self.active_panel = Panel::DiffView;
                return Ok(());
            }
            let cursor = ds.selection.cursor;
            let mut hunks = ds.hunks.iter();
            let index = if next {
                hunks.position(|h| ds.hunk_row(h) > cursor)
            } else {
                hunks.rposition(|h| ds.hunk_row(h) < cursor)
            };
            if let Some(index) = index {
                ds.go_to_hunk(index);
                return Ok(());
            }
        }
        if self.opened_file.is_some() {
            self.status_message = Some("No more changes in this file (Esc: back)".into());
            return Ok(());
        }
        let index = if next {
            Some(self.selected_index + 1)
        } else {
            self.selected_index.checked_sub(1)
        };
        let Some((index, entry)) = index.and_then(|i| Some((i, self.file_entries.get(i)?))) else {
            self.status_message = Some(if next {
                "That was the last change (Space s: send review)".into()
            } else {
                "This is the first change".into()
            });
            return Ok(());
        };
        let path = entry.path.clone();
        self.trail.clear();
        self.show_file(&path, Some(index))?;
        if let Some(ds) = &mut self.diff_state {
            let last = ds.hunks.len().saturating_sub(1);
            ds.go_to_hunk(if next { 0 } else { last });
        }
        Ok(())
    }

    /// One step back: drop the selected lines, then return from a definition or
    /// a use, then go to the file list.
    fn handle_back(&mut self) -> Result<()> {
        self.status_message = None;
        if self.is_selecting() {
            self.drop_selection();
        } else if let Some(place) = self.trail.pop() {
            let entry = place
                .entry
                .and_then(|e| self.find_entry(&e.path, &e.status));
            if let Some(diff) = &place.diff {
                self.show_file(&diff.file_path, entry)?;
                if let Some(ds) = &mut self.diff_state {
                    ds.go_to(diff.cursor_in(ds));
                }
            } else {
                self.opened_file = None;
                self.selected_index = entry.unwrap_or(self.selected_index);
                self.load_selected_diff()?;
            }
            if place.panel == Panel::FileList || self.diff_state.is_none() {
                self.active_panel = Panel::FileList;
            }
            if let Some(mut list) = place.list {
                list.update(self.repo.workdir());
                if let Some(search) = list.search.as_mut().filter(|s| s.only.is_none()) {
                    search.files = Arc::new(self.project_files());
                }
                self.overlay = Overlay::References(list);
            }
        } else {
            self.active_panel = Panel::FileList;
        }
        Ok(())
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
        // It would keep the file list from refreshing
        self.drop_selection();
    }

    fn handle_load_large_file(&mut self) -> Result<()> {
        if let Some((path, _, source)) = self.large_file_skipped.take() {
            self.large_file_approved = Some((path.clone(), source));
            self.load_selected_diff()?;
            if let Some((_, line)) = self.large_file_line.take().filter(|(p, _)| *p == path) {
                self.go_to_row(|ds, row| ds.right_lines[row].line_no == Some(line));
                self.active_panel = Panel::DiffView;
            }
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
        let renamed = self.file_entries.iter().filter(|e| e.path == path);
        let old_path = renamed.filter_map(|e| e.old_path.clone()).next();
        let old_path = old_path.unwrap_or_else(|| path.to_string());
        // Later changes are compared with the staged version
        let staged = match source {
            DiffSource::WorkingTree => {
                let staged = self.repo.index_blob(path);
                staged.or_else(|| self.repo.index_blob(&old_path))
            }
            _ => None,
        };
        let blame_source = Some((old_path.clone(), at, staged));
        if self.blame_source == blame_source {
            return;
        }
        self.blame_source = blame_source;
        self.blame_data = match self.repo.get_blame(&old_path, at, staged) {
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
        let row = ds.selection.cursor.min(ds.right_lines.len());
        // Removed lines aren't in the file, so use the closest one that is
        let (before, after) = ds.right_lines.split_at(row);
        let line = after
            .iter()
            .chain(before.iter().rev())
            .find_map(|l| l.line_no);
        self.pending_editor = Some((file, line.unwrap_or(1)));
    }

    // ── Language server handlers ─────────────────────────────────────────────

    /// Start the language server of the file being read, since it needs a while
    /// before it can answer. The main loop calls this, so tests don't start any.
    pub fn start_server(&mut self) {
        let Some(ds) = &self.diff_state else {
            return;
        };
        let file = self.repo.workdir().join(&ds.file_path);
        if self.active_panel == Panel::DiffView && !self.lsp.is_started(&file) {
            self.lsp.start(&file, self.project_files());
        }
    }

    /// The tracked files, and those that are new.
    fn project_files(&self) -> Vec<PathBuf> {
        // Not `file_entries`, which can be a commit's files
        let changed = self.repo.get_file_statuses().unwrap_or_default();
        let mut files = self.repo.tracked_files().unwrap_or_default();
        files.extend(changed.into_iter().map(|e| e.path));
        files.sort();
        files.dedup();
        let root = self.repo.workdir();
        files.into_iter().map(|f| root.join(f)).collect()
    }

    /// Look up the name on the cursor line, or let the user choose one.
    fn handle_look_up(&mut self, lookup: Lookup) -> Result<()> {
        let Some(ds) = &self.diff_state else {
            return Ok(());
        };
        let Some(line) = ds.right_lines.get(ds.selection.cursor) else {
            return Ok(());
        };
        let file = self.repo.workdir().join(&ds.file_path);
        // The server reads the files as they are now. A commit, the staged
        // version, or a removed line can differ from that.
        let is_current = |n| file_line(&file, n).as_deref() == Some(line.source());
        let problem = if lsp::server_name(&file).is_none() {
            Some("Names can be looked up in Rust, Python, and C/C++ files")
        } else if !line.line_no.is_some_and(is_current) {
            Some(LINE_IS_GONE)
        } else {
            None
        };
        if let Some(problem) = problem {
            self.status_message = Some(problem.into());
            return Ok(());
        }
        let mut names = lsp::names(&file, line.source());
        if names.len() > 1 {
            self.status_message = Some("Press the letter of a name (Esc: cancel)".into());
            self.names = Some((lookup, names));
            return Ok(());
        }
        match names.pop() {
            Some(name) => self.look_up(lookup, name),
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
        let Some((lookup, mut names)) = self.names.take() else {
            return Ok(());
        };
        match label.filter(|&i| i < names.len()) {
            Some(i) => self.look_up(lookup, names.swap_remove(i)),
            None => Ok(()),
        }
    }

    fn look_up(&mut self, lookup: Lookup, name: Name) -> Result<()> {
        let Some(ds) = &self.diff_state else {
            return Ok(());
        };
        let Some(line) = ds.right_lines.get(ds.selection.cursor) else {
            return Ok(());
        };
        let file = self.repo.workdir().join(&ds.file_path);
        let text = git::read_text(&file).unwrap_or_default();
        let index = line.line_no.unwrap_or(1) - 1;
        // The agent may have changed the file while a name was being chosen
        if text.split('\n').nth(index) != Some(line.source()) {
            self.status_message = Some(LINE_IS_GONE.into());
            return Ok(());
        }
        self.status_message = Some(format!(
            "Looking up {} (the first time, {} has to read the project)",
            name.word,
            lsp::server_name(&file).unwrap_or_default()
        ));
        self.lsp.ask(Question {
            lookup,
            text,
            line: index,
            before: line.source()[..name.start].to_string(),
            name: name.word.clone(),
            files: self.project_files(),
            file,
        });
        self.looking_up = Some(name.word);
        // Once the server is running, this is all it needs
        self.check_lookup(Duration::from_millis(200))
    }

    /// Search for what is typed, in the files as they are now.
    fn search(&mut self) {
        let Overlay::References(list) = &mut self.overlay else {
            return;
        };
        let Some(search) = &list.search else {
            return;
        };
        list.title = format!("{} (searching)", search.title());
        let (query, files) = (search.query.clone(), search.files.clone());
        let root = self.repo.workdir().to_path_buf();
        self.looking_up = Some(query.clone());
        self.lsp.run(move |is_old| {
            let mut found = search::find(&files, &query, is_old);
            if is_old() {
                found.clear();
            }
            let paths = found.iter().map(|at| path_in(&root, &at.file));
            let paths: Vec<String> = paths.collect();
            let files = references::read_files(paths.iter().map(String::as_str), &root);
            Found::Lines(found, files)
        });
    }

    pub fn is_looking_up(&self) -> bool {
        self.looking_up.is_some()
    }

    /// Show what was looked up, if it is found in time.
    pub fn check_lookup(&mut self, wait: Duration) -> Result<()> {
        let deadline = Instant::now() + wait;
        let left = || deadline.saturating_duration_since(Instant::now());
        while let Some(answer) = self.lsp.answer(left()) {
            let Some(name) = self.looking_up.take() else {
                if let Ok(Found::Scopes(found)) = answer {
                    self.add_scopes(&found);
                }
                continue;
            };
            self.status_message = None;
            match answer {
                Ok(Found::Definition(found)) => return self.show_definition(&name, &found),
                Ok(Found::Uses(found)) => {
                    self.show_references(name, found)?;
                    // Their scopes may be there already
                    continue;
                }
                Ok(Found::Lines(found, files)) => {
                    let entries = self.list_entries(&found);
                    let count = match entries.len() {
                        1 => "1 line".into(),
                        n if n < search::MAX_FOUND => format!("{n} lines"),
                        n => format!("{n} lines or more"),
                    };
                    if let Overlay::References(list) = &mut self.overlay {
                        if let Some(search) = &list.search {
                            list.title = format!("{} ({count})", search.title());
                        }
                        (list.entries, list.files, list.selected) = (entries, files, 0);
                    }
                }
                Ok(Found::Hover(text)) if text.trim().is_empty() => {
                    self.status_message = Some(format!("Nothing is known about {name}"));
                }
                Ok(Found::Hover(text)) => {
                    self.overlay = Overlay::Hover(HoverState::new(name, &text));
                }
                // Only comes after the uses
                Ok(Found::Scopes(_)) => {}
                Err(e) => self.status_message = Some(e),
            }
            break;
        }
        Ok(())
    }

    /// Tell which functions uses are in, also in a list to go back to.
    fn add_scopes(&mut self, found: &[Location]) {
        let root = self.repo.workdir();
        let open = match &mut self.overlay {
            Overlay::References(list) => Some(list),
            _ => None,
        };
        let lists = self.trail.iter_mut().filter_map(|p| p.list.as_mut());
        for entry in lists.chain(open).flat_map(|list| &mut list.entries) {
            let is_entry = |at: &&Location| {
                at.line == entry.line && at.file.strip_prefix(root) == Ok(Path::new(&entry.path))
            };
            if let Some(at) = found.iter().find(is_entry) {
                if !at.scope.is_empty() {
                    entry.scope.clone_from(&at.scope);
                }
            }
        }
    }

    // shortcut: takes the first of several, show them as a list if that is
    // often the wrong one
    fn show_definition(&mut self, name: &str, found: &[Location]) -> Result<()> {
        let message = match found.first() {
            None => format!("No definition of {name} found"),
            Some(at) if !self.jump(&at.file, at.line, None)? => {
                format!("This is the definition of {name}")
            }
            Some(_) => return Ok(()),
        };
        self.status_message = Some(message);
        Ok(())
    }

    /// What was found, in order and without duplicates.
    fn list_entries(&self, found: &[Location]) -> Vec<Reference> {
        let changed: HashSet<&str> = self.file_entries.iter().map(|e| e.path.as_str()).collect();
        let entries = found.iter().map(|at| {
            let path = path_in(self.repo.workdir(), &at.file);
            Reference {
                changed: changed.contains(path.as_str()),
                path,
                line: at.line,
                scope: at.scope.clone(),
            }
        });
        let mut entries: Vec<Reference> = entries.collect();
        entries.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        entries.dedup_by(|a, b| a.path == b.path && a.line == b.line);
        entries
    }

    /// List the uses in this repository. Libraries use each other's code too,
    /// but that is not what is being reviewed.
    fn show_references(&mut self, name: String, mut found: Vec<Location>) -> Result<()> {
        let root = self.repo.workdir().to_path_buf();
        found.retain(|at| at.file.starts_with(&root));
        let entries = self.list_entries(&found);
        match entries.as_slice() {
            [] => self.status_message = Some(format!("{name} is not used in this repository")),
            [only] => {
                self.jump(&root.join(&only.path), only.line, None)?;
                self.status_message = Some(format!("This is the only use of {name}"));
            }
            _ => {
                self.overlay = Overlay::References(ReferencesState::uses(&name, entries, &root));
            }
        }
        Ok(())
    }

    /// Go to the selected line of a list, unless it is empty.
    fn handle_go_to_reference(&mut self) -> Result<()> {
        if matches!(&self.overlay, Overlay::References(list) if list.entries.is_empty()) {
            return Ok(());
        }
        // While the list was open, there was no auto-refresh
        self.handle_refresh()?;
        if let Overlay::References(mut list) = std::mem::replace(&mut self.overlay, Overlay::None) {
            list.update(self.repo.workdir());
            let entry = &list.entries[list.selected];
            let (file, line) = (self.repo.workdir().join(&entry.path), entry.line);
            self.jump(&file, line, Some(list))?;
        }
        Ok(())
    }

    /// Go to a line of any file, and remember the way back. False if the cursor
    /// is there already.
    fn jump(&mut self, file: &Path, line: usize, list: Option<ReferencesState>) -> Result<bool> {
        let path = path_in(self.repo.workdir(), file);
        // What is shown can be another version, with other code on this line
        let text = file_line(file, line);
        let is_wanted = |ds: &DiffState, row: usize| {
            let line_there = ds.right_lines.get(row).filter(|l| l.line_no == Some(line));
            line_there.is_some_and(|l| text.as_deref().is_none_or(|text| l.source() == text))
        };
        let same_file = self.diff_state.as_ref().filter(|ds| ds.file_path == path);
        let is_there = self.active_panel == Panel::DiffView
            && same_file.is_some_and(|ds| is_wanted(ds, ds.selection.cursor));
        let shown = self.opened_file.is_none().then_some(self.selected_index);
        let shown = same_file.map(|_| shown);
        if !is_there || list.is_some() {
            self.trail.push(Place {
                entry: self.selected_file_entry().cloned(),
                diff: self.diff_state.clone(),
                panel: self.active_panel,
                list,
            });
        }
        if is_there {
            return Ok(false);
        }
        // Stay in the version that is shown, or else prefer the file's changes,
        // unless the code is on another line there
        let entries = self.file_entries.iter().enumerate();
        let entries = entries
            .filter(|(_, e)| e.path == path)
            .map(|(i, _)| Some(i));
        let entries = shown.into_iter().chain(entries).chain([None]);
        for entry in entries.collect::<Vec<_>>() {
            self.show_file(&path, entry)?;
            if self.go_to_row(is_wanted) {
                break;
            }
        }
        self.large_file_line = self.large_file_skipped.is_some().then_some((path, line));
        Ok(true)
    }

    /// Go to the first row that is wanted. False if there is none.
    fn go_to_row(&mut self, is_wanted: impl Fn(&DiffState, usize) -> bool) -> bool {
        let Some(ds) = &mut self.diff_state else {
            return false;
        };
        let row = (0..ds.right_lines.len()).find(|&row| is_wanted(ds, row));
        if let Some(row) = row {
            ds.go_to(row);
        }
        row.is_some()
    }

    // ── Review handlers ──────────────────────────────────────────────────────

    /// The keymap for the focused panel, when no overlay is open.
    pub fn panel_context(&self) -> InputContext {
        match self.active_panel {
            Panel::FileList => InputContext::FileList,
            Panel::DiffView => InputContext::DiffView,
        }
    }

    /// While several lines are selected, auto-refresh is paused so the code
    /// doesn't change under the reviewer.
    pub fn is_selecting(&self) -> bool {
        self.diff_state
            .as_ref()
            .is_some_and(|ds| ds.selection.rows().len() > 1)
    }

    /// What is selected, such as "src/main.rs:12-14 (4 lines)".
    pub fn selection_label(&self) -> String {
        self.diff_state
            .as_ref()
            .and_then(|ds| Comment::on_rows(ds, ds.selection.rows()))
            .map(|mut c| {
                // The header already says which commit is shown
                c.commit = None;
                c.label()
            })
            .unwrap_or_default()
    }

    fn drop_selection(&mut self) {
        if let Some(ds) = &mut self.diff_state {
            ds.selection = Selection::at(ds.selection.cursor);
        }
    }

    fn move_cursor(&mut self, delta: isize, extend: bool) {
        self.status_message = None;
        let Some(ds) = &mut self.diff_state else {
            return;
        };
        let last = ds.left_lines.len().saturating_sub(1);
        let cursor = &mut ds.selection.cursor;
        *cursor = cursor.saturating_add_signed(delta).min(last);
        if !extend {
            ds.selection = Selection::at(*cursor);
        }
        ds.keep_cursor_in_view();
    }

    fn handle_page(&mut self, down: bool) {
        self.status_message = None;
        let Some(ds) = &mut self.diff_state else {
            return;
        };
        let page = ds.viewport_height.saturating_sub(1).max(1) as isize;
        let page = if down { page } else { -page };
        let last = ds.left_lines.len().saturating_sub(1);
        ds.scroll = ds.scroll.saturating_add_signed(page).min(ds.last_scroll());
        // The cursor moves along, and only leaves the middle at the file's ends
        let top = match ds.scroll {
            0 => 0,
            scroll => scroll + ds.scroll_margin(),
        };
        let bottom = if ds.scroll == ds.last_scroll() {
            last
        } else {
            (ds.scroll + ds.viewport_height).saturating_sub(ds.scroll_margin() + 1)
        };
        let row = ds.selection.cursor.saturating_add_signed(page);
        ds.selection = Selection::at(row.max(top).min(bottom));
    }

    fn handle_write_comment(&mut self) {
        let comment = self
            .diff_state
            .as_ref()
            .and_then(|ds| Comment::on_rows(ds, ds.selection.rows()));
        self.draft = comment.map(CommentDraft::new);
    }

    /// Copy the selected lines, to ask someone about them.
    fn handle_copy_lines(&mut self) {
        let Some(ds) = &self.diff_state else {
            return;
        };
        let Some(lines) = Comment::on_rows(ds, ds.selection.rows()) else {
            return;
        };
        self.status_message = Some(match (self.clipboard)(&lines.snippet()) {
            Ok(how) => {
                self.drop_selection();
                format!("Copied {}{how}", lines.label())
            }
            Err(e) => e.to_string(),
        });
    }

    /// Whether typing goes to a text field, or chooses a name, instead of
    /// going to the keymap.
    pub fn is_typing(&self) -> bool {
        self.draft.is_some()
            || self.names.is_some()
            || match &self.overlay {
                Overlay::FilePicker(_) => true,
                Overlay::References(list) => list.search.is_some(),
                _ => false,
            }
    }

    /// Handle terminal input for the comment box, the file picker, the search in
    /// files, or the letters on names.
    pub fn handle_text_event(&mut self, event: &crossterm::event::Event) -> Result<()> {
        if self.draft.is_some() {
            self.handle_draft_event(event);
        } else if self.names.is_some() {
            self.handle_name_event(event)?;
        } else {
            self.handle_picker_event(event)?;
        }
        Ok(())
    }

    fn handle_picker_event(&mut self, event: &crossterm::event::Event) -> Result<()> {
        let action = match &mut self.overlay {
            Overlay::FilePicker(state) => state.handle_event(event),
            Overlay::References(ReferencesState {
                search: Some(search),
                selected,
                entries,
                ..
            }) => picker::handle_event(&mut search.query, selected, entries.len(), event),
            _ => return Ok(()),
        };
        match action {
            PickerAction::Continue => {}
            PickerAction::Search => self.search(),
            PickerAction::Cancel => {
                self.overlay = Overlay::None;
                self.looking_up = None;
                self.lsp.cancel();
            }
            PickerAction::Open => {
                if let Overlay::FilePicker(state) = &self.overlay {
                    if let Some(path) = state.selected_file().map(String::from) {
                        self.overlay = Overlay::None;
                        self.open_file(path)?;
                    }
                    return Ok(());
                }
                // Until then, the list is of what was typed before
                if self.is_looking_up() {
                    self.check_lookup(Duration::from_millis(200))?;
                }
                if !self.is_looking_up() {
                    self.handle_go_to_reference()?;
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
        self.trail.clear();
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
                self.drop_selection();
                self.status_message = Some(format!(
                    "Comment saved, {} to send (Space s: send review)",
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

    /// Read what is on disk, since the same worktree may be open in another
    /// stage-rs. False if that fails.
    fn load_comments(&mut self) -> bool {
        self.agent_waiting = self.store.is_agent_waiting(self.repo.workdir());
        match self.store.pending(self.repo.workdir()) {
            Ok(comments) => self.comments = comments,
            Err(e) => {
                self.status_message = Some(format!("Cannot load review comments: {e}"));
                return false;
            }
        }
        true
    }

    /// Change the unsent comments. Works on what is on disk, as `load_comments`.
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
        // It can be about the staged changes, the later ones, or both
        let entries = self.file_entries.iter().enumerate();
        let entries = entries.filter(|(_, e)| e.path == comment.path);
        for entry in entries.map(|(i, _)| i).collect::<Vec<_>>() {
            self.trail.clear();
            self.show_file(&comment.path, Some(entry))?;
            if self.go_to_row(|ds, row| comment.covers(ds, row)) {
                return Ok(());
            }
        }
        self.open_file(comment.path.clone())?;
        if self.large_file_skipped.is_some() {
            self.large_file_line = Some((comment.path, comment.start));
        } else if !self.go_to_row(|ds, row| comment.covers(ds, row)) && self.diff_state.is_some() {
            self.status_message = Some("The commented lines have changed".into());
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
        if !self.load_comments() {
            return;
        }
        if self.comments.is_empty() && !self.agent_waiting {
            self.status_message = Some(match self.store.last_prompt(self.repo.workdir()) {
                Ok(last) => last.map_or(NO_COMMENTS.into(), |last| self.copy_again(&last)),
                Err(e) => format!("Cannot load prompts: {e}"),
            });
            self.store.mark_read(self.repo.workdir());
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
            self.store.mark_read(self.repo.workdir());
            (self.clipboard)(&prompt)
                .map(|how| format!("Copied a prompt with {count}{how} (Space s: copy again)"))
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
            Ok(how) => format!(
                "Copied the prompt with {} again{how}",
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
        self.trail.clear();
        self.file_entries = files;
        self.selected_index = same_file.unwrap_or(0);
        self.opened_file = None;
        self.overlay = Overlay::None;
        self.active_panel = Panel::FileList;
        self.status_message = None;
        self.load_selected_diff()
    }

    /// The selected row of the open popup, and how many rows it has.
    fn overlay_row(&mut self) -> Option<(&mut usize, usize)> {
        Some(match &mut self.overlay {
            Overlay::GitLog { entries, selected } => (selected, entries.len()),
            Overlay::CommentList { selected } => (selected, self.comments.len()),
            Overlay::References(list) => (&mut list.selected, list.entries.len()),
            Overlay::Hover(hover) => {
                let (_, last) = hover.layout(self.term_size);
                (&mut hover.scroll, last + 1)
            }
            Overlay::PromptHistory(list) => (&mut list.selected, list.entries.len()),
            // Gets its keys through handle_text_event
            Overlay::FilePicker(_) | Overlay::None => return None,
        })
    }

    fn handle_move(&mut self, down: bool) -> Result<()> {
        let step = if down { 1 } else { -1 };
        if let Some((selected, count)) = self.overlay_row() {
            let last = count.saturating_sub(1);
            *selected = selected.saturating_add_signed(step).min(last);
        } else if self.active_panel == Panel::FileList {
            self.select_next_file(down)?;
        } else {
            self.move_cursor(step, false);
        }
        Ok(())
    }

    /// Move in the file list, around the ends. From a file that isn't in the
    /// list, go back to the one that was selected.
    fn select_next_file(&mut self, down: bool) -> Result<()> {
        self.trail.clear();
        let count = self.file_entries.len();
        if self.opened_file.take().is_none() && count > 0 {
            let step = if down { 1 } else { count - 1 };
            self.selected_index = (self.selected_index + step) % count;
        }
        self.load_selected_diff()?;
        // Not where the cursor was in the file's other changes
        if let Some(ds) = &mut self.diff_state {
            ds.go_to_hunk(0);
        }
        Ok(())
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
        let position = |is: &dyn Fn(&FileEntry) -> bool| self.file_entries.iter().position(is);
        position(&|e| e.path == path && e.status == *status)
            // A file that moved sections (e.g. unstaged → staged) is still the same file
            .or_else(|| position(&|e| e.path == path))
            .or_else(|| position(&|e| e.old_path.as_deref() == Some(path)))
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
        let (path, old_path, source) = if let Some(path) = &self.opened_file {
            (path.clone(), None, DiffSource::WorkingTree)
        } else if let Some(entry) = self.selected_file_entry() {
            let source = match (&self.commit, &entry.status) {
                (Some(commit), _) => DiffSource::Commit(commit.oid),
                (None, FileStatus::Staged(_)) => DiffSource::Staged,
                _ => DiffSource::WorkingTree,
            };
            (entry.path.clone(), entry.old_path.clone(), source)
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

        let content = self
            .repo
            .get_diff_content(&path, old_path.as_deref(), source);
        match content {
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
                let prev = self.diff_state.as_ref();
                let mut ds = DiffState {
                    file_path: path,
                    old_path,
                    left_lines,
                    right_lines,
                    hunks,
                    scroll: 0,
                    viewport_height: prev.map_or(24, |ds| ds.viewport_height),
                    source,
                    h_scroll: 0,
                    content_hash,
                    selection: Selection::at(0),
                };
                let same_file = |prev: &&DiffState| {
                    prev.file_path == ds.file_path && prev.source.commit() == source.commit()
                };
                if let Some(prev) = prev.filter(same_file) {
                    // The file changed: stay on the same code, at the same height
                    let row = prev.cursor_in(&ds);
                    ds.selection = Selection::at(row);
                    ds.scroll = (row + prev.scroll).saturating_sub(prev.selection.cursor);
                    ds.h_scroll = prev.h_scroll;
                    ds.keep_cursor_in_view();
                } else {
                    ds.go_to_hunk(0);
                }
                self.diff_state = Some(ds);
            }
            Err(_) => {
                self.diff_state = None;
                self.status_message = Some(format!("Cannot diff: {path}"));
            }
        }
        Ok(())
    }
}

/// The path of a file as it is shown. A library's file is outside the
/// repository, and keeps its full path.
fn path_in(root: &Path, file: &Path) -> String {
    let path = file.strip_prefix(root).unwrap_or(file);
    path.to_string_lossy().into_owned()
}

/// A line of a file on disk, counted from 1.
fn file_line(file: &Path, line: usize) -> Option<String> {
    let text = git::read_text(file).ok()?;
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

    fn location(file: &Path, line: usize) -> Location {
        Location {
            file: file.into(),
            line,
            scope: String::new(),
        }
    }

    #[test]
    fn test_overlay_is_active() {
        assert!(!Overlay::None.is_active());
        assert!(Overlay::GitLog {
            entries: Vec::new(),
            selected: 0,
        }
        .is_active());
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
        app.update(Message::AutoRefresh).unwrap();

        assert!(app.file_entries.is_empty());
        assert!(app.diff_state.is_none());
    }

    #[test]
    fn test_viewed_worktree_deleted_keeps_running() {
        // `rm -rf` leaves git's metadata behind, `git worktree remove` doesn't
        for (remove_metadata, file) in [
            (false, "agent.txt"),
            (true, "agent.txt"),
            (false, "hello.txt"), // without changes
        ] {
            let tr = TestRepo::with_initial_commit();
            let (_dir, wt_path) = tr.add_worktree("feature-wt");
            std::fs::write(wt_path.join("agent.txt"), "agent work\n").unwrap();
            let mut app = App::new(&wt_path.to_string_lossy()).unwrap();
            app.open_file(file.into()).unwrap();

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
    fn test_going_to_a_line_of_a_large_file() {
        let tr = TestRepo::with_initial_commit();
        let line = "x".repeat(99) + "\n";
        tr.add_and_commit("large.txt", &line.repeat(11_000), "add");
        tr.write_file("hello.txt", "changed\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        let found = [location(&tr.workdir().join("large.txt"), 9_000)];
        app.show_definition("x", &found).unwrap();
        app.update(Message::AutoRefresh).unwrap();
        assert!(app.large_file_skipped.is_some() && app.diff_state.is_none());

        app.update(Message::SwitchPanel).unwrap();
        assert_eq!(app.active_panel, Panel::DiffView);
        let ds = app.diff_state.as_ref().unwrap();
        assert_eq!(ds.selection, Selection::at(8_999));
        app.update(Message::Back).unwrap();
        assert_eq!(app.diff_state.as_ref().unwrap().file_path, "hello.txt");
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
        assert_eq!(line_after(&[MoveDown, OpenEditor]), 2);
        assert_eq!(line_after(&[MoveDown, OpenEditor]), 3, "removed line");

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

    fn no_clipboard(_: &str) -> Result<&'static str> {
        Err(color_eyre::eyre::eyre!("No clipboard tool found"))
    }

    /// An app viewing `path`, with its reviews kept in `data`.
    fn review_app(path: &str, data: &tempfile::TempDir) -> App {
        let mut app = App::new(path).unwrap();
        app.store = Store::at(data.path().to_path_buf());
        app.clipboard = |text| {
            COPIED.set(text.into());
            Ok("")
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
        update_all(&mut app, &[SwitchPanel, MoveUp, ExtendDown, ExtendDown]);
        write_comment(&mut app, "Why uppercase?");
        assert!(!app.is_selecting());
        assert_eq!(app.comments[0].location(), "a.rs:2-3");
        assert_eq!(app.comments[0].excerpt, ["-two", "+TWO", "+\tnew"]);

        update_all(&mut app, &[NextChange]);
        write_comment(&mut app, "Keep this.");
        assert_eq!(app.comments[1].location(), "a.rs (removed, old line 4)");

        // Unsent comments survive a restart
        let mut app = review_app(&tr.path_str(), &data);
        assert_eq!(app.comments.len(), 2);

        app.update(CopyReviewPrompt).unwrap();
        assert!(app.comments.is_empty());
        assert_eq!(
            app.status_message.as_deref(),
            Some("Copied a prompt with 2 comments (Space s: copy again)")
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
        update_all(&mut app, &[SwitchPanel, MoveUp]);

        let state = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            (ds.selection.rows(), ds.scroll)
        };
        assert_eq!(state(&app), (0..1, 0));
        update_all(&mut app, &[MoveDown; 12]);
        assert_eq!(state(&app), (12..13, 6), "three lines below stay visible");
        update_all(&mut app, &[ExtendUp; 11]);
        assert_eq!(state(&app), (1..13, 0));
        update_all(&mut app, &[MoveDown; 60]);
        assert_eq!(state(&app), (49..50, 40));
        app.update(PageUp).unwrap();
        assert_eq!(state(&app), (37..38, 31));

        // The terminal gets smaller, down to no room for the diff at all
        for height in [4, 0] {
            app.diff_state.as_mut().unwrap().set_viewport_height(height);
            update_all(&mut app, &[MoveDown, PageUp, PageDown, MoveUp]);
        }
    }

    #[test]
    fn test_next_change_goes_through_all_files() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.txt", "1\n2\n3\n", "add a");
        tr.write_file("a.txt", "one\n2\nthree\n");
        tr.write_file("b.txt", "new\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        let mut row_after = |message: Message| {
            app.update(message).unwrap();
            let ds = app.diff_state.as_ref().unwrap();
            let done = app.status_message.is_some();
            (ds.file_path.clone(), ds.selection.cursor, done)
        };
        use Message::*;

        // Rows in a.txt: -1, +one, 2, -3, +three
        assert_eq!(row_after(NextChange), ("a.txt".into(), 1, false));
        assert_eq!(row_after(NextChange), ("a.txt".into(), 4, false));
        assert_eq!(row_after(NextChange), ("b.txt".into(), 0, false));
        assert_eq!(row_after(NextChange), ("b.txt".into(), 0, true));
        assert_eq!(row_after(PrevChange), ("a.txt".into(), 4, false));
        assert_eq!(row_after(PrevChange), ("a.txt".into(), 1, false));
        assert_eq!(row_after(PrevChange), ("a.txt".into(), 1, true));
    }

    #[test]
    fn test_the_file_list_starts_at_the_first_change() {
        let tr = TestRepo::with_initial_commit();
        let text = |first: &str, last: &str| format!("{first}{}{last}", "same\n".repeat(30));
        tr.add_and_commit("a.txt", &text("", ""), "add a");
        tr.write_file("a.txt", &text("staged\n", ""));
        tr.stage_all();
        tr.write_file("a.txt", &text("staged\n", "later\n"));
        let mut app = App::new(&tr.path_str()).unwrap();
        let cursor = |app: &App| app.diff_state.as_ref().unwrap().selection;
        use Message::*;

        assert_eq!(cursor(&app), Selection::at(31));
        app.update(MoveDown).unwrap();
        assert_eq!(cursor(&app), Selection::at(0), "the staged change");

        // Selected lines would pause the refresh of the file list
        update_all(&mut app, &[SwitchPanel, ExtendDown]);
        assert!(app.is_selecting());
        app.update(SwitchPanel).unwrap();
        assert!(!app.is_selecting());
    }

    #[test]
    fn test_cursor_stays_on_the_code_when_the_file_changes() {
        let tr = TestRepo::with_initial_commit();
        let lines = |from: usize| (from..=50).map(|i| format!("{i}\n")).collect::<String>();
        tr.add_and_commit("a.txt", &lines(1), "add");
        tr.write_file("a.txt", &lines(5));
        let mut app = App::new(&tr.path_str()).unwrap();
        app.diff_state.as_mut().unwrap().viewport_height = 10;
        use Message::*;
        update_all(&mut app, &[SwitchPanel]);
        update_all(&mut app, &[MoveDown; 19]);
        let state = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            let (row, scroll) = (ds.selection.cursor, ds.scroll);
            let old = ds.left_lines[row].content.clone();
            (old, ds.right_lines[row].content.clone(), row - scroll)
        };
        let before = state(&app);
        assert_eq!(before, ("20".into(), "20".into(), 6));

        tr.write_file("a.txt", &format!("new\nlines\n{}", lines(8)));
        app.update(AutoRefresh).unwrap();
        assert_eq!(state(&app), before, "code was added and removed above");

        // On a removed line, which stays where it was
        app.update(PrevChange).unwrap();
        assert_eq!(state(&app).1, "new", "changes begin at their new code");
        update_all(&mut app, &[MoveUp; 7]);
        let removed = state(&app);
        assert_eq!((removed.0.as_str(), removed.1.as_str()), ("1", ""));
        tr.write_file("a.txt", &format!("other\n{}", lines(8)));
        app.update(AutoRefresh).unwrap();
        assert_eq!(state(&app).0, "1");

        // The code is gone: go to what replaced it, and never out of the file
        update_all(&mut app, &[MoveDown; 60]);
        tr.write_file("a.txt", "x\ny\n");
        app.update(AutoRefresh).unwrap();
        assert_eq!(state(&app).1, "y");
        tr.write_file("a.txt", "");
        app.update(AutoRefresh).unwrap();
        update_all(&mut app, &[MoveUp, ExtendDown, PageDown, GoToDefinition]);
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
        update_all(&mut app, &[SwitchPanel]);
        update_all(&mut app, &[MoveDown; 39]);
        write_comment(&mut app, "typo");
        select_path(&mut app, "other.txt");
        write_comment(&mut app, "second");

        update_all(&mut app, &[OpenCommentList, EditComment]);
        type_and_save(&mut app, " fixed");
        let texts: Vec<_> = app.comments.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["typo fixed", "second"]);

        update_all(&mut app, &[OpenCommentList, GoToComment]);
        let ds = app.diff_state.as_ref().unwrap();
        assert_eq!(ds.file_path, "long.txt");
        assert_eq!(ds.selection.rows(), 39..40);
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
    fn test_comments_are_found_after_the_code_is_staged_or_committed() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.txt", "one\ntwo\n", "add a");
        tr.write_file("a.txt", "one\nnew\ntwo\n");
        tr.stage_all();
        tr.write_file("a.txt", "one\nnew\ntwo\nlast\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        use Message::*;

        // On the staged change, which is second in the list
        update_all(&mut app, &[MoveDown, SwitchPanel]);
        assert_eq!(app.selection_label(), "a.txt:2");
        write_comment(&mut app, "why?");
        let find = |app: &mut App| {
            update_all(app, &[SwitchPanel, MoveUp, OpenCommentList, GoToComment]);
            assert_eq!(app.status_message, None);
            assert_eq!(app.selection_label(), "a.txt:2");
        };
        find(&mut app);
        tr.stage_all();
        app.update(AutoRefresh).unwrap();
        find(&mut app);
        tr.add_and_commit("a.txt", "one\nnew\ntwo\nlast\n", "agent commit");
        app.update(AutoRefresh).unwrap();
        find(&mut app);
    }

    #[test]
    fn test_two_windows_on_a_worktree_share_the_comments() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("a.txt", "a\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut first = review_app(&tr.path_str(), &data);
        let mut second = review_app(&tr.path_str(), &data);
        use Message::*;

        first.update(SwitchPanel).unwrap();
        write_comment(&mut first, "Why?");
        second.update(CopyReviewPrompt).unwrap();
        assert!(COPIED.take().contains("Why?"));
        // Not a second time from the window where it was written
        first.update(AutoRefresh).unwrap();
        assert!(first.comments.is_empty());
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

        update_all(&mut app, &[SwitchPanel, PageDown, PageUp, PageDown]);
        let ds = app.diff_state.as_ref().unwrap();
        assert_eq!((ds.scroll, ds.selection.rows()), (9, 12..13));
        update_all(&mut app, &[MoveDown, ExtendDown]);
        write_comment(&mut app, "Does this exist already?");
        assert_eq!(app.comments[0].location(), "new.rs:14-15");
        assert_eq!(app.comments[0].excerpt, ["+line 14", "+line 15"]);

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
        update_all(&mut app, &[SwitchPanel, MoveUp, MoveUp]);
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
        update_all(&mut app, &[MoveDown]);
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
        update_all(
            &mut app,
            &[AutoRefresh, OpenCommentList, MoveDown, GoToComment],
        );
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
        update_all(&mut app, &[SwitchPanel]);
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
        update_all(&mut app, &[SwitchPanel]);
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
    fn test_copy_lines_to_ask_someone() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "one\ntwo\n", "add a");
        tr.write_file("a.rs", "one\n\tTWO\nthree\n");
        let data = tempfile::TempDir::new().unwrap();
        let mut app = review_app(&tr.path_str(), &data);
        let copied = |app: &mut App, messages: &[Message]| {
            update_all(app, messages);
            app.update(Message::CopyLines).unwrap();
            COPIED.take()
        };

        // Rows: one, -two, +TWO, +three
        use Message::*;
        update_all(&mut app, &[SwitchPanel, MoveDown, MoveDown]);
        let new = copied(&mut app, &[ExtendUp]);
        assert_eq!(new, "a.rs:2-3\n```\n\tTWO\nthree\n```");
        assert!(!app.is_selecting());
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("Copied a.rs:2-3 (2 lines)"));

        // Next to other code, removed code has to be marked
        let old = copied(&mut app, &[MoveUp]);
        assert_eq!(old, "a.rs (removed, old line 2)\n```\ntwo\n```");
        let both = copied(&mut app, &[ExtendDown]);
        assert_eq!(both, "a.rs:2\n```diff\n-two\n+\tTWO\n```");

        app.clipboard = no_clipboard;
        app.update(CopyLines).unwrap();
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("No clipboard tool found"));
    }

    #[test]
    fn test_other_encodings_are_shown_but_binary_files_are_not() {
        let tr = TestRepo::with_initial_commit();
        let file = tr.workdir().join("a.c");
        std::fs::write(&file, b"/* \xf6 */\nint f;\n").unwrap();
        let mut app = App::new(&tr.path_str()).unwrap();
        let ds = app.diff_state.as_ref().unwrap();
        assert_eq!(ds.right_lines[0].source(), "/* \u{fffd} */");
        assert_eq!(file_line(&file, 2).as_deref(), Some("int f;"));

        let is_hidden = |app: &mut App| {
            app.status_message = None;
            app.update(Message::AutoRefresh).unwrap();
            assert!(app.diff_state.is_none());
            assert_eq!(app.status_message.as_deref(), Some("Cannot diff: a.c"));
        };
        std::fs::write(&file, b"\x89PNG\0").unwrap();
        is_hidden(&mut app);
        tr.stage_all();
        is_hidden(&mut app);
        // Staged, and then deleted
        std::fs::remove_file(&file).unwrap();
        let mut app = App::new(&tr.path_str()).unwrap();
        let entry = app.selected_file_entry().unwrap();
        assert_eq!(entry.status.short_label(), "D");
        is_hidden(&mut app);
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
        update_all(&mut app, &[SwitchPanel]);
        write_comment(&mut app, "Why?");
        app.update(CopyReviewPrompt).unwrap();
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("Sent 1 comment to the agent"));
        assert!(last(&app).prompt.contains("Why?"));
        assert_eq!(COPIED.take(), "");
        assert!(!app.agent_waiting && app.comments.is_empty());
        // The agent had just been stopped, so the next `wait` gets the review
        app.store.wait_for_review(&tr.workdir()).unwrap();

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
            let line = &ds.right_lines[ds.selection.cursor];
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
        update_all(&mut app, &[SwitchPanel]);
        let call = shown(&app);
        assert_eq!(call, ("a.rs".into(), Some(2), "\tf();".into()));

        let lib = tr.workdir().join("lib.rs");
        app.show_definition("f", &[location(&lib, 5)]).unwrap();
        assert_eq!(shown(&app), ("lib.rs".into(), Some(5), "fn f() {}".into()));
        assert!(app.selected_file_entry().is_some_and(unstaged));
        app.show_definition("f", &[location(&lib, 5)]).unwrap();
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("This is the definition of f"));

        // On to a library, which has no changes and can be commented on
        let library = data.path().join("dep.rs");
        std::fs::write(&library, "x\ny\n").unwrap();
        app.show_definition("y", &[location(&library, 2)]).unwrap();
        let path = library.to_string_lossy().into_owned();
        assert_eq!(shown(&app), (path.clone(), Some(2), "y".into()));
        assert!(app.diff_state.as_ref().unwrap().hunks.is_empty());
        write_comment(&mut app, "Use this");
        assert_eq!(app.comments[0].path, path);

        app.update(Back).unwrap();
        assert_eq!(shown(&app).0, "lib.rs");
        assert!(app.selected_file_entry().is_some_and(unstaged));
        // Selected lines come first
        update_all(&mut app, &[ExtendUp, Back]);
        assert_eq!(shown(&app).0, "lib.rs");
        app.update(Back).unwrap();
        assert_eq!(shown(&app), call);
        assert_eq!(app.active_panel, Panel::DiffView);
        app.update(Back).unwrap();
        assert_eq!(app.active_panel, Panel::FileList);

        // Choosing another file means going on with something else
        app.show_definition("f", &[location(&lib, 5)]).unwrap();
        update_all(&mut app, &[SwitchPanel, MoveDown, SwitchPanel, Back]);
        assert_eq!(app.active_panel, Panel::FileList);
    }

    #[test]
    fn test_the_way_back_ends_where_another_file_is_chosen() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("lib.rs", "fn f() {}\n", "add lib");
        tr.write_file("a.rs", "f();\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        let found = [location(&tr.workdir().join("lib.rs"), 1)];
        app.show_definition("f", &found).unwrap();
        assert_eq!(app.trail.len(), 1);
        app.open_file("hello.txt".into()).unwrap();
        app.update(Message::Back).unwrap();
        assert_eq!(app.active_panel, Panel::FileList);

        // The answer can come when nothing is shown any more
        tr.add_and_commit("a.rs", "f();\n", "agent commit");
        app.opened_file = None;
        app.update(Message::AutoRefresh).unwrap();
        assert!(app.diff_state.is_none());
        app.show_definition("f", &found).unwrap();
        assert_eq!(app.diff_state.as_ref().unwrap().file_path, "lib.rs");
        assert_eq!(app.status_message, None);
    }

    #[test]
    fn test_go_through_the_uses_of_a_name() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("other.rs", "1\n  f(2);\n", "add other");
        tr.write_file("a.rs", "fn f() {}\nf(0);\nf(1);\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        let used = |path: &str, line| location(&tr.workdir().join(path), line);
        let place = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            let line = ds.right_lines[ds.selection.cursor].line_no.unwrap();
            (ds.file_path.clone(), line)
        };
        let is_listed = |app: &App| matches!(app.overlay, Overlay::References(_));
        use Message::*;
        app.update(SwitchPanel).unwrap();
        let start = place(&app);

        // Twice on one line, and in a library
        let library = location(Path::new("/lib/dep.rs"), 1);
        let found = [
            used("other.rs", 2),
            used("a.rs", 3),
            used("a.rs", 3),
            library,
        ];
        app.show_references("f".into(), found.to_vec()).unwrap();
        let Overlay::References(list) = &app.overlay else {
            panic!("expected a list");
        };
        let entries: Vec<_> = list
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.line, e.changed))
            .collect();
        assert_eq!(entries, [("a.rs", 3, true), ("other.rs", 2, false)]);
        assert_eq!(list.files["other.rs"], ["1", "  f(2);"]);

        // Back from a use is the list, to go on with the next one
        update_all(&mut app, &[MoveDown, MoveDown, GoToReference]);
        assert_eq!(place(&app), ("other.rs".into(), 2));
        assert!(!is_listed(&app));
        // The server may still be finding out which functions the uses are in
        let in_function = Location {
            scope: "impl A › g".into(),
            ..used("other.rs", 2)
        };
        app.add_scopes(&[in_function]);
        app.update(Back).unwrap();
        let Overlay::References(list) = &app.overlay else {
            panic!("expected the list again");
        };
        let scopes: Vec<_> = list.entries.iter().map(|e| e.scope.as_str()).collect();
        assert_eq!(scopes, ["", "impl A › g"]);
        assert_eq!(place(&app), start);
        update_all(&mut app, &[MoveUp, GoToReference]);
        assert_eq!(place(&app), ("a.rs".into(), 3));
        update_all(&mut app, &[Back, CloseOverlay]);
        assert_eq!(place(&app), start);

        // The agent adds a line above, both here and at a use in the list
        app.show_references("f".into(), found.to_vec()).unwrap();
        update_all(&mut app, &[MoveDown, GoToReference]);
        tr.write_file("a.rs", "// new\nfn f() {}\nf(0);\nf(1);\n");
        tr.write_file("other.rs", "0\n1\n  f(2);\n");
        update_all(&mut app, &[AutoRefresh, Back]);
        assert_eq!(place(&app), (start.0.clone(), start.1 + 1));
        tr.write_file("other.rs", "0\n0\n1\n  f(2);\n");
        app.update(GoToReference).unwrap();
        assert_eq!(place(&app), ("other.rs".into(), 4));
        // The use that the cursor is on leads back to the list as well
        app.show_references("f".into(), vec![used("other.rs", 4), used("a.rs", 4)])
            .unwrap();
        update_all(&mut app, &[MoveDown, GoToReference]);
        assert!(!is_listed(&app));
        app.update(Back).unwrap();
        assert!(is_listed(&app));
        update_all(&mut app, &[CloseOverlay, Back, CloseOverlay]);
        tr.write_file("other.rs", "1\n  f(2);\n");

        // One use needs no list
        app.show_references("f".into(), found[..1].to_vec())
            .unwrap();
        assert_eq!(place(&app), ("other.rs".into(), 2));
        app.show_references("f".into(), found[3..].to_vec())
            .unwrap();
        let message = app.status_message.as_deref();
        assert_eq!(message, Some("f is not used in this repository"));
    }

    #[test]
    fn test_search_in_files() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "one\nmax = 1\n", "add a");
        tr.add_and_commit("b.txt", "Max [1]\n", "add b");
        let mut app = App::new(&tr.path_str()).unwrap();
        let press = |app: &mut App, code| {
            let key = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
            app.handle_text_event(&key).unwrap();
        };
        let wait = |app: &mut App| {
            while app.is_looking_up() {
                app.check_lookup(Duration::from_secs(1)).unwrap();
            }
        };
        let listed = |app: &App| -> Vec<(String, usize)> {
            let Overlay::References(list) = &app.overlay else {
                panic!("the list is closed");
            };
            let entries = list.entries.iter();
            entries.map(|e| (e.path.clone(), e.line)).collect()
        };
        use Message::*;

        // The list follows what is typed
        app.update(OpenSearch).unwrap();
        press(&mut app, KeyCode::Enter);
        assert_eq!(listed(&app), []);
        for c in "max".chars() {
            assert!(app.is_typing());
            press(&mut app, KeyCode::Char(c));
        }
        wait(&mut app);
        let both = [("a.rs".to_string(), 2), ("b.txt".to_string(), 1)];
        assert_eq!(listed(&app), both);

        // Nothing has changed, so there was no diff. Back is the list, to go on
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.diff_state.as_ref().unwrap().file_path, "b.txt");
        assert!(!app.is_typing());
        // Files that the agent writes meanwhile are found too
        tr.write_file("a.rs", "one\n");
        tr.write_file("new.rs", "max\nmax [\n");
        app.update(Back).unwrap();
        assert_eq!(listed(&app), both);
        press(&mut app, KeyCode::Char(' '));
        wait(&mut app);
        assert_eq!(listed(&app), [("b.txt".into(), 1), ("new.rs".into(), 2)]);
        press(&mut app, KeyCode::Backspace);
        wait(&mut app);
        assert_eq!(listed(&app).len(), 3);

        // Enter doesn't open what was found for the text before
        app.handle_text_event(&Event::Paste(" [1".into())).unwrap();
        let (finish, is_finished) = std::sync::mpsc::channel::<()>();
        app.lsp.run(move |_| {
            let _ = is_finished.recv();
            Found::Hover(String::new())
        });
        press(&mut app, KeyCode::Enter);
        assert!(app.is_typing(), "the search takes long");
        drop(finish);
        app.search();
        press(&mut app, KeyCode::Down);
        wait(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.diff_state.as_ref().unwrap().file_path, "b.txt");

        // Closed before anything is found
        update_all(&mut app, &[Back]);
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Esc);
        assert!(!app.is_looking_up() && !app.is_typing());
        assert!(app.lsp.answer(Duration::from_millis(50)).is_none());
        assert_eq!(app.active_panel, Panel::FileList);

        // Only the file that is shown, which can be in a library
        let data = tempfile::TempDir::new().unwrap();
        let library = data.path().join("dep.rs");
        std::fs::write(&library, "x\nmax\n").unwrap();
        let library_path = library.to_string_lossy().into_owned();
        for (file, line) in [(library_path, 2), ("new.rs".into(), 1)] {
            app.open_file(file.clone()).unwrap();
            app.update(SearchThisFile).unwrap();
            for c in "max".chars() {
                press(&mut app, KeyCode::Char(c));
            }
            wait(&mut app);
            assert!(listed(&app).iter().all(|(path, _)| *path == file));
            press(&mut app, KeyCode::Enter);
            let ds = app.diff_state.as_ref().unwrap();
            let at = ds.right_lines[ds.selection.cursor].line_no;
            assert_eq!((&ds.file_path, at), (&file, Some(line)));
            // Still only this file after coming back
            app.update(Back).unwrap();
            press(&mut app, KeyCode::Backspace);
            wait(&mut app);
            let is_here = |(path, _): &(String, usize)| *path == file;
            assert!(!listed(&app).is_empty() && listed(&app).iter().all(is_here));
            press(&mut app, KeyCode::Esc);
        }
    }

    /// Search, and open the first line that is found.
    fn open_found(app: &mut App, message: Message, text: &str) {
        use crossterm::event::{Event, KeyCode, KeyEvent};
        app.update(message).unwrap();
        app.handle_text_event(&Event::Paste(text.into())).unwrap();
        while app.is_looking_up() {
            app.check_lookup(Duration::from_secs(1)).unwrap();
        }
        let enter = Event::Key(KeyEvent::from(KeyCode::Enter));
        app.handle_text_event(&enter).unwrap();
        assert!(!app.is_typing(), "{text} is not found");
    }

    #[test]
    fn test_a_found_line_is_opened_in_the_right_version() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.rs", "one\ntwo\nthree\n", "add a");
        tr.add_and_commit("a.rs", "old\ntwo\nthree\n", "change a");
        tr.write_file("a.rs", "staged\ntwo\nthree\n");
        tr.stage_all();
        tr.write_file("a.rs", "staged\ntwo\nlater\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        let place = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            let line = ds.right_lines[ds.selection.cursor].source().to_string();
            (ds.source, line, app.active_panel)
        };
        use Message::*;

        // It is staged and changed again: stay in the version that is shown
        for (index, source) in [DiffSource::WorkingTree, DiffSource::Staged]
            .into_iter()
            .enumerate()
        {
            app.selected_index = index;
            app.update(AutoRefresh).unwrap();
            app.load_selected_diff().unwrap();
            app.active_panel = Panel::DiffView;
            assert_eq!(place(&app).0, source);
            open_found(&mut app, SearchThisFile, "two");
            assert_eq!(place(&app), (source, "two".into(), Panel::DiffView));
            // The staged version doesn't have this line
            open_found(&mut app, SearchThisFile, "later");
            let later = (DiffSource::WorkingTree, "later".into(), Panel::DiffView);
            assert_eq!(place(&app), later);
            app.trail.clear();
        }

        // From the file list, with the cursor on the line that is found
        app.active_panel = Panel::FileList;
        open_found(&mut app, OpenSearch, "later");
        assert_eq!(app.active_panel, Panel::DiffView);
        update_all(&mut app, &[Back, CloseOverlay]);
        assert_eq!(app.active_panel, Panel::FileList);

        // The commit has other code on the line that the cursor is on
        update_all(&mut app, &[OpenGitLog, ViewCommit, SwitchPanel]);
        assert_eq!(place(&app).1, "old");
        open_found(&mut app, OpenSearch, "staged");
        let now = (DiffSource::WorkingTree, "staged".into(), Panel::DiffView);
        assert_eq!(place(&app), now);
        update_all(&mut app, &[Back, CloseOverlay]);
        assert_eq!(place(&app).1, "old");
    }

    #[test]
    fn test_back_from_the_notice_about_a_large_file() {
        let tr = TestRepo::with_initial_commit();
        let large = "x\n".repeat(LARGE_FILE_THRESHOLD as usize / 2) + "needle\n";
        tr.add_and_commit("large.txt", &large, "add large");
        tr.add_and_commit("a.rs", "one\n", "add a");
        let mut app = App::new(&tr.path_str()).unwrap();
        use Message::*;
        update_all(&mut app, &[OpenGitLog, ViewCommit, SwitchPanel]);
        open_found(&mut app, OpenSearch, "needle");
        assert!(app.large_file_skipped.is_some());

        // Esc in the file list, where the notice is answered
        app.update(CloseCommit).unwrap();
        assert!(matches!(&app.overlay, Overlay::References(_)));
        assert_eq!(app.diff_state.as_ref().unwrap().file_path, "a.rs");
        assert_eq!(app.active_panel, Panel::DiffView);
        update_all(&mut app, &[CloseOverlay, Back]);
        assert!(app.commit.is_some());
        app.update(CloseCommit).unwrap();
        assert!(app.commit.is_none());
    }

    #[test]
    fn test_hover() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("a.rs", "f();\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        let hover = |app: &mut App, text: String| {
            app.lsp.run(move |_| Found::Hover(text));
            app.looking_up = Some("f".into());
            while app.looking_up.is_some() {
                app.check_lookup(Duration::from_secs(1)).unwrap();
            }
        };
        let scroll = |app: &App| match &app.overlay {
            Overlay::Hover(hover) => Some(hover.scroll),
            _ => None,
        };
        use Message::*;
        hover(&mut app, "fn f()\n".into());
        update_all(&mut app, &[MoveDown]);
        assert_eq!(scroll(&app), Some(0), "all of it is in view");
        app.update(CloseOverlay).unwrap();

        // The box takes 11 of the 24 rows, with 9 for the text
        hover(&mut app, "x\n".repeat(11));
        update_all(&mut app, &[MoveDown, MoveDown, MoveDown, MoveUp]);
        assert_eq!(scroll(&app), Some(1));
        app.update(CloseOverlay).unwrap();

        hover(&mut app, "\n".into());
        assert_eq!(scroll(&app), None);
        assert_eq!(app.status_message.unwrap(), "Nothing is known about f");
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
        update_all(&mut app, &[SwitchPanel, MoveUp, GoToDefinition]);
        assert!(app.names.is_none());
        assert!(app
            .status_message
            .as_deref()
            .unwrap()
            .contains("not in the file"));

        update_all(&mut app, &[MoveDown, GoToDefinition]);
        assert_eq!(app.names.as_ref().unwrap().1.len(), 2);
        assert!(app.is_typing());
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        app.handle_text_event(&Event::Key(esc)).unwrap();
        assert!(app.names.is_none() && app.looking_up.is_none());

        // The agent works on while a name is being chosen
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        for change in ["changed(x);\n", ""] {
            tr.write_file("a.rs", "new(x);\n");
            app.update(GoToDefinition).unwrap();
            assert!(app.names.is_some());
            match change {
                "" => std::fs::remove_file(tr.workdir().join("a.rs")).unwrap(),
                text => tr.write_file("a.rs", text),
            }
            app.handle_text_event(&Event::Key(a)).unwrap();
            assert!(app.looking_up.is_none());
            assert_eq!(app.status_message.as_deref(), Some(LINE_IS_GONE));
        }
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

        update_all(&mut app, &[SwitchPanel]);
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
    fn test_the_view_follows_a_file_that_is_moved() {
        let tr = TestRepo::with_initial_commit();
        let text: String = (0..20).map(|i| format!("line {i}\n")).collect();
        tr.add_and_commit("old.rs", &text, "add");
        tr.write_file("hello.txt", "before it in the list, and then after it\n");
        tr.write_file("old.rs", &text.replace("line 7", "changed"));
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "old.rs");
        app.update(Message::ToggleBlame).unwrap();

        let changed_lines = |app: &App| {
            let ds = app.diff_state.as_ref().unwrap();
            assert_eq!(ds.file_path, "a/new.rs");
            assert_eq!(ds.old_path.as_deref(), Some("old.rs"));
            let changed = ds.left_lines.iter().filter(|l| l.hunk_index.is_some());
            let changed: Vec<_> = changed.filter(|l| l.line_no.is_some()).collect();
            assert_eq!(changed.len(), 1);
            assert_eq!(changed[0].source(), "line 7");
            assert_eq!(app.blame_data.as_ref().unwrap().len(), 20);
        };
        std::fs::create_dir(tr.workdir().join("a")).unwrap();
        std::fs::rename(tr.workdir().join("old.rs"), tr.workdir().join("a/new.rs")).unwrap();
        app.update(Message::AutoRefresh).unwrap();
        changed_lines(&app);
        tr.stage_all();
        app.update(Message::AutoRefresh).unwrap();
        changed_lines(&app);

        // Changed again after it was staged: the names are the same, and blame
        // still has to look for the old one in the commit
        let edited = text.replace("line 7", "changed") + "more\n";
        tr.write_file("a/new.rs", &edited);
        app.update(Message::AutoRefresh).unwrap();
        let unstaged = app
            .file_entries
            .iter()
            .position(|e| e.path == "a/new.rs" && matches!(e.status, FileStatus::Unstaged(_)));
        app.selected_index = unstaged.unwrap();
        app.load_selected_diff().unwrap();
        let blame = app.blame_data.as_ref().unwrap();
        assert_eq!(blame.len(), 20);
        assert_eq!(blame[7].hash, "staged");
        assert_ne!(blame[8].hash, "staged");

        let head = tr.repo.head().unwrap().peel_to_commit().unwrap();
        let tree = tr.repo.index().unwrap().write_tree().unwrap();
        let tree = tr.repo.find_tree(tree).unwrap();
        let sig = tr.repo.signature().unwrap();
        tr.repo
            .commit(Some("HEAD"), &sig, &sig, "move", &tree, &[&head])
            .unwrap();
        let commit = app.repo.get_log(1).unwrap().remove(0);
        app.show_files_of(Some(commit)).unwrap();
        select_path(&mut app, "a/new.rs");
        changed_lines(&app);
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
        update_all(&mut app, &[SwitchPanel]);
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
