use crate::app::Message;
use crate::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

// ── Data structures ──────────────────────────────────────────────────────────

/// Context passed to the keymap resolver so it knows which mode we're in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputContext {
    FileList,
    DiffView,
    ConflictNav,
    /// Selecting diff lines for a review comment
    Select,
    // Overlay contexts
    GitLog,
    StashList,
    WorktreeList,
    BranchList,
    CommitDetail,
    CommentList,
    PromptHistory,
}

/// A key combination (code + modifiers).
pub struct KeyBind {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyBind {
    pub const fn plain(code: KeyCode) -> Self {
        Self {
            code,
            modifiers: KeyModifiers::NONE,
        }
    }
    pub const fn shift(code: KeyCode) -> Self {
        Self {
            code,
            modifiers: KeyModifiers::SHIFT,
        }
    }
    pub const fn ctrl_code(code: KeyCode) -> Self {
        Self {
            code,
            modifiers: KeyModifiers::CONTROL,
        }
    }

    fn matches(&self, key: &KeyEvent) -> bool {
        key.code == self.code && key.modifiers == self.modifiers
    }
}

/// A single keybinding: one or more key alternatives → one message.
pub struct Binding {
    pub keys: &'static [KeyBind],
    pub label: &'static str,
    pub message: Message,
    pub show_in_hint: bool,
}

impl Binding {
    fn matches(&self, key: &KeyEvent) -> bool {
        self.keys.iter().any(|kb| kb.matches(key))
    }
}

// ── Key display ──────────────────────────────────────────────────────────────

fn display_key(kb: &KeyBind) -> String {
    let key_str = match kb.code {
        KeyCode::Down => "↓".to_string(),
        KeyCode::Up => "↑".to_string(),
        KeyCode::Left => "←".to_string(),
        KeyCode::Right => "→".to_string(),
        KeyCode::Enter => "Enter".to_string(),
        KeyCode::Esc => "Esc".to_string(),
        KeyCode::Char(' ') => "Space".to_string(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Tab => "Tab".to_string(),
        _ => format!("{:?}", kb.code),
    };

    if kb.modifiers.contains(KeyModifiers::CONTROL) {
        format!("Ctrl+{}", key_str.to_uppercase())
    } else if kb.modifiers.contains(KeyModifiers::SHIFT) {
        format!("Shift+{key_str}")
    } else {
        key_str
    }
}

fn display_keys(keys: &[KeyBind]) -> String {
    keys.iter().map(display_key).collect::<Vec<_>>().join("/")
}

/// Merge key display strings that share a modifier prefix (e.g. "Shift+↑", "Shift+↓" → "Shift+↑/↓").
fn merge_key_displays(key_strs: &[String]) -> String {
    if key_strs.len() <= 1 {
        return key_strs.first().cloned().unwrap_or_default();
    }
    for prefix in &["Shift+", "Ctrl+"] {
        if key_strs.iter().all(|k| k.starts_with(prefix)) {
            let suffixes: Vec<&str> = key_strs.iter().map(|k| &k[prefix.len()..]).collect();
            return format!("{}{}", prefix, suffixes.join("/"));
        }
    }
    key_strs.join("/")
}

// ── Binding tables ───────────────────────────────────────────────────────────

use KeyCode::*;
use Message::*;

static FILE_LIST: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Enter), KeyBind::plain(Right)],
        label: "diff",
        message: SwitchPanel,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('/'))],
        label: "filter",
        message: StartFilter,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('q'))],
        label: "quit",
        message: Quit,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Char(' '))],
        label: "commands",
        message: OpenWhichKey,
        show_in_hint: true,
    },
];

static DIFF_VIEW: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Enter)],
        label: "select lines",
        message: StartSelect,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Down)],
        label: "scroll",
        message: MoveDown,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Up)],
        label: "scroll",
        message: MoveUp,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "hunks",
        message: PrevHunk,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "hunks",
        message: NextHunk,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Left)],
        label: "scroll",
        message: ScrollLeft,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Right)],
        label: "scroll",
        message: ScrollRight,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Left)],
        label: "files",
        message: SwitchPanel,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Char('q'))],
        label: "quit",
        message: Quit,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Char(' '))],
        label: "commands",
        message: OpenWhichKey,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(KeyCode::PageUp)],
        label: "page",
        message: Message::PageUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(KeyCode::PageDown)],
        label: "page",
        message: Message::PageDown,
        show_in_hint: false,
    },
];

