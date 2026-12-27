use crate::clipboard::copy_to_clipboard;
use crate::conflict::parse_conflicts;
use crate::git::{
    self, BlameLine, BranchEntry, DiffLine, FileEntry, FileStatus, GitRepo, Hunk, LogEntry,
};
use crate::overlays::stash_list::StashListState;
use crate::overlays::worktree_list::WorktreeListState;
use crate::syntax::Highlighter;
use crate::theme::Theme;
use color_eyre::Result;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::Instant;

/// Files larger than this (1 MB) require explicit confirmation to diff.
const LARGE_FILE_THRESHOLD: u64 = 1_048_576;

// Re-export for other modules that import from crate::app
pub use crate::conflict::ConflictState;

pub struct App {
    pub repo: GitRepo,
    pub file_entries: Vec<FileEntry>,
    pub selected_index: usize,
    /// Whether the "Repository" header is selected (above all files)
    pub header_selected: bool,
    pub active_panel: Panel,
    pub diff_state: Option<DiffState>,
    pub branch_name: String,
    pub ahead_behind: (usize, usize),
    pub should_quit: bool,
    pub status_message: Option<String>,
    /// The last refresh failed, so `status_message` holds its error
    pub refresh_failed: bool,
    pub last_refresh: Instant,
    pub overlay: Overlay,
    /// File list filter (None = not filtering)
    pub file_filter: Option<String>,
    /// Blame annotations for the current file (None = blame not loaded)
    pub blame_data: Option<Vec<BlameLine>>,
    /// File and HEAD commit that `blame_data` was loaded for
    pub blame_source: Option<(String, Option<git2::Oid>)>,
    pub show_blame: bool,
    /// Which-key popup entries (None = popup closed)
    pub which_key: Option<Vec<WhichKeyEntry>>,
    /// Conflict view state
    pub conflict_state: Option<ConflictState>,
    /// Syntax highlighter
    pub highlighter: Highlighter,
    /// UI color theme
    pub theme: Theme,
    /// Terminal height in rows (updated each frame by main loop)
    pub term_height: usize,
    /// Large file that was skipped during auto-load (path, size_bytes, is_staged)
    pub large_file_skipped: Option<(String, u64, bool)>,
    /// Large file the user chose to load anyway (path, is_staged)
    pub large_file_approved: Option<(String, bool)>,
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
    /// Whether this diff is for a staged file (HEAD vs index)
    pub is_staged: bool,
    /// Horizontal scroll offset (columns)
    pub h_scroll: usize,
    /// Hash of the old and new content, to skip diffing unchanged files
    pub content_hash: u64,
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
        scroll: usize,
    },
    StashList(StashListState),
    WorktreeList(WorktreeListState),
    BranchList {
        entries: Vec<BranchEntry>,
        selected: usize,
    },
    CommitDetail {
        hash: String,
        message: String,
        left_lines: Vec<crate::git::DiffLine>,
        right_lines: Vec<crate::git::DiffLine>,
        hunks: Vec<crate::git::Hunk>,
        current_hunk: usize,
        file_extensions: Vec<Option<String>>,
        scroll: usize,
        viewport_height: usize,
        log_entries: Vec<LogEntry>,
        log_selected: usize,
    },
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
    ScrollLeft,
    ScrollRight,
    PrevHunk,
    NextHunk,
    SwitchPanel,
    Refresh,
    AutoRefresh,
    ToggleBlame,
    YankToClipboard,
    // Filter
    StartFilter,
    ClearFilter,
    // Read-only browsers
    OpenStashList,
    OpenBranchList,
    OpenWorktreeList,
    SwitchWorktree,
    OpenGitLog,
    ViewCommitDetail,
    PrevCommitDetail,
    NextCommitDetail,
    PrevHunkCommitDetail,
    NextHunkCommitDetail,
    // Which-key
    OpenWhichKey,
    // Theme
    CycleTheme,
    // Conflict view
    CloseConflict,
    // Overlay actions
    CloseOverlay,
    Quit,
}

// ── App ──────────────────────────────────────────────────────────────────────

impl App {
    pub fn new(path: &str) -> Result<Self> {
        let repo = GitRepo::open(path)?;
        let branch_name = repo.branch_name();
        let ahead_behind = repo.ahead_behind();
        let file_entries = repo.get_file_statuses()?;
        let theme = Theme::from_env();
        let highlighter = Highlighter::new(&theme.syntax_theme);

        let no_files = file_entries.is_empty();
        let mut app = Self {
            repo,
            file_entries,
            selected_index: 0,
            header_selected: no_files,
            active_panel: Panel::FileList,
            diff_state: None,
            branch_name,
            ahead_behind,
            should_quit: false,
            status_message: None,
            refresh_failed: false,
            last_refresh: Instant::now(),
            overlay: Overlay::None,
            file_filter: None,
            blame_data: None,
            blame_source: None,
            show_blame: false,
            which_key: None,
            conflict_state: None,
            highlighter,
            theme,
            term_height: 24,
            large_file_skipped: None,
            large_file_approved: None,
        };
        // Load diff for the initially selected file
        if !app.file_entries.is_empty() {
            let _ = app.load_selected_diff();
        }
        Ok(app)
    }

