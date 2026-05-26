use crate::git::{GitRepo, StashEntry};
use crate::keymap::{self, InputContext};
use crate::theme::Theme;
use crate::ui::centered_rect;
use color_eyre::Result;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState};
use ratatui::Frame;

pub struct StashListState {
    pub entries: Vec<StashEntry>,
    pub selected: usize,
}

pub enum StashListOutcome {
    /// Overlay stays open. `refresh = true` when the workdir changed
    /// (e.g. `apply` succeeded) so App should rebuild file list + diff;
    /// `false` when nothing changed (move, or a failed op).
    Stay {
        status: Option<String>,
        refresh: bool,
    },
    /// Close the overlay. `refresh = true` when the workdir changed
    /// (`pop` success); `false` when it didn't (`pop`/`drop` error,
    /// `drop` of last entry — `git stash drop` doesn't touch workdir).
    Close { status: String, refresh: bool },
    /// Replace overlay state after dropping one of N stashes. `git stash
    /// drop` doesn't change the workdir, so this variant never refreshes.
    Reopen {
        state: StashListState,
        status: String,
    },
}

impl StashListState {
    /// `Ok(None)` means there are no stashes yet — the caller should set a
    /// "No stashes" status and not open the overlay. `Err(_)` propagates the
    /// underlying git error.
    pub fn open(repo: &mut GitRepo) -> Result<Option<Self>> {
        let entries = repo.stash_list()?;
        if entries.is_empty() {
            Ok(None)
        } else {
            Ok(Some(Self {
                entries,
                selected: 0,
            }))
        }
    }

    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn move_down(&mut self) {
        if self.selected < self.entries.len().saturating_sub(1) {
            self.selected += 1;
        }
    }

    pub fn pop(&mut self, repo: &mut GitRepo) -> StashListOutcome {
        let Some(entry) = self.entries.get(self.selected) else {
            return StashListOutcome::Close {
                status: String::new(),
                refresh: false,
            };
        };
        let idx = entry.index;
        let sel = self.selected;
        match repo.stash_pop(idx) {
            Ok(()) => StashListOutcome::Close {
                status: format!("Popped stash@{{{sel}}}"),
                refresh: true,
            },
            Err(e) => StashListOutcome::Close {
                status: format!("Stash pop failed: {e}"),
                refresh: false,
            },
        }
    }

    pub fn apply(&mut self, repo: &mut GitRepo) -> StashListOutcome {
        let Some(entry) = self.entries.get(self.selected) else {
            return StashListOutcome::Stay {
                status: None,
                refresh: false,
            };
        };
        let idx = entry.index;
        let sel = self.selected;
        match repo.stash_apply(idx) {
            Ok(()) => StashListOutcome::Stay {
                status: Some(format!("Applied stash@{{{sel}}}")),
                refresh: true,
            },
            Err(e) => StashListOutcome::Stay {
                status: Some(format!("Stash apply failed: {e}")),
                refresh: false,
            },
        }
    }

    /// Returns `Err` when the post-drop re-list fails. The old call site
    /// at `src/app.rs:1256` swallowed this error; surfacing it as a visible
    /// status message is intentional.
    pub fn drop_selected(&mut self, repo: &mut GitRepo) -> Result<StashListOutcome> {
        let Some(entry) = self.entries.get(self.selected) else {
            return Ok(StashListOutcome::Close {
                status: String::new(),
                refresh: false,
            });
        };
        let idx = entry.index;
        let sel = self.selected;
        match repo.stash_drop(idx) {
            Ok(()) => {
                let new_entries = repo.stash_list()?;
                if new_entries.is_empty() {
                    Ok(StashListOutcome::Close {
                        status: format!("Dropped stash@{{{sel}}}"),
                        refresh: false,
                    })
                } else {
                    let new_selected = sel.min(new_entries.len().saturating_sub(1));
                    Ok(StashListOutcome::Reopen {
                        state: StashListState {
                            entries: new_entries,
                            selected: new_selected,
                        },
                        status: format!("Dropped stash@{{{sel}}}"),
                    })
                }
            }
            Err(e) => Ok(StashListOutcome::Close {
                status: format!("Stash drop failed: {e}"),
                refresh: false,
            }),
        }
    }
}