static CONFLICT_NAV: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: true,
    },
    Binding {
        keys: &[
            KeyBind::plain(Left),
            KeyBind::plain(Esc),
            KeyBind::plain(Char('q')),
        ],
        label: "back",
        message: CloseConflict,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char(' '))],
        label: "commands",
        message: OpenWhichKey,
        show_in_hint: true,
    },
];

static GIT_LOG: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Char('y'))],
        label: "yank hash",
        message: YankToClipboard,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Enter)],
        label: "view",
        message: ViewCommitDetail,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static STASH_LIST: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static WORKTREE_LIST: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Enter)],
        label: "view",
        message: SwitchWorktree,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static BRANCH_LIST: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static COMMIT_DETAIL: &[Binding] = &[
    Binding {
        keys: &[KeyBind::ctrl_code(Down)],
        label: "commit",
        message: NextCommitDetail,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::ctrl_code(Up)],
        label: "commit",
        message: PrevCommitDetail,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Down)],
        label: "scroll",
        message: MoveDown,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Up)],
        label: "scroll",
        message: MoveUp,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "hunk",
        message: NextHunkCommitDetail,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "hunk",
        message: PrevHunkCommitDetail,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static SELECT: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Enter)],
        label: "comment",
        message: WriteComment,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "move",
        message: SelectUp,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "move",
        message: SelectDown,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Up)],
        label: "select more",
        message: ExtendUp,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Down)],
        label: "select more",
        message: ExtendDown,
        show_in_hint: true,
    },
    Binding {
        keys: &[
            KeyBind::plain(Esc),
            KeyBind::plain(Left),
            KeyBind::plain(Char('q')),
        ],
        label: "cancel",
        message: CancelSelect,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(KeyCode::PageUp)],
        label: "page",
        message: Message::PageUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(KeyCode::PageDown)],
        label: "page",
        message: Message::PageDown,
        show_in_hint: false,
    },
];

static COMMENT_LIST: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Enter)],
        label: "go to",
        message: GoToComment,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('e'))],
        label: "edit",
        message: EditComment,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('d'))],
        label: "delete",
        message: DeleteComment,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('p'))],
        label: "copy prompt",
        message: CopyReviewPrompt,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static PROMPT_HISTORY: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "navigate",
        message: MoveDown,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "navigate",
        message: MoveUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Char('y'))],
        label: "copy again",
        message: YankToClipboard,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('+'))],
        label: "worked",
        message: MarkWorked,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('-'))],
        label: "didn't work",
        message: MarkDidNotWork,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

// ── Resolve ──────────────────────────────────────────────────────────────────

fn bindings_for(ctx: InputContext) -> &'static [Binding] {
    match ctx {
        InputContext::FileList => FILE_LIST,
        InputContext::DiffView => DIFF_VIEW,
        InputContext::ConflictNav => CONFLICT_NAV,
        InputContext::GitLog => GIT_LOG,
        InputContext::StashList => STASH_LIST,
        InputContext::WorktreeList => WORKTREE_LIST,
        InputContext::BranchList => BRANCH_LIST,
        InputContext::CommitDetail => COMMIT_DETAIL,
        InputContext::Select => SELECT,
        InputContext::CommentList => COMMENT_LIST,
        InputContext::PromptHistory => PROMPT_HISTORY,
    }
}

/// Resolve a key event to a message given the current context.
pub fn resolve(ctx: InputContext, key: KeyEvent) -> Option<Message> {
    // Global Ctrl+C → Quit
    if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
        return Some(Message::Quit);
    }

    // Table lookup
    for binding in bindings_for(ctx) {
        if binding.matches(&key) {
            return Some(binding.message);
        }
    }

    None
}

// ── Hint lines ───────────────────────────────────────────────────────────────

/// Build a hint line from the binding table for a given context.
pub fn hint_line(ctx: InputContext, theme: &Theme) -> Line<'static> {
    Line::from(hint_spans(bindings_for(ctx), theme))
}