    /// Returns the currently selected file entry, or None if the header is selected.
    pub fn selected_file_entry(&self) -> Option<&FileEntry> {
        if self.header_selected {
            None
        } else {
            self.file_entries.get(self.selected_index)
        }
    }

    pub fn build_which_key_entries(&self) -> Vec<WhichKeyEntry> {
        use Message::*;
        let mut entries = Vec::new();

        match self.active_panel {
            Panel::FileList if self.header_selected => {
                // Repository-level views
                entries.push(WhichKeyEntry {
                    key: 'w',
                    label: "worktrees",
                    message: OpenWorktreeList,
                });
                entries.push(WhichKeyEntry {
                    key: 'l',
                    label: "log",
                    message: OpenGitLog,
                });
                entries.push(WhichKeyEntry {
                    key: 'b',
                    label: "branches",
                    message: OpenBranchList,
                });
                entries.push(WhichKeyEntry {
                    key: 's',
                    label: "stash list",
                    message: OpenStashList,
                });
                entries.push(WhichKeyEntry {
                    key: 'r',
                    label: "refresh",
                    message: Refresh,
                });
            }
            Panel::FileList => {
                if self.selected_file_entry().is_some() {
                    entries.push(WhichKeyEntry {
                        key: 'y',
                        label: "yank name",
                        message: YankToClipboard,
                    });
                }
            }
            Panel::DiffView if self.conflict_state.is_some() => {
                entries.push(WhichKeyEntry {
                    key: 'r',
                    label: "refresh",
                    message: Refresh,
                });
            }
            Panel::DiffView => {
                entries.push(WhichKeyEntry {
                    key: 'B',
                    label: "blame",
                    message: ToggleBlame,
                });
                entries.push(WhichKeyEntry {
                    key: 'y',
                    label: "yank hunk",
                    message: YankToClipboard,
                });
                entries.push(WhichKeyEntry {
                    key: 'r',
                    label: "refresh",
                    message: Refresh,
                });
            }
        }
        entries.push(WhichKeyEntry {
            key: 'T',
            label: "next theme",
            message: CycleTheme,
        });
        entries
    }