pub fn render(state: &StashListState, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(70, 50, frame.area());
    frame.render_widget(Clear, area);

    let mut title_spans = vec![Span::from(format!(" Stashes ({}) ", state.entries.len()))];
    title_spans.extend(keymap::hint_line(InputContext::StashList, theme).spans);
    title_spans.push(Span::from(" "));

    let block = Block::default()
        .title(Line::from(title_spans))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.magenta))
        .style(Style::default().bg(theme.bg));

    let items: Vec<ListItem> = state
        .entries
        .iter()
        .map(|e| {
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("stash@{{{}}} ", e.index),
                    Style::default()
                        .fg(theme.yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(&e.message, Style::default().fg(theme.fg)),
            ]))
        })
        .collect();

    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .bg(theme.fg_dim)
            .add_modifier(Modifier::BOLD),
    );

    let mut list_state = ListState::default();
    list_state.select(Some(state.selected));
    frame.render_stateful_widget(list, area, &mut list_state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    /// Build a TestRepo + GitRepo wrapper, ready for stash setup.
    fn setup() -> (TestRepo, GitRepo) {
        let tr = TestRepo::with_initial_commit();
        let repo = GitRepo::open(&tr.path_str()).expect("open repo");
        (tr, repo)
    }

    /// Create one stash by adding an untracked file then stashing it.
    ///
    /// Modifying a *tracked* file then immediately calling `stash_save` is
    /// flaky inside libgit2 when both operations land in the same mtime
    /// second: `stash_save` records an empty diff much of the time, so a
    /// follow-up `pop` is a no-op and the workdir keeps the HEAD content.
    /// Calling `repo.statuses(None)` to nudge the stat cache reduces but
    /// does not eliminate the failure, so stat-cache invalidation is not
    /// the sole cause. Adding an *untracked* file bypasses the affected
    /// code path entirely (0 failures across 50 runs in our diagnostic).
    ///
    /// Run `cargo test diagnose_racy_stash -- --ignored --nocapture` to see
    /// the data behind this choice.
    fn make_stash(tr: &TestRepo, repo: &mut GitRepo, marker: &str) {
        tr.write_file(&format!("scratch_{marker}.txt"), "content\n");
        repo.stash_save(None).expect("stash save");
    }

    #[test]
    fn test_open_returns_none_when_no_stashes() {
        let (_tr, mut repo) = setup();
        let result = StashListState::open(&mut repo).expect("open ok");
        assert!(result.is_none());
    }

    #[test]
    fn test_open_returns_state_with_entries() {
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        make_stash(&tr, &mut repo, "b");
        let state = StashListState::open(&mut repo)
            .expect("open ok")
            .expect("non-empty");
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn test_pop_returns_close_with_status() {
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        // After stash_save, the untracked file is gone.
        assert!(!tr.workdir().join("scratch_a.txt").exists());
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        match state.pop(&mut repo) {
            StashListOutcome::Close { status, refresh } => {
                assert!(
                    status.contains("Popped stash@{0}"),
                    "unexpected status: {status}"
                );
                assert!(refresh, "pop success changed the workdir; should refresh");
            }
            _ => panic!("pop should return Close"),
        }
        // After pop, the stashed file is back in the workdir.
        let content = std::fs::read_to_string(tr.workdir().join("scratch_a.txt")).unwrap();
        assert_eq!(content, "content\n");
    }

    #[test]
    fn test_apply_returns_stay_with_refresh() {
        // Pins current behaviour: apply keeps the overlay open and refreshes.
        // Matches `git stash apply` which preserves the stash.
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        match state.apply(&mut repo) {
            StashListOutcome::Stay { status, refresh } => {
                assert!(refresh, "apply success should request refresh");
                let status = status.expect("status set on success");
                assert!(
                    status.contains("Applied stash@{0}"),
                    "unexpected status: {status}"
                );
            }
            _ => panic!("apply should return Stay"),
        }
        // The stash is still in the list (apply preserves it).
        let entries = repo.stash_list().unwrap();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn test_drop_one_of_many_returns_reopen() {
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        make_stash(&tr, &mut repo, "b");
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        assert_eq!(state.entries.len(), 2);
        match state.drop_selected(&mut repo).expect("drop ok") {
            StashListOutcome::Reopen {
                state: new_state,
                status,
            } => {
                assert_eq!(new_state.entries.len(), 1);
                assert!(
                    status.contains("Dropped stash@{0}"),
                    "unexpected status: {status}"
                );
            }
            _ => panic!("drop of one of N should return Reopen"),
        }
    }

    #[test]
    fn test_drop_last_entry_returns_close() {
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        match state.drop_selected(&mut repo).expect("drop ok") {
            StashListOutcome::Close { status, refresh } => {
                assert!(
                    status.contains("Dropped stash@{0}"),
                    "unexpected status: {status}"
                );
                assert!(!refresh, "drop does not touch the workdir; no refresh");
            }
            _ => panic!("drop of last entry should return Close"),
        }
        assert!(repo.stash_list().unwrap().is_empty());
    }

    #[test]
    fn test_move_up_clamps_at_zero() {
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        make_stash(&tr, &mut repo, "b");
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        assert_eq!(state.selected, 0);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn test_move_down_clamps_at_last_entry() {
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        make_stash(&tr, &mut repo, "b");
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down(); // already at last; stays
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn test_pop_error_returns_close_with_no_refresh() {
        // Recreate the same untracked file the stash captured — `git stash
        // pop` refuses to overwrite untracked files in the workdir, so pop
        // errors. The error path must not request a refresh (workdir unchanged).
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        tr.write_file("scratch_a.txt", "interloper\n");
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        match state.pop(&mut repo) {
            StashListOutcome::Close { status, refresh } => {
                assert!(
                    status.contains("Stash pop failed"),
                    "unexpected status: {status}"
                );
                assert!(!refresh, "failed pop should not request refresh");
            }
            _ => panic!("pop should return Close"),
        }
    }

    #[test]
    fn test_apply_error_returns_stay_with_no_refresh() {
        // Same conflict setup as pop-error but on apply: must return Stay
        // (overlay still open) with refresh=false (workdir unchanged).
        let (tr, mut repo) = setup();
        make_stash(&tr, &mut repo, "a");
        tr.write_file("scratch_a.txt", "interloper\n");
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        match state.apply(&mut repo) {
            StashListOutcome::Stay { status, refresh } => {
                let s = status.expect("status set on apply error");
                assert!(s.contains("Stash apply failed"), "unexpected status: {s}");
                assert!(!refresh, "failed apply should not request refresh");
            }
            _ => panic!("apply should return Stay"),
        }
    }

    // ── Diagnostic: validates the racy-stash hypothesis ──────────────────────
    //
    // The hypothesis: when write + `stash_save` happen within the same mtime
    // second on a *tracked* file, libgit2's index stat cache treats the file
    // as unchanged → `stash_save` records an empty diff → `pop` is a no-op →
    // workdir still has the HEAD content, not the stashed content.
    //
    // Three scenarios run N times each and the failure counts are printed.
    // Run with: cargo test diagnose_racy_stash -- --ignored --nocapture

    /// Round-trip: modify a tracked file, stash, pop, check content matches.
    /// Returns Err on mismatch (the racy failure mode).
    fn try_tracked(refresh_index: bool) -> std::result::Result<(), String> {
        let tr = TestRepo::with_initial_commit();
        let mut repo = GitRepo::open(&tr.path_str()).map_err(|e| e.to_string())?;
        tr.write_file("hello.txt", "dirty\n");
        if refresh_index {
            // Force libgit2 to re-stat the workdir before stashing.
            let _ = repo.repo.statuses(None).map_err(|e| e.to_string())?;
        }
        repo.stash_save(None).map_err(|e| e.to_string())?;
        let mut state = StashListState::open(&mut repo)
            .map_err(|e| e.to_string())?
            .ok_or("no stash entries after save")?;
        match state.pop(&mut repo) {
            StashListOutcome::Close { status, .. } => {
                if !status.contains("Popped") {
                    return Err(format!("unexpected status: {status}"));
                }
            }
            _ => return Err("pop did not return Close".into()),
        }
        let content =
            std::fs::read_to_string(tr.workdir().join("hello.txt")).map_err(|e| e.to_string())?;
        if content != "dirty\n" {
            return Err(format!(
                "content mismatch: got {content:?}, want \"dirty\\n\""
            ));
        }
        Ok(())
    }

    /// Same round-trip but with an untracked file (the fix used by the real
    /// suite). Should never fail.
    fn try_untracked() -> std::result::Result<(), String> {
        let tr = TestRepo::with_initial_commit();
        let mut repo = GitRepo::open(&tr.path_str()).map_err(|e| e.to_string())?;
        tr.write_file("scratch.txt", "content\n");
        repo.stash_save(None).map_err(|e| e.to_string())?;
        let mut state = StashListState::open(&mut repo)
            .map_err(|e| e.to_string())?
            .ok_or("no stash entries after save")?;
        match state.pop(&mut repo) {
            StashListOutcome::Close { status, .. } => {
                if !status.contains("Popped") {
                    return Err(format!("unexpected status: {status}"));
                }
            }
            _ => return Err("pop did not return Close".into()),
        }
        let content =
            std::fs::read_to_string(tr.workdir().join("scratch.txt")).map_err(|e| e.to_string())?;
        if content != "content\n" {
            return Err(format!("content mismatch: got {content:?}"));
        }
        Ok(())
    }

    #[test]
    #[ignore = "diagnostic: run with --ignored --nocapture"]
    fn diagnose_racy_stash() {
        const RUNS: usize = 50;
        let mut tracked_fail = 0;
        let mut tracked_fail_msgs: Vec<String> = Vec::new();
        let mut refreshed_fail = 0;
        let mut refreshed_fail_msgs: Vec<String> = Vec::new();
        let mut untracked_fail = 0;

        for _ in 0..RUNS {
            if let Err(msg) = try_tracked(false) {
                tracked_fail += 1;
                if tracked_fail_msgs.len() < 3 {
                    tracked_fail_msgs.push(msg);
                }
            }
            if let Err(msg) = try_tracked(true) {
                refreshed_fail += 1;
                if refreshed_fail_msgs.len() < 3 {
                    refreshed_fail_msgs.push(msg);
                }
            }
            if try_untracked().is_err() {
                untracked_fail += 1;
            }
        }

        eprintln!("\n=== racy-stash hypothesis diagnostic ({RUNS} runs each) ===");
        eprintln!("  tracked (no refresh):           {tracked_fail:>2}/{RUNS} failed");
        if !tracked_fail_msgs.is_empty() {
            eprintln!("    sample failures: {tracked_fail_msgs:?}");
        }
        eprintln!("  tracked + repo.statuses(None):  {refreshed_fail:>2}/{RUNS} failed");
        if !refreshed_fail_msgs.is_empty() {
            eprintln!("    sample failures: {refreshed_fail_msgs:?}");
        }
        eprintln!("  untracked file:                 {untracked_fail:>2}/{RUNS} failed");
        eprintln!();
        eprintln!("Interpretation:");
        eprintln!("  - If tracked > 0 and untracked == 0, the workaround in this");
        eprintln!("    suite (untracked file) is justified.");
        eprintln!("  - If refresh column == 0 and tracked > 0, the cause is the");
        eprintln!("    libgit2 stat cache: index does not re-stat between write");
        eprintln!("    and stash, so the diff comes up empty.");
        eprintln!();
    }
}