/// Build hint spans from a binding slice, merging entries with the same label.
fn hint_spans(bindings: &[Binding], theme: &Theme) -> Vec<Span<'static>> {
    // Collect (key_displays, label) merging by label
    let mut entries: Vec<(Vec<String>, &str)> = Vec::new();
    for b in bindings {
        if !b.show_in_hint {
            continue;
        }
        let keys_str = display_keys(b.keys);
        if let Some(existing) = entries.iter_mut().find(|(_, l)| *l == b.label) {
            existing.0.push(keys_str);
        } else {
            entries.push((vec![keys_str], b.label));
        }
    }

    let mut spans = Vec::new();
    for (key_strs, label) in &entries {
        if !spans.is_empty() {
            spans.push(Span::styled("  ", Style::default()));
        }
        spans.push(Span::styled(
            merge_key_displays(key_strs),
            Style::default().fg(theme.yellow),
        ));
        spans.push(Span::styled(
            format!(":{label}"),
            Style::default().fg(theme.fg_dim),
        ));
    }
    spans
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn key_mod(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    const ALL_CONTEXTS: &[InputContext] = &[
        InputContext::FileList,
        InputContext::DiffView,
        InputContext::ConflictNav,
        InputContext::GitLog,
        InputContext::StashList,
        InputContext::WorktreeList,
        InputContext::BranchList,
        InputContext::CommitDetail,
        InputContext::Select,
        InputContext::CommentList,
        InputContext::PromptHistory,
    ];

    // ── Global keys ──

    #[test]
    fn test_ctrl_c_quits_in_all_contexts() {
        let ctrl_c = key_mod(KeyCode::Char('c'), KeyModifiers::CONTROL);
        for &ctx in ALL_CONTEXTS {
            assert!(
                matches!(resolve(ctx, ctrl_c), Some(Message::Quit)),
                "Ctrl+C should quit in {ctx:?}"
            );
        }
    }

    #[test]
    fn test_q_quits_in_filelist_and_diff() {
        let q = key(KeyCode::Char('q'));
        assert!(matches!(
            resolve(InputContext::FileList, q),
            Some(Message::Quit)
        ));
        assert!(matches!(
            resolve(InputContext::DiffView, q),
            Some(Message::Quit)
        ));
    }

    #[test]
    fn test_q_closes_conflict() {
        let q = key(KeyCode::Char('q'));
        assert!(matches!(
            resolve(InputContext::ConflictNav, q),
            Some(Message::CloseConflict)
        ));
    }

    #[test]
    fn test_tab_is_not_bound() {
        assert!(resolve(InputContext::FileList, key(KeyCode::Tab)).is_none());
        assert!(resolve(InputContext::DiffView, key(KeyCode::Tab)).is_none());
    }

    #[test]
    fn test_space_opens_which_key() {
        for ctx in [
            InputContext::FileList,
            InputContext::DiffView,
            InputContext::ConflictNav,
        ] {
            assert!(
                matches!(
                    resolve(ctx, key(KeyCode::Char(' '))),
                    Some(Message::OpenWhichKey)
                ),
                "Space should open which-key in {ctx:?}"
            );
        }
    }

    #[test]
    fn test_former_write_keys_are_unbound() {
        // Keys that used to stage, discard, pop, drop, checkout, create, or
        // rebase must not resolve to anything in a read-only viewer.
        let cases = [
            (InputContext::FileList, 's'),
            (InputContext::FileList, 'd'),
            (InputContext::FileList, 'u'),
            (InputContext::DiffView, 's'),
            (InputContext::DiffView, 'i'),
            (InputContext::GitLog, 'r'),
            (InputContext::StashList, 'p'),
            (InputContext::StashList, 'a'),
            (InputContext::StashList, 'd'),
            (InputContext::BranchList, 'n'),
        ];
        for (ctx, c) in cases {
            assert!(
                resolve(ctx, key(KeyCode::Char(c))).is_none(),
                "'{c}' should be unbound in {ctx:?}"
            );
        }
        assert!(resolve(InputContext::StashList, key(KeyCode::Enter)).is_none());
        assert!(resolve(InputContext::BranchList, key(KeyCode::Enter)).is_none());
    }

    // ── FileList context ──

    #[test]
    fn test_filelist_arrows_navigate() {
        assert!(matches!(
            resolve(InputContext::FileList, key(KeyCode::Down)),
            Some(Message::MoveDown)
        ));
        assert!(matches!(
            resolve(InputContext::FileList, key(KeyCode::Up)),
            Some(Message::MoveUp)
        ));
    }

    #[test]
    fn test_filelist_enter_and_right_switch_panel() {
        assert!(matches!(
            resolve(InputContext::FileList, key(KeyCode::Enter)),
            Some(Message::SwitchPanel)
        ));
        assert!(matches!(
            resolve(InputContext::FileList, key(KeyCode::Right)),
            Some(Message::SwitchPanel)
        ));
    }

    #[test]
    fn test_filelist_slash_starts_filter() {
        assert!(matches!(
            resolve(InputContext::FileList, key(KeyCode::Char('/'))),
            Some(Message::StartFilter)
        ));
    }

    #[test]
    fn test_filelist_unknown_key_returns_none() {
        assert!(resolve(InputContext::FileList, key(KeyCode::Char('z'))).is_none());
    }

    // ── DiffView context: plain arrows = hunks, shift = scroll ──

    #[test]
    fn test_diff_arrows_jump_hunks() {
        assert!(matches!(
            resolve(InputContext::DiffView, key(KeyCode::Down)),
            Some(Message::NextHunk)
        ));
        assert!(matches!(
            resolve(InputContext::DiffView, key(KeyCode::Up)),
            Some(Message::PrevHunk)
        ));
    }

    #[test]
    fn test_diff_shift_arrows_scroll() {
        let cases = [
            (KeyCode::Down, "MoveDown"),
            (KeyCode::Up, "MoveUp"),
            (KeyCode::Left, "ScrollLeft"),
            (KeyCode::Right, "ScrollRight"),
        ];
        for (code, expected) in cases {
            let msg = resolve(InputContext::DiffView, key_mod(code, KeyModifiers::SHIFT));
            assert_eq!(format!("{msg:?}"), format!("Some({expected})"));
        }
    }

    #[test]
    fn test_diff_left_returns_to_files() {
        assert!(matches!(
            resolve(InputContext::DiffView, key(KeyCode::Left)),
            Some(Message::SwitchPanel)
        ));
    }

    #[test]
    fn test_enter_selects_then_writes_a_comment() {
        assert!(matches!(
            resolve(InputContext::DiffView, key(KeyCode::Enter)),
            Some(Message::StartSelect)
        ));
        assert!(matches!(
            resolve(InputContext::Select, key(KeyCode::Enter)),
            Some(Message::WriteComment)
        ));
    }

    #[test]
    fn test_diff_right_is_unbound() {
        assert!(resolve(InputContext::DiffView, key(KeyCode::Right)).is_none());
    }

    // ── ConflictNav context ──

    #[test]
    fn test_conflictnav_left_and_esc_close() {
        assert!(matches!(
            resolve(InputContext::ConflictNav, key(KeyCode::Left)),
            Some(Message::CloseConflict)
        ));
        assert!(matches!(
            resolve(InputContext::ConflictNav, key(KeyCode::Esc)),
            Some(Message::CloseConflict)
        ));
    }

    // ── Overlay contexts ──

    #[test]
    fn test_git_log_bindings() {
        assert!(matches!(
            resolve(InputContext::GitLog, key(KeyCode::Char('y'))),
            Some(Message::YankToClipboard)
        ));
        assert!(matches!(
            resolve(InputContext::GitLog, key(KeyCode::Enter)),
            Some(Message::ViewCommitDetail)
        ));
    }

    #[test]
    fn test_browsers_close_on_esc_and_q() {
        for ctx in [
            InputContext::GitLog,
            InputContext::StashList,
            InputContext::WorktreeList,
            InputContext::BranchList,
            InputContext::CommitDetail,
            InputContext::CommentList,
            InputContext::PromptHistory,
        ] {
            for code in [KeyCode::Esc, KeyCode::Char('q')] {
                assert!(
                    matches!(resolve(ctx, key(code)), Some(Message::CloseOverlay)),
                    "{code:?} should close {ctx:?}"
                );
            }
        }
    }

    #[test]
    fn test_worktree_list_enter_switches() {
        assert!(matches!(
            resolve(InputContext::WorktreeList, key(KeyCode::Enter)),
            Some(Message::SwitchWorktree)
        ));
    }

    #[test]
    fn test_commit_detail_bindings() {
        let ctrl_down = key_mod(KeyCode::Down, KeyModifiers::CONTROL);
        assert!(matches!(
            resolve(InputContext::CommitDetail, ctrl_down),
            Some(Message::NextCommitDetail)
        ));
        assert!(matches!(
            resolve(InputContext::CommitDetail, key(KeyCode::Down)),
            Some(Message::NextHunkCommitDetail)
        ));
    }
}