    pub fn update(&mut self, msg: Message) -> Result<()> {
        match msg {
            // ── General ──────────────────────────────────────────────────
            Message::OpenWhichKey => self.which_key = Some(self.build_which_key_entries()),
            Message::CycleTheme => self.handle_cycle_theme(),
            Message::Quit => self.handle_quit(),
            Message::CloseOverlay => self.handle_close_overlay(),
            Message::Refresh => self.handle_refresh()?,
            Message::AutoRefresh => {
                self.handle_refresh()?;
                self.last_refresh = Instant::now();
            }

            // ── Navigation ───────────────────────────────────────────────
            Message::MoveUp => self.handle_move_up()?,
            Message::MoveDown => self.handle_move_down()?,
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

            // ── Blame / yank ─────────────────────────────────────────────
            Message::ToggleBlame => self.handle_toggle_blame(),
            Message::YankToClipboard => self.handle_yank(),

            // ── Conflict view ────────────────────────────────────────────
            Message::CloseConflict => self.active_panel = Panel::FileList,

            // ── Filter ───────────────────────────────────────────────────
            Message::StartFilter => self.file_filter = Some(String::new()),
            Message::ClearFilter => self.file_filter = None,

            // ── Read-only browsers ───────────────────────────────────────
            Message::OpenBranchList => self.handle_open_branch_list(),
            Message::OpenStashList => self.handle_open_stash_list(),
            Message::OpenWorktreeList => self.handle_open_worktree_list(),
            Message::SwitchWorktree => self.handle_switch_worktree()?,
            Message::OpenGitLog => self.handle_open_git_log(),

            // ── Commit detail ────────────────────────────────────────────
            Message::ViewCommitDetail => self.handle_view_commit_detail(),
            Message::PrevCommitDetail | Message::NextCommitDetail => {
                self.handle_navigate_commit_detail(matches!(msg, Message::NextCommitDetail))?;
            }
            Message::PrevHunkCommitDetail => self.handle_prev_hunk_commit_detail(),
            Message::NextHunkCommitDetail => self.handle_next_hunk_commit_detail(),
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

    fn handle_close_overlay(&mut self) {
        if let Overlay::CommitDetail {
            log_entries,
            log_selected,
            ..
        } = std::mem::replace(&mut self.overlay, Overlay::None)
        {
            self.overlay = Overlay::GitLog {
                entries: log_entries,
                selected: log_selected,
                scroll: 0,
            };
        }
    }

    /// The repository can change or vanish under the viewer at any time, so a
    /// failed refresh is shown in the status bar. Returning it would exit the app.
    fn handle_refresh(&mut self) -> Result<()> {
        if let Err(e) = self.refresh() {
            self.refresh_failed = true;
            if self.repo.workdir().exists() {
                // Possibly transient: keep the last good view
                self.status_message = Some(format!("Refresh failed: {e}"));
                return Ok(());
            }
            self.status_message =
                Some("Worktree no longer exists (Space, w to view another)".into());
            self.file_entries.clear();
            self.selected_index = 0;
            self.header_selected = true;
            self.active_panel = Panel::FileList;
            return self.load_selected_diff();
        }
        self.load_selected_diff()
    }

    // ── Navigation handlers ──────────────────────────────────────────────────

    fn handle_prev_hunk(&mut self) {
        if let Some(ds) = &mut self.diff_state {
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
        // Don't switch to diff view when header is selected (no diff loaded)
        if self.header_selected && self.active_panel == Panel::FileList {
            return;
        }
        self.active_panel = match self.active_panel {
            Panel::FileList => Panel::DiffView,
            Panel::DiffView => Panel::FileList,
        };
    }

    fn handle_load_large_file(&mut self) -> Result<()> {
        if let Some((path, _, staged)) = self.large_file_skipped.take() {
            self.large_file_approved = Some((path, staged));
            self.load_selected_diff()?;
        }
        Ok(())
    }

    // ── Blame / yank handlers ────────────────────────────────────────────────

    fn handle_toggle_blame(&mut self) {
        if self.show_blame {
            self.show_blame = false;
            self.blame_data = None;
            self.blame_source = None;
            self.status_message = Some("Blame off".into());
        } else if let Some(ds) = &self.diff_state {
            let path = ds.file_path.clone();
            self.blame_source = None;
            self.load_blame(&path);
            if self.blame_data.is_some() {
                self.show_blame = true;
                self.status_message = Some("Blame on".into());
            }
        } else {
            self.status_message = Some("No file selected for blame".into());
        }
    }

    /// Load blame for `path`, unless it is loaded and HEAD hasn't moved since.
    fn load_blame(&mut self, path: &str) {
        let source = Some((path.to_string(), self.repo.head_oid()));
        if self.blame_source == source {
            return;
        }
        self.blame_source = source;
        self.blame_data = match self.repo.get_blame(path) {
            Ok(data) => Some(data),
            Err(e) => {
                self.status_message = Some(format!("Blame failed: {e}"));
                None
            }
        };
    }

    fn handle_yank(&mut self) {
        if let Some(text) = self.get_yank_text() {
            match copy_to_clipboard(&text) {
                Ok(()) => {
                    let preview: String = text.chars().take(40).collect();
                    self.status_message = Some(format!("Yanked: {preview}"));
                }
                Err(e) => {
                    self.status_message = Some(format!("Clipboard error: {e}"));
                }
            }
        }
    }

    // ── Browser handlers ─────────────────────────────────────────────────────

    fn handle_open_branch_list(&mut self) {
        match self.repo.list_branches() {
            Ok(entries) => {
                let sel = entries.iter().position(|b| b.is_current).unwrap_or(0);
                self.overlay = Overlay::BranchList {
                    entries,
                    selected: sel,
                };
            }
            Err(e) => {
                self.status_message = Some(format!("Branch list failed: {e}"));
            }
        }
    }

    fn handle_open_stash_list(&mut self) {
        match StashListState::open(&mut self.repo) {
            Ok(Some(state)) => self.overlay = Overlay::StashList(state),
            Ok(None) => self.status_message = Some("No stashes".into()),
            Err(e) => self.status_message = Some(format!("Stash list failed: {e}")),
        }
    }

    fn handle_open_worktree_list(&mut self) {
        match WorktreeListState::open(&self.repo) {
            Ok(state) => self.overlay = Overlay::WorktreeList(state),
            Err(e) => self.status_message = Some(format!("Worktree list failed: {e}")),
        }
    }

    /// Point the viewer at the worktree selected in the worktree list.
    fn handle_switch_worktree(&mut self) -> Result<()> {
        let Overlay::WorktreeList(state) = &self.overlay else {
            return Ok(());
        };
        let Some(entry) = state.selected_entry().cloned() else {
            return Ok(());
        };
        self.overlay = Overlay::None;
        if entry.is_current {
            return Ok(());
        }
        let switched = GitRepo::open(&entry.path.to_string_lossy()).and_then(|repo| {
            let previous = std::mem::replace(&mut self.repo, repo);
            self.refresh().inspect_err(|_| self.repo = previous)
        });
        match switched {
            Ok(()) => {
                self.diff_state = None;
                self.conflict_state = None;
                self.blame_data = None;
                self.blame_source = None;
                self.large_file_skipped = None;
                self.file_filter = None;
                self.selected_index = 0;
                self.header_selected = self.file_entries.is_empty();
                self.active_panel = Panel::FileList;
                self.load_selected_diff()?;
                self.last_refresh = Instant::now();
                self.status_message = Some(format!(
                    "Viewing worktree {} ({})",
                    entry.name, entry.branch
                ));
            }
            Err(e) => {
                self.status_message = Some(format!(
                    "Cannot open worktree {}: {e}",
                    entry.path.display()
                ));
            }
        }
        Ok(())
    }

    fn handle_open_git_log(&mut self) {
        match self.repo.get_log(100) {
            Ok(entries) => {
                self.overlay = Overlay::GitLog {
                    entries,
                    selected: 0,
                    scroll: 0,
                };
            }
            Err(e) => {
                self.status_message = Some(format!("Log failed: {e}"));
            }
        }
    }

    // ── Commit detail handlers ───────────────────────────────────────────────

    fn handle_view_commit_detail(&mut self) {
        if let Overlay::GitLog {
            entries, selected, ..
        } = &self.overlay
        {
            let selected = *selected;
            if let Some(entry) = entries.get(selected) {
                let hash = entry.hash.clone();
                let message = entry.message.clone();
                match self.repo.get_commit_diff_sides(&hash) {
                    Ok(result) => {
                        let log_entries = if let Overlay::GitLog { entries, .. } =
                            std::mem::replace(&mut self.overlay, Overlay::None)
                        {
                            entries
                        } else {
                            unreachable!()
                        };
                        let viewport = (self.term_height * 80 / 100).saturating_sub(2);
                        let offset = viewport / 3;
                        let initial_scroll = result
                            .hunks
                            .first()
                            .map(|h| h.display_start.saturating_sub(offset))
                            .unwrap_or(0);
                        self.overlay = Overlay::CommitDetail {
                            hash,
                            message,
                            left_lines: result.left_lines,
                            right_lines: result.right_lines,
                            hunks: result.hunks,
                            current_hunk: 0,
                            file_extensions: result.file_extensions,
                            scroll: initial_scroll,
                            viewport_height: viewport,
                            log_entries,
                            log_selected: selected,
                        };
                    }
                    Err(e) => {
                        self.status_message = Some(format!("Diff failed: {e}"));
                    }
                }
            }
        }
    }

    fn handle_navigate_commit_detail(&mut self, forward: bool) -> Result<()> {
        if let Overlay::CommitDetail {
            ref log_entries,
            log_selected,
            ..
        } = self.overlay
        {
            let new_idx = if forward {
                if log_selected + 1 >= log_entries.len() {
                    return Ok(());
                }
                log_selected + 1
            } else {
                if log_selected == 0 {
                    return Ok(());
                }
                log_selected - 1
            };
            let hash = log_entries[new_idx].hash.clone();
            let message = log_entries[new_idx].message.clone();
            match self.repo.get_commit_diff_sides(&hash) {
                Ok(result) => {
                    let log_entries = if let Overlay::CommitDetail { log_entries, .. } =
                        std::mem::replace(&mut self.overlay, Overlay::None)
                    {
                        log_entries
                    } else {
                        unreachable!()
                    };
                    let viewport = (self.term_height * 80 / 100).saturating_sub(2);
                    let offset = viewport / 3;
                    let initial_scroll = result
                        .hunks
                        .first()
                        .map(|h| h.display_start.saturating_sub(offset))
                        .unwrap_or(0);
                    self.overlay = Overlay::CommitDetail {
                        hash,
                        message,
                        left_lines: result.left_lines,
                        right_lines: result.right_lines,
                        hunks: result.hunks,
                        current_hunk: 0,
                        file_extensions: result.file_extensions,
                        scroll: initial_scroll,
                        viewport_height: viewport,
                        log_entries,
                        log_selected: new_idx,
                    };
                }
                Err(e) => {
                    self.status_message = Some(format!("Diff failed: {e}"));
                }
            }
        }
        Ok(())
    }

    fn handle_prev_hunk_commit_detail(&mut self) {
        if let Overlay::CommitDetail {
            ref hunks,
            ref mut current_hunk,
            ref mut scroll,
            viewport_height,
            ..
        } = self.overlay
        {
            if !hunks.is_empty() && *current_hunk > 0 {
                *current_hunk -= 1;
                let offset = viewport_height / 3;
                *scroll = hunks[*current_hunk].display_start.saturating_sub(offset);
            }
        }
    }

    fn handle_next_hunk_commit_detail(&mut self) {
        if let Overlay::CommitDetail {
            ref hunks,
            ref mut current_hunk,
            ref mut scroll,
            viewport_height,
            ..
        } = self.overlay
        {
            if !hunks.is_empty() && *current_hunk + 1 < hunks.len() {
                *current_hunk += 1;
                let offset = viewport_height / 3;
                *scroll = hunks[*current_hunk].display_start.saturating_sub(offset);
            }
        }
    }

    fn handle_move_up(&mut self) -> Result<()> {
        match &mut self.overlay {
            Overlay::GitLog {
                selected, scroll, ..
            } => {
                if *selected > 0 {
                    *selected -= 1;
                    if *selected < *scroll {
                        *scroll = *selected;
                    }
                }
                return Ok(());
            }
            Overlay::StashList(state) => {
                state.move_up();
                return Ok(());
            }
            Overlay::WorktreeList(state) => {
                state.move_up();
                return Ok(());
            }
            Overlay::BranchList { selected, .. } => {
                if *selected > 0 {
                    *selected -= 1;
                }
                return Ok(());
            }
            Overlay::CommitDetail { scroll, .. } => {
                *scroll = scroll.saturating_sub(1);
                return Ok(());
            }
            Overlay::None => {}
        }

        if self.active_panel == Panel::FileList {
            if self.header_selected {
                // Wrap to bottom
                if !self.file_entries.is_empty() {
                    self.header_selected = false;
                    self.selected_index = self.file_entries.len() - 1;
                    self.load_selected_diff()?;
                }
            } else if self.selected_index > 0 {
                self.selected_index -= 1;
                self.load_selected_diff()?;
            } else {
                // At index 0, move to header
                self.header_selected = true;
                self.load_selected_diff()?;
            }
            return Ok(());
        }
        if let Some(cs) = &mut self.conflict_state {
            if cs.current_section > 0 {
                cs.current_section -= 1;
            }
            return Ok(());
        }
        if let Some(ds) = &mut self.diff_state {
            ds.scroll = ds.scroll.saturating_sub(1);
            Self::update_current_hunk_from_scroll(ds);
        }
        Ok(())
    }

    fn handle_move_down(&mut self) -> Result<()> {
        match &mut self.overlay {
            Overlay::GitLog {
                entries,
                selected,
                scroll,
            } => {
                if *selected < entries.len().saturating_sub(1) {
                    *selected += 1;
                    if *selected >= *scroll + 20 {
                        *scroll = selected.saturating_sub(19);
                    }
                }
                return Ok(());
            }
            Overlay::StashList(state) => {
                state.move_down();
                return Ok(());
            }
            Overlay::WorktreeList(state) => {
                state.move_down();
                return Ok(());
            }
            Overlay::BranchList { entries, selected } => {
                if *selected < entries.len().saturating_sub(1) {
                    *selected += 1;
                }
                return Ok(());
            }
            Overlay::CommitDetail {
                left_lines, scroll, ..
            } => {
                if *scroll < left_lines.len().saturating_sub(1) {
                    *scroll += 1;
                }
                return Ok(());
            }
            Overlay::None => {}
        }

        if self.active_panel == Panel::FileList {
            if self.header_selected {
                if !self.file_entries.is_empty() {
                    self.header_selected = false;
                    self.selected_index = 0;
                    self.load_selected_diff()?;
                }
            } else if !self.file_entries.is_empty()
                && self.selected_index < self.file_entries.len() - 1
            {
                self.selected_index += 1;
                self.load_selected_diff()?;
            } else if !self.file_entries.is_empty() {
                // Wrap to top (header)
                self.header_selected = true;
                self.selected_index = 0;
                self.load_selected_diff()?;
            }
            return Ok(());
        }
        if let Some(cs) = &mut self.conflict_state {
            if cs.current_section < cs.sections.len().saturating_sub(1) {
                cs.current_section += 1;
            }
            return Ok(());
        }
        if let Some(ds) = &mut self.diff_state {
            if ds.scroll < ds.max_scroll {
                ds.scroll += 1;
            }
            Self::update_current_hunk_from_scroll(ds);
        }
        Ok(())
    }

    fn refresh(&mut self) -> Result<()> {
        // Track the selection by file rather than position: staging or
        // committing reorders the list, and the viewer should stay put.
        let prev = self
            .selected_file_entry()
            .map(|e| (e.path.clone(), e.status.clone()));
        self.file_entries = self.repo.get_file_statuses()?;
        if std::mem::take(&mut self.refresh_failed) {
            self.status_message = None;
        }
        self.branch_name = self.repo.branch_name();
        self.ahead_behind = self.repo.ahead_behind();
        if let Some((path, status)) = prev {
            let same_entry = self
                .file_entries
                .iter()
                .position(|e| e.path == path && e.status == status);
            // A file that moved sections (e.g. unstaged → staged) is still the same file
            let same_file = || self.file_entries.iter().position(|e| e.path == path);
            if let Some(idx) = same_entry.or_else(same_file) {
                self.selected_index = idx;
                return Ok(());
            }
        }
        if !self.header_selected && self.file_entries.is_empty() {
            self.header_selected = true;
        } else if !self.header_selected && self.selected_index >= self.file_entries.len() {
            self.selected_index = self.file_entries.len() - 1;
        }
        Ok(())
    }

    pub fn filtered_entries(&self) -> Vec<(usize, &FileEntry)> {
        self.file_entries
            .iter()
            .enumerate()
            .filter(|(_, e)| match &self.file_filter {
                None => true,
                Some(f) if f.is_empty() => true,
                Some(f) => {
                    let lower = e.path.to_lowercase();
                    f.to_lowercase()
                        .split_whitespace()
                        .all(|w| lower.contains(w))
                }
            })
            .collect()
    }

    /// Select the first file matching the filter and show its diff.
    pub fn select_first_match(&mut self) -> Result<()> {
        if let Some((idx, _)) = self.filtered_entries().first() {
            self.selected_index = *idx;
            self.header_selected = false;
            self.load_selected_diff()?;
        }
        Ok(())
    }

    fn get_yank_text(&self) -> Option<String> {
        // In git log overlay, yank the selected commit hash
        if let Overlay::GitLog {
            entries, selected, ..
        } = &self.overlay
        {
            return entries.get(*selected).map(|e| e.hash.clone());
        }
        // In the diff view, yank the new side of the current hunk
        if self.active_panel == Panel::DiffView {
            if let Some(ds) = &self.diff_state {
                if let Some(hunk) = ds.hunks.get(ds.current_hunk) {
                    let lines: Vec<String> = ds.right_lines[hunk.display_start..hunk.display_end]
                        .iter()
                        .filter(|l| {
                            l.kind == git::DiffLineKind::Added || l.kind == git::DiffLineKind::Equal
                        })
                        .map(|l| l.source().to_string())
                        .collect();
                    if !lines.is_empty() {
                        return Some(lines.join("\n"));
                    }
                }
            }
        }
        // In file list, yank the file path
        if let Some(entry) = self.selected_file_entry() {
            return Some(entry.path.clone());
        }
        None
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
    /// Uses the working-tree file size for unstaged files, or the index blob size for staged files.
    fn estimate_file_size(&self, path: &str, staged: bool) -> u64 {
        if staged {
            // Check index blob size
            if let Ok(index) = self.repo.repo.index() {
                if let Some(entry) = index.get_path(Path::new(path), 0) {
                    return entry.file_size as u64;
                }
            }
            0
        } else {
            let full_path = self.repo.workdir().join(path);
            std::fs::symlink_metadata(&full_path)
                .map(|m| m.len())
                .unwrap_or(0)
        }
    }

    /// Load the conflict view for `path`. Returns false when the file can't be
    /// read or has no conflict markers left (e.g. resolved but not yet staged).
    fn load_conflict(&mut self, path: &str) -> bool {
        let full_path = self.repo.workdir().join(path);
        let Some(parsed) = std::fs::read_to_string(&full_path)
            .ok()
            .and_then(|content| parse_conflicts(&content))
        else {
            return false;
        };
        // Keep the section position when the file changes under us
        let current_section = self
            .conflict_state
            .as_ref()
            .filter(|cs| cs.file_path == path)
            .map(|cs| cs.current_section.min(parsed.sections.len() - 1))
            .unwrap_or(0);
        self.conflict_state = Some(ConflictState {
            file_path: path.to_string(),
            sections: parsed.sections,
            current_section,
            prefix: parsed.prefix,
            left_name: parsed.left_name,
            right_name: parsed.right_name,
        });
        true
    }

    fn load_selected_diff(&mut self) -> Result<()> {
        self.large_file_skipped = None;
        let Some(entry) = self.selected_file_entry() else {
            // Nothing selected (e.g. every change was committed) — drop stale views
            self.diff_state = None;
            self.conflict_state = None;
            return Ok(());
        };
        let path = entry.path.clone();
        let status = entry.status.clone();

        // Conflict files open in the conflict view while markers remain
        if status == FileStatus::Conflict && self.load_conflict(&path) {
            self.diff_state = None;
            return Ok(());
        }
        self.conflict_state = None;

        if self.show_blame {
            self.load_blame(&path);
        }

        let staged = matches!(status, FileStatus::Staged(_));

        // Check file size before loading to avoid freezing on huge files. The
        // approval lasts until another file is opened.
        let approved = self.large_file_approved.take() == Some((path.clone(), staged));
        let file_size = self.estimate_file_size(&path, staged);
        if approved {
            self.large_file_approved = Some((path.clone(), staged));
        } else if file_size > LARGE_FILE_THRESHOLD {
            self.diff_state = None;
            self.large_file_skipped = Some((path, file_size, staged));
            return Ok(());
        }

        match self.repo.get_diff_content(&path, staged) {
            Ok((old, new)) => {
                let mut hasher = DefaultHasher::new();
                (&old, &new).hash(&mut hasher);
                let content_hash = hasher.finish();
                // Auto-refresh gets here every 2s; diffing is the slow part
                if self.diff_state.as_ref().is_some_and(|ds| {
                    ds.content_hash == content_hash
                        && ds.file_path == path
                        && ds.is_staged == staged
                }) {
                    return Ok(());
                }
                let (left_lines, right_lines, hunks) = git::compute_diff(&old, &new);
                let max_scroll = left_lines.len().max(right_lines.len());
                // Preserve scroll position when reloading the same file
                let prev = self.diff_state.as_ref().filter(|ds| ds.file_path == path);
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
                    is_staged: staged,
                    h_scroll: prev_h_scroll,
                    content_hash,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    fn select_path(app: &mut App, path: &str) {
        app.header_selected = false;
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
            scroll: 0,
        }
        .is_active());
    }

    // ── filtered_entries ──

    fn make_entries(paths: &[&str]) -> Vec<FileEntry> {
        paths
            .iter()
            .map(|p| FileEntry {
                path: p.to_string(),
                status: FileStatus::Unstaged(git::ChangeKind::Modified),
                insertions: 0,
                deletions: 0,
            })
            .collect()
    }

    fn filtered_paths(app: &App) -> Vec<String> {
        app.filtered_entries()
            .iter()
            .map(|(_, e)| e.path.clone())
            .collect()
    }

    #[test]
    fn test_filtered_entries_no_filter() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.file_entries = make_entries(&["a.rs", "b.rs"]);
        app.file_filter = None;
        assert_eq!(filtered_paths(&app).len(), 2);
    }

    #[test]
    fn test_filtered_entries_single_word() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.file_entries = make_entries(&["src/main.rs", "src/lib.rs", "Cargo.toml"]);
        app.file_filter = Some("main".into());
        assert_eq!(filtered_paths(&app), vec!["src/main.rs"]);
    }

    #[test]
    fn test_filtered_entries_multi_word() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.file_entries = make_entries(&["src/main.rs", "src/lib.rs", "Cargo.toml"]);
        app.file_filter = Some("src rs".into());
        let result = filtered_paths(&app);
        assert!(result.contains(&"src/main.rs".to_string()));
        assert!(result.contains(&"src/lib.rs".to_string()));
        assert!(!result.contains(&"Cargo.toml".to_string()));
    }

    #[test]
    fn test_filtered_entries_case_insensitive() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.file_entries = make_entries(&["src/main.rs", "README.md"]);
        app.file_filter = Some("MAIN".into());
        assert_eq!(filtered_paths(&app), vec!["src/main.rs"]);
    }

    #[test]
    fn test_filtered_entries_empty_filter() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.file_entries = make_entries(&["a.rs", "b.rs"]);
        app.file_filter = Some(String::new());
        assert_eq!(filtered_paths(&app).len(), 2);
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
            is_staged: false,
            h_scroll: 0,
            content_hash: 0,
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
        app.header_selected = false;
        assert_eq!(app.active_panel, Panel::FileList);
        app.update(Message::SwitchPanel).unwrap();
        assert_eq!(app.active_panel, Panel::DiffView);
        app.update(Message::SwitchPanel).unwrap();
        assert_eq!(app.active_panel, Panel::FileList);
    }

