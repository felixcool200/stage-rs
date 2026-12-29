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
    // Overlay contexts
    GitLog,
    CommentList,
    PromptHistory,
    References,
    Hover,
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
        keys: &[KeyBind::plain(Char('n'))],
        label: "next change",
        message: NextChange,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('/'))],
        label: "find file",
        message: OpenFilePicker,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char(' '))],
        label: "commands",
        message: OpenWhichKey,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "back",
        message: CloseCommit,
        show_in_hint: false,
    },
];

// Keys act on the code at the cursor. What is about the whole review, or is
// rarely used, goes in the Space menu.
static DIFF_VIEW: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Enter)],
        label: "comment",
        message: WriteComment,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('d'))],
        label: "definition",
        message: GoToDefinition,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('r'))],
        label: "references",
        message: FindReferences,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('k'))],
        label: "hover",
        message: Hover,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('y'))],
        label: "copy",
        message: CopyLines,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char('n'))],
        label: "next change",
        message: NextChange,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::shift(Char('N'))],
        label: "previous change",
        message: PrevChange,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "back",
        message: Back,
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
        keys: &[KeyBind::plain(Char('o'))],
        label: "editor",
        message: OpenEditor,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Char(' '))],
        label: "commands",
        message: OpenWhichKey,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "move",
        message: MoveUp,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "move",
        message: MoveDown,
        show_in_hint: false,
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
    Binding {
        keys: &[KeyBind::shift(Left)],
        label: "scroll",
        message: ScrollLeft,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::shift(Right)],
        label: "scroll",
        message: ScrollRight,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Left)],
        label: "files",
        message: SwitchPanel,
        show_in_hint: false,
    },
    Binding {
        keys: &[KeyBind::plain(Char('/'))],
        label: "find file",
        message: OpenFilePicker,
        show_in_hint: false,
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
        keys: &[KeyBind::plain(Enter)],
        label: "view",
        message: ViewCommit,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static REFERENCES: &[Binding] = &[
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
        keys: &[KeyBind::plain(Enter)],
        label: "go to",
        message: GoToReference,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Esc), KeyBind::plain(Char('q'))],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
    },
];

static HOVER: &[Binding] = &[
    Binding {
        keys: &[KeyBind::plain(Up)],
        label: "scroll",
        message: MoveUp,
        show_in_hint: true,
    },
    Binding {
        keys: &[KeyBind::plain(Down)],
        label: "scroll",
        message: MoveDown,
        show_in_hint: true,
    },
    Binding {
        keys: &[
            KeyBind::plain(Esc),
            KeyBind::plain(Char('q')),
            KeyBind::plain(Char('k')),
        ],
        label: "close",
        message: CloseOverlay,
        show_in_hint: true,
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
        keys: &[KeyBind::plain(Char('s'))],
        label: "send review",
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
        message: CopySavedPrompt,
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
        InputContext::GitLog => GIT_LOG,
        InputContext::CommentList => COMMENT_LIST,
        InputContext::PromptHistory => PROMPT_HISTORY,
        InputContext::References => REFERENCES,
        InputContext::Hover => HOVER,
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
        InputContext::GitLog,
        InputContext::CommentList,
        InputContext::PromptHistory,
        InputContext::References,
        InputContext::Hover,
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
    fn test_q_and_esc_only_go_back() {
        for code in [KeyCode::Char('q'), KeyCode::Esc] {
            assert!(matches!(
                resolve(InputContext::FileList, key(code)),
                Some(Message::CloseCommit)
            ));
            assert!(matches!(
                resolve(InputContext::DiffView, key(code)),
                Some(Message::Back)
            ));
        }
    }

    #[test]
    fn test_tab_is_not_bound() {
        assert!(resolve(InputContext::FileList, key(KeyCode::Tab)).is_none());
        assert!(resolve(InputContext::DiffView, key(KeyCode::Tab)).is_none());
    }

    #[test]
    fn test_space_opens_which_key() {
        for ctx in [InputContext::FileList, InputContext::DiffView] {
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
        ];
        for (ctx, c) in cases {
            assert!(
                resolve(ctx, key(KeyCode::Char(c))).is_none(),
                "'{c}' should be unbound in {ctx:?}"
            );
        }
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
    fn test_slash_finds_a_file() {
        for ctx in [InputContext::FileList, InputContext::DiffView] {
            assert!(matches!(
                resolve(ctx, key(KeyCode::Char('/'))),
                Some(Message::OpenFilePicker)
            ));
        }
    }

    #[test]
    fn test_filelist_unknown_key_returns_none() {
        assert!(resolve(InputContext::FileList, key(KeyCode::Char('z'))).is_none());
    }

    // ── DiffView context ──

    #[test]
    fn test_diff_keys_do_one_thing_each() {
        let plain = KeyModifiers::NONE;
        let shift = KeyModifiers::SHIFT;
        let cases = [
            (KeyCode::Down, plain, "MoveDown"),
            (KeyCode::Up, plain, "MoveUp"),
            (KeyCode::Down, shift, "ExtendDown"),
            (KeyCode::Up, shift, "ExtendUp"),
            (KeyCode::Left, shift, "ScrollLeft"),
            (KeyCode::Right, shift, "ScrollRight"),
            (KeyCode::Char('n'), plain, "NextChange"),
            // Terminals report a capital letter with Shift
            (KeyCode::Char('N'), shift, "PrevChange"),
            (KeyCode::Char('d'), plain, "GoToDefinition"),
            (KeyCode::Char('r'), plain, "FindReferences"),
            (KeyCode::Char('k'), plain, "Hover"),
            (KeyCode::Char('y'), plain, "CopyLines"),
            (KeyCode::Enter, plain, "WriteComment"),
        ];
        for (code, modifiers, expected) in cases {
            let msg = resolve(InputContext::DiffView, key_mod(code, modifiers));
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
    fn test_diff_right_is_unbound() {
        assert!(resolve(InputContext::DiffView, key(KeyCode::Right)).is_none());
    }

    // ── Overlay contexts ──

    #[test]
    fn test_git_log_bindings() {
        assert!(matches!(
            resolve(InputContext::GitLog, key(KeyCode::Enter)),
            Some(Message::ViewCommit)
        ));
    }

    #[test]
    fn test_browsers_close_on_esc_and_q() {
        for ctx in [
            InputContext::GitLog,
            InputContext::CommentList,
            InputContext::PromptHistory,
            InputContext::References,
            InputContext::Hover,
        ] {
            for code in [KeyCode::Esc, KeyCode::Char('q')] {
                assert!(
                    matches!(resolve(ctx, key(code)), Some(Message::CloseOverlay)),
                    "{code:?} should close {ctx:?}"
                );
            }
        }
    }
}