    #[test]
    fn test_update_start_and_clear_filter() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        assert!(app.file_filter.is_none());
        app.update(Message::StartFilter).unwrap();
        assert_eq!(app.file_filter, Some(String::new()));
        app.update(Message::ClearFilter).unwrap();
        assert!(app.file_filter.is_none());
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
        assert!(ds.is_staged);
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
        assert!(app.header_selected);
        assert!(app.diff_state.is_none());
    }

    #[test]
    fn test_viewed_worktree_deleted_keeps_running() {
        // `rm -rf` leaves git's metadata behind, `git worktree remove` doesn't
        for remove_metadata in [false, true] {
            let tr = TestRepo::with_initial_commit();
            tr.write_file("main.txt", "in the main worktree\n");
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

            // The way out: Space, w, Enter
            assert!(app.build_which_key_entries().iter().any(|e| e.key == 'w'));
            app.update(Message::OpenWorktreeList).unwrap();
            app.update(Message::SwitchWorktree).unwrap();
            assert!(app.file_entries.iter().any(|e| e.path == "main.txt"));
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

        let mut app = App::new(&tr.path_str()).unwrap();
        assert!(app.large_file_skipped.is_some());
        app.update(Message::MoveUp).unwrap();
        assert!(app.header_selected);
        assert!(app.large_file_skipped.is_none(), "moved to the header");

        app.update(Message::MoveDown).unwrap();
        assert!(app.large_file_skipped.is_some());
        std::fs::remove_file(tr.workdir().join("big.txt")).unwrap();
        app.update(Message::AutoRefresh).unwrap();
        assert!(app.large_file_skipped.is_none(), "file deleted");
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
    fn test_yank_hunk_keeps_tabs() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("Makefile", "all:\n\tcargo build\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        app.update(Message::SwitchPanel).unwrap();
        assert_eq!(app.get_yank_text().unwrap(), "all:\n\tcargo build");
    }

    #[test]
    fn test_filtering_loads_the_matching_diff() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("first.txt", "first\n");
        tr.write_file("second.txt", "second\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        app.update(Message::MoveUp).unwrap();
        assert!(app.header_selected);

        app.file_filter = Some("sec".into());
        app.select_first_match().unwrap();

        assert_eq!(app.selected_file_entry().unwrap().path, "second.txt");
        assert_eq!(right_side_text(&app), ["second"]);
    }

    // ── Conflict view ──

    #[test]
    fn test_conflict_file_opens_conflict_view() {
        let tr = TestRepo::with_initial_commit();
        make_conflict(&tr);
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");

        let cs = app.conflict_state.as_ref().expect("conflict view open");
        assert_eq!(cs.sections.len(), 1);
        assert_eq!(cs.sections[0].ours, vec!["ours"]);
        assert_eq!(cs.sections[0].theirs, vec!["theirs"]);
        assert!(app.diff_state.is_none());
    }

    #[test]
    fn test_conflict_view_falls_back_to_diff_once_markers_are_gone() {
        let tr = TestRepo::with_initial_commit();
        make_conflict(&tr);
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");
        assert!(app.conflict_state.is_some());

        // Resolved on disk but not yet staged: still a conflict entry in git
        tr.write_file("hello.txt", "resolved\n");
        app.update(Message::AutoRefresh).unwrap();

        assert!(app.conflict_state.is_none());
        assert!(right_side_text(&app).contains(&"resolved".to_string()));
    }

    // ── Read-only browsers ──

    #[test]
    fn test_open_stash_list_without_stashes() {
        let tr = TestRepo::with_initial_commit();
        let mut app = App::new(&tr.path_str()).unwrap();
        app.update(Message::OpenStashList).unwrap();
        assert!(!app.overlay.is_active());
        assert_eq!(app.status_message.as_deref(), Some("No stashes"));
    }

    #[test]
    fn test_browse_stash_list() {
        let mut tr = TestRepo::with_initial_commit();
        tr.write_file("a.txt", "a\n");
        tr.stash("first");
        tr.write_file("b.txt", "b\n");
        tr.stash("second");
        let mut app = App::new(&tr.path_str()).unwrap();

        app.update(Message::OpenStashList).unwrap();
        app.update(Message::MoveDown).unwrap();
        match &app.overlay {
            Overlay::StashList(state) => assert_eq!(state.selected, 1),
            _ => panic!("expected stash list overlay"),
        }

        app.update(Message::CloseOverlay).unwrap();
        assert!(!app.overlay.is_active());
    }

    #[test]
    fn test_switch_worktree_shows_its_changes() {
        let tr = TestRepo::with_initial_commit();
        let (_dir, wt_path) = tr.add_worktree("feature-wt");
        std::fs::write(wt_path.join("agent.txt"), "from the other worktree\n").unwrap();
        let mut app = App::new(&tr.path_str()).unwrap();
        assert!(app.file_entries.is_empty());

        app.update(Message::OpenWorktreeList).unwrap();
        app.update(Message::MoveDown).unwrap();
        app.update(Message::SwitchWorktree).unwrap();

        assert!(!app.overlay.is_active());
        assert_eq!(app.branch_name, "feature-wt");
        assert_eq!(
            std::fs::canonicalize(app.repo.workdir()).unwrap(),
            std::fs::canonicalize(&wt_path).unwrap()
        );
        assert!(app.file_entries.iter().any(|e| e.path == "agent.txt"));
        assert!(right_side_text(&app).contains(&"from the other worktree".to_string()));
    }

    #[test]
    fn test_switch_to_unreadable_worktree_stays_on_current() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "changed\n");
        let (_dir, _wt_path) = tr.add_worktree("feature-wt");
        let wt_index = tr.repo.path().join("worktrees/feature-wt/index");
        std::fs::write(wt_index, "not an index").unwrap();
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");

        app.update(Message::OpenWorktreeList).unwrap();
        app.update(Message::MoveDown).unwrap();
        app.update(Message::SwitchWorktree).unwrap();

        let msg = app.status_message.as_deref().unwrap();
        assert!(msg.starts_with("Cannot open worktree"), "{msg}");
        assert_eq!(app.repo.workdir(), tr.workdir());
        assert_eq!(app.selected_file_entry().unwrap().path, "hello.txt");
        assert!(app.diff_state.is_some());
    }

    #[test]
    fn test_switch_to_current_worktree_just_closes_list() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "changed\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        select_path(&mut app, "hello.txt");

        app.update(Message::OpenWorktreeList).unwrap();
        app.update(Message::SwitchWorktree).unwrap();

        assert!(!app.overlay.is_active());
        assert!(app.diff_state.is_some(), "view state is left alone");
    }

    #[test]
    fn test_open_branch_list_selects_current_branch() {
        let tr = TestRepo::with_initial_commit();
        let head = tr.repo.head().unwrap().peel_to_commit().unwrap();
        tr.repo.branch("aaa-sorts-first", &head, false).unwrap();
        let mut app = App::new(&tr.path_str()).unwrap();

        app.update(Message::OpenBranchList).unwrap();

        match &app.overlay {
            Overlay::BranchList { entries, selected } => {
                assert!(entries[*selected].is_current);
            }
            _ => panic!("expected branch list overlay"),
        }
    }
}
