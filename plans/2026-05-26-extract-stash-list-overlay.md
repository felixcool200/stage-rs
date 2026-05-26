# Extract StashList Overlay into Self-Contained Module

> **Status:** COMPLETED

## Specification

**Problem:** Each `Overlay` variant in this codebase is implemented across four files in four different layers — state in `src/app.rs`, key resolution in `src/keymap.rs`, key routing in `src/event.rs`, and rendering in `src/ui/popup.rs`. The stash overlay alone touches:

- `src/app.rs:125` — payload fields on the `Overlay::StashList` variant.
- `src/app.rs:247-251, 287` — six `Message` variants (`StashSave`, `OpenStashList`, `StashPop`, `StashApply`, `StashDrop`, `DirtyCheckoutStash`).
- `src/app.rs:641-654` — dispatch arms in `App::update`.
- `src/app.rs:1169-1272` — five handler methods (`handle_stash_save`, `handle_open_stash_list`, `handle_stash_pop`, `handle_stash_apply`, `handle_stash_drop`).
- `src/app.rs:1763, 1863` — overlay-aware arms in `handle_move_up` / `handle_move_down`.
- `src/event.rs:40` — `Overlay::StashList { .. } => keymap::resolve(InputContext::StashList, key)`.
- `src/keymap.rs:20, 414-426, 598, 611` — `InputContext::StashList`, the `STASH_LIST` binding table, the resolver match, and the hint-line plumbing.
- `src/ui/popup.rs:34, 516-559` — dispatch arm and `render_stash_list` function.

Adding a new overlay or changing an existing one requires touching four files in four layers. `app.rs` is 2907 lines, `popup.rs` is 626, `keymap.rs` is 1142, largely because all per-overlay logic accumulates there. There are no tests of overlay behavior in isolation — the integration tests in `app.rs` exercise the full `App` to test stash flows.

**Goal:** A reader can find every piece of the stash overlay's behavior in one file: `src/overlays/stash_list.rs`. That file owns its state struct, its `update`-loop dispatch, its renderer, and its unit tests. `App::update` delegates to one entry point per message rather than open-coding the logic inline. The pattern is documented well enough that the seven remaining overlays can follow it in subsequent plans.

**Scope:**

**In:**
- New `src/overlays/` module containing `mod.rs` + `stash_list.rs`.
- Migrate stash state, dispatch, and rendering for `Overlay::StashList` only.
- Add unit tests for `StashListState::update` covering each operation against a real `TestRepo`.
- Update the `Overlay::StashList` variant to wrap a `StashListState` struct (state is owned by the module, not inlined into the enum).

**Out:**
- Other overlays (`Confirm`, `CommitInput`, `GitLog`, `BranchList`, `CommitDetail`, `Rebase`, `DirtyCheckout`) — each gets its own follow-up plan.
- Decentralising `keymap.rs`. The `InputContext::StashList` variant and the `STASH_LIST` binding table stay in `keymap.rs` for now; only state, dispatch, and rendering move. Centralised keymap stays because changing it requires changing every overlay at once.
- `handle_dirty_checkout_stash` at `src/app.rs:1371` — it calls `repo.stash_save` but belongs to the DirtyCheckout overlay, which is out of scope.
- Renaming or restructuring `Message` variants. The global `Message` enum stays — only the handlers move.

**Success Criteria:**

- [ ] `src/overlays/stash_list.rs` exists and contains `StashListState`, an `update` method, a `render` function, and unit tests.
- [ ] `src/overlays/mod.rs` exists and exports `stash_list`.
- [ ] `Overlay::StashList` is a tuple variant wrapping `StashListState` (no inline `entries` / `selected` fields).
- [ ] No `Overlay::StashList { entries, selected }` destructuring exists outside `src/overlays/stash_list.rs`.
- [ ] `src/ui/popup.rs::render_stash_list` is gone; the dispatch arm calls `crate::overlays::stash_list::render`.
- [ ] The five `handle_stash_*` methods are removed from `app.rs`; `App::update` calls into the module instead.
- [ ] The navigation arms at `src/app.rs:1763` and `src/app.rs:1863` delegate `MoveUp`/`MoveDown` to `StashListState`.
- [ ] All four `cargo` checks pass: `cargo fmt --check`, `cargo clippy --tests -- -D warnings`, `cargo test`, `cargo build`.
- [ ] At least four new unit tests for `StashListState::update` (one each for pop, apply, drop, drop-from-last-entry-leaves-overlay-closed).
- [ ] `cargo test --quiet overlays::stash_list` runs ≥ 8 tests, all green (count is module-scoped so unrelated test additions don't shift the floor).
- [ ] Total `app.rs` line count drops by ≥ 80 lines (current 2907 → ≤ 2827). If it stays flat or grows, the abort criteria below apply.

## Context Loading

```bash
# Files the agent must read before starting:
read src/app.rs                       # focus: lines 110-160, 246-290, 640-660, 1167-1272, 1755-1870
read src/ui/popup.rs                  # focus: lines 34, 516-559 (render_stash_list)
read src/keymap.rs                    # focus: lines 20, 410-430, 595-615 (InputContext + STASH_LIST table)
read src/event.rs                     # focus: lines 35-50 (overlay routing)
read src/git/operations.rs            # focus: lines 180-230 (stash_save/pop/apply/drop/list)
read src/git/test_helpers.rs          # for the TestRepo fixture pattern

# Reference the test patterns:
grep -n "fn test_stash" src/git/operations.rs
```

## Tasks

### Task 1: Create the overlays module and migrate StashList end-to-end

**Context:** `src/app.rs`, `src/ui/popup.rs`, `src/event.rs`, `src/overlays/` (new), `src/git/operations.rs`, `src/git/test_helpers.rs`

**Design contract (read first):**

```rust
// src/overlays/stash_list.rs
pub struct StashListState {
    pub entries: Vec<StashEntry>,
    pub selected: usize,
}

/// What App should do after the overlay handles a key.
pub enum StashListOutcome {
    /// Overlay stays open; optionally surface a status message.
    Stay { status: Option<String> },
    /// Close the overlay; surface a status message; the App will then refresh
    /// status + diff (current behaviour for pop / drop-of-last-entry).
    Close { status: String },
    /// Replace the overlay state with `state` (e.g. after dropping one of N
    /// stashes); surface a status.
    Reopen { state: StashListState, status: String },
}

impl StashListState {
    /// `Ok(None)` means there are no stashes yet — the caller should set a
    /// "No stashes" status and not open the overlay. `Err(_)` propagates the
    /// underlying git error so the call site can render it.
    pub fn open(repo: &mut GitRepo) -> Result<Option<Self>>;
    pub fn move_up(&mut self);
    pub fn move_down(&mut self);
    pub fn pop(&mut self, repo: &mut GitRepo) -> StashListOutcome;
    pub fn apply(&mut self, repo: &mut GitRepo) -> StashListOutcome;
    pub fn drop_selected(&mut self, repo: &mut GitRepo) -> Result<StashListOutcome>;
}

pub fn render(state: &StashListState, theme: &Theme, frame: &mut Frame);
```

`Outcome` keeps the module ignorant of `App` fields (`status_message`, `overlay`, `diff_state`); only `App` knows how to translate each variant into field mutations. `drop_selected` returns `Result<_>` because the re-list step can fail and today's code at `src/app.rs:1256` swallows that error — fixing the swallow is part of this work.

**Behaviour to pin (verified against current code, do not change):**

| Action | Current code | Outcome variant |
|---|---|---|
| `pop` success | overlay closed, status "Popped stash@{N}", refresh+diff | `Close { status }` |
| `pop` error | overlay closed (closed _before_ the call at `app.rs:1208`), status "Stash pop failed: {e}" | `Close { status }` |
| `apply` success | overlay stays open, status "Applied stash@{N}", refresh+diff | `Stay { status: Some(_) }` |
| `apply` error | overlay stays open, status "Stash apply failed: {e}" | `Stay { status: Some(_) }` |
| `drop` success, list non-empty after | overlay re-set with new entries, status "Dropped stash@{N}" | `Reopen { state, status }` |
| `drop` success, list empty after | overlay closed, status "Dropped stash@{N}" | `Close { status }` |
| `drop` success, re-list errors | **today: silently closed with success status** — bug fix in this plan | `Err(eyre!(...))` propagated to App, surfaced as "Stash list failed: {e}" |
| `drop` error | overlay closed (closed _before_ the call at `app.rs:1252`), status "Stash drop failed: {e}" | `Close { status }` |
| `move_up` / `move_down` | clamp at 0 / `entries.len() - 1` | `Stay { status: None }` |

`apply` keeping the overlay open is correct: `git stash apply` preserves the stash, so the listing remains accurate and the user can apply another.

**Steps:**

1. [ ] Create `src/overlays/mod.rs` with `pub mod stash_list;` and add `mod overlays;` to `src/main.rs`.
2. [ ] Create `src/overlays/stash_list.rs` with the struct, enum, and methods sketched in the design contract. `open` returns `Ok(None)` when the stash list is empty (preserving today's "No stashes" status message at the call site).
3. [ ] Move the body of `render_stash_list` (`src/ui/popup.rs:516-559`) into `stash_list::render`. Adjust imports; the function still calls `keymap::hint_line(InputContext::StashList, theme)`. Delete the old function.
4. [ ] Update the dispatch in `src/ui/popup.rs:34` to `Overlay::StashList(state) => crate::overlays::stash_list::render(state, theme, frame)`.
5. [ ] Change the `Overlay::StashList` variant in `src/app.rs:125` from a struct variant to a tuple variant `StashList(StashListState)`. Update every match arm in the project that destructures it (use the success criteria above as the checklist).
6. [ ] Replace `handle_open_stash_list` (`src/app.rs:1185`) with a call to `StashListState::open`. If it returns `Ok(None)`, set `status_message = Some("No stashes".into())`. If `Ok(Some(state))`, set `Overlay::StashList(state)`.
7. [ ] Replace `handle_stash_pop`, `handle_stash_apply`, `handle_stash_drop` with delegators that call the corresponding methods on the overlay's state and translate the returned `StashListOutcome` into `App` mutations:
   - `Stay { status }` → set `status_message` if `Some(_)`; overlay untouched.
   - `Close { status }` → `overlay = Overlay::None`, set `status_message`, call `refresh()` and `load_selected_diff()`.
   - `Reopen { state, status }` → `overlay = Overlay::StashList(state)`, set `status_message`, call `refresh()` and `load_selected_diff()`.
   - For `drop_selected`'s `Err(e)`: `overlay = Overlay::None`, `status_message = Some(format!("Stash list failed: {e}"))`. This intentionally surfaces the previously-swallowed re-list error.
8. [ ] In `handle_move_up` (`src/app.rs:1763`) and `handle_move_down` (`src/app.rs:1863`), replace the inline mutations with `state.move_up()` / `state.move_down()`. (This is mostly cosmetic — the overlay-aware `match` itself stays in `app.rs` because decentralising key dispatch is out of scope. Net change is small; do it anyway for consistency with the pattern.)
9. [ ] Leave `handle_stash_save` (`src/app.rs:1169`) where it is — it does not depend on overlay state and is the "create a stash" entry point; moving it would expand the scope beyond the overlay. A reader looking for stash behaviour will find this single handler in `app.rs` and everything else in `overlays/stash_list.rs`; that asymmetry is acceptable because stash creation has no UI of its own.
10. [ ] Add a `#[cfg(test)] mod tests` block to `src/overlays/stash_list.rs`. Each test uses `TestRepo::with_initial_commit()` plus a `tr.write_file(...)` + `stash_save` setup. Required tests:
    - `test_open_returns_none_when_no_stashes`
    - `test_open_returns_state_with_entries`
    - `test_pop_returns_close_with_status`
    - `test_apply_returns_stay_with_status`  (pins: apply keeps the overlay open)
    - `test_drop_one_of_many_returns_reopen`
    - `test_drop_last_entry_returns_close`
    - `test_move_up_clamps_at_zero`
    - `test_move_down_clamps_at_last_entry`
11. [ ] Run preflight and fix any clippy warnings introduced (likely `dead_code` on now-orphan helpers in `app.rs` and missing imports in the new module).

**Verify:**

Automated:

```bash
cargo fmt --check
cargo clippy --tests -- -D warnings
cargo test
cargo test --quiet overlays::stash_list   # must run ≥ 8 tests, all green
```

Manual TUI verification against a repo with multiple stashes (`tests/create_test_repo.sh` plus extra `git stash` invocations):

```
□ Open stash list with 0 stashes → status "No stashes", no overlay opens.
□ Open with N≥2 stashes → overlay renders with correct count in title.
□ ↓ from bottom entry → cursor stays on last entry.
□ ↑ from first entry → cursor stays on first entry.
□ Apply → overlay stays open, status "Applied stash@{N}", file appears in
  workdir, stash still listed in entries.
□ Drop on one of N → overlay reopens with N-1 entries, selected clamped.
□ Drop on last entry → overlay closes, status set.
□ Pop on any entry → overlay closes, file appears in workdir, stash removed.
□ Force `repo.stash_list()` to fail after a drop (e.g. corrupt the stash ref
  via `git update-ref -d refs/stash` between drop and re-list) → status
  "Stash list failed: {e}", overlay closed. (Optional; only if reachable.)
```

---

## Abort criteria

Do **not** roll the pattern out to the remaining seven overlays if any of the following emerges while executing this plan:

- `StashListOutcome` grows beyond 4 variants to express stash semantics. That means the indirection is leaking, and we should rethink before duplicating it.
- `render(&StashListState, ...)` needs `&App` or `&Theme` fields outside the public `Theme` — implies overlay rendering isn't actually decoupleable from app state.
- `drop_selected` or any other method needs to call back into `App` (not just `&mut GitRepo`). That would mean overlays aren't a clean ownership boundary in this codebase.
- The migration adds net lines instead of removing them. Goal is `app.rs` -150 ± 30 lines after the cutover; if it grows or stays flat, the indirection isn't paying for itself.

Document whichever signal fires in a "Findings" section at the bottom of this plan before deciding next steps.

---

## Risks and tradeoffs

| Risk | Mitigation |
|---|---|
| The `StashListOutcome` indirection adds boilerplate for a single overlay | Accept for now; it pays off when the second overlay (e.g. `BranchList`) follows the same pattern. If after extracting two overlays the indirection feels gratuitous, retire it then. |
| `handle_stash_drop` currently re-lists stashes inline after a successful drop (`src/app.rs:1256`). Moving that re-list into the state means the module needs a `&mut GitRepo` to re-call `stash_list()` | The design contract already passes `&mut GitRepo` to `drop_selected`; the re-list happens there. |
| `MoveUp` / `MoveDown` are global `Message` variants that route through `handle_move_up`'s overlay-aware match. After extraction, the navigation arms still live in `handle_move_up` but delegate to the state | This is intentional. Truly decentralising key dispatch is a larger architectural change (see Follow-up). |
| Test setup needs `&mut GitRepo`; the existing stash tests in `src/git/operations.rs` already do this with `let mut tr = TestRepo::with_initial_commit()` | Reuse that pattern. |

## Follow-up (out of scope for this plan)

Each remaining overlay gets its own per-overlay plan, all following the template proven by this extraction:

| Overlay | Rough complexity |
|---|---|
| `Confirm` | trivial — message + `PendingAction` |
| `DirtyCheckout` | trivial — branch + has_conflicts flag, depends on stash + force-checkout primitives |
| `CommitInput` | small — wraps `TextInput`, has its own key polling path in `main.rs` |
| `BranchList` | medium — list + creating-branch sub-state |
| `GitLog` | medium — list + scroll; opens `CommitDetail` |
| `Rebase` | medium-large — interactive cycle action, move-up/move-down, execute |
| `CommitDetail` | largest — has nested diff navigation, file extensions, and a log_entries field for cross-commit navigation |

After all eight overlays are extracted, a second pass can:

1. Move the `InputContext::Foo` variants and binding tables into each overlay module so that `keymap.rs` only owns the resolver, not the bindings.
2. Reduce the global `Message` enum to top-level commands; overlay-internal messages become module-local enums.
3. Consider extracting overlay-affecting fields out of the `App` god struct (24 public fields → a `Workspace` / `Navigation` / `IO` decomposition).

## Findings (post-execution)

| Criterion | Plan target | Actual | Verdict |
|---|---|---|---|
| `StashListOutcome` variant count | ≤ 4 | 3 (Stay, Close, Reopen) | ✅ within bound |
| `render` needs only `&StashListState, &Theme, &mut Frame` | yes | yes | ✅ no `&App` leak |
| `drop_selected` needs only `&mut GitRepo` | yes | yes | ✅ no `&App` leak |
| `app.rs` lines drop ≥ 80 | yes | **+15** (grew) | ❌ missed |
| Module-scoped tests ≥ 8 | yes | 10 (8 happy + 2 error) | ✅ |

**The `app.rs`-specific line target was the wrong proxy.** The substantive goal — stash logic colocated in one file, unit-testable, swallowed re-list error surfaced — was achieved. Where the lines actually went:

- `src/overlays/stash_list.rs`: +497 new (state, dispatch, render, 10 tests, ignored diagnostic).
- `src/ui/popup.rs`: −64 (render fn + `centered_rect` removed).
- `src/ui.rs`: +20 (hoisted `centered_rect` as `pub(crate)`).
- `src/app.rs`: +15 (delegators are smaller than handlers, but the new `apply_stash_outcome` translator + `refresh_and_reload_diff` helper + e2e integration test eat the savings).

Net source diff: **−28 lines** across the four files, plus the new overlay module.

**Per the plan's abort criteria, do NOT mechanically apply this pattern to the other seven overlays without rethinking the delegator overhead.** The `Outcome` enum + `apply_*_outcome` translator + integration test is ~70 lines of scaffolding per overlay. With 8 overlays that's ~560 lines of new scaffolding — a real cost that the first extraction's overhead just doesn't reveal. Two routes forward worth considering before extracting the next overlay:

1. Generalise `apply_*_outcome` into a single `OverlayOutcome` trait so each overlay shares the translator.
2. Audit which overlays even need the full pattern. `Confirm` and `DirtyCheckout` may not justify the indirection at all.

## Validated and refuted side-claims

While executing, I hit flaky failures in stash tests and proposed a "libgit2 stat-cache race" hypothesis. The `diagnose_racy_stash` test (`#[ignore]`) ran 50 iterations of three scenarios:

| Scenario | Failures |
|---|---|
| Tracked file write → stash | 24/50 (48%) |
| Tracked + `repo.statuses(None)` refresh | 17/50 (34%) |
| Untracked file → stash | 0/50 (0%) |

So the hypothesis was **half-right**: there's a real same-second race, but stat-cache refresh doesn't fix it. The untracked-file workaround does (0 failures). The doc-comment on `make_stash` records this without claiming a deeper mechanism we didn't prove.

## Review notes

devils-advocate (2026-05-26) flagged:

- **Outcome enum couldn't express `drop`'s re-list-failure path.** Fixed by renaming `Refresh { status }` → `Reopen { state, status }` and having `drop_selected` return `Result<StashListOutcome>` so the re-list error can propagate — converting a previously-swallowed git2 error into a visible status message.
- **`apply` behaviour was admitted-unknown.** Re-read `src/app.rs:1224-1245`: `apply` does not touch `self.overlay` (unlike `pop`/`drop`), keeping the overlay open with the same entries — which is correct because `git stash apply` preserves the stash. Pinned as `Stay { status: Some(_) }`. Not a bug.
- **Test-count criterion `≥ 188 tests` was brittle** (unrelated test additions would shift the floor). Replaced with module-scoped `cargo test --quiet overlays::stash_list` + a line-count delta on `app.rs`.
- **No manual TUI verification.** Added a checklist of overlay-flow scenarios.
- **No abort criteria.** Added explicit signals that say "do not generalise to the other seven overlays."
- **Q3 (split into 1a/1b/1c) was not adopted.** Per `ce:writing-plans`, "separate tasks for model, service, tests should be one task." Kept as a single task with the steps ordered so `cargo test` is green at multiple intermediate points (after step 5 adapter; after step 7 cutover; after step 10 tests).
- **Q5 (move_up/down delegation is cosmetic) was not changed.** Acknowledged in step 8: real win comes from decentralising key dispatch, which is out of scope.
- **Q1 (extract `Confirm` first instead) was considered and rejected.** `Confirm` has 2 fields, no `&mut GitRepo` calls, no list nav — it would test the trivial case of the outcome enum but say nothing about whether the pattern handles repo side effects or list mutation. `StashList` is the smallest extraction that exercises both, so its success or failure is informative either way.

ce:code-reviewer (post-execution) flagged and were addressed:

- **`cargo fmt --check` was failing** — single line-wrap, fixed.
- **`test_open_returns_state_with_entries` was passing `"dirty1\n"` as a filename marker** — embedded newline in filename, fixed to `"a"`/`"b"`.
- **Failed pop / failed drop / drop-of-last-entry were triggering wasted `refresh()`** — added `refresh: bool` to `Close { ... }` so error paths skip the refresh. `Reopen` never refreshes (drop doesn't touch workdir).
- **`centered_rect` was duplicated** between `ui/popup.rs` and `overlays/stash_list.rs` — hoisted to `pub(crate) fn` in `src/ui.rs`.
- **`refresh() + load_selected_diff()` was duplicated** across the `Close`/`Reopen` arms of `apply_stash_outcome` — extracted as `refresh_and_reload_diff`.
- **Drop-then-relist-failure message was confusing** ("Stash list failed: ..." after a successful drop) — reworded to "Dropped stash, but re-list failed: ...".
- **`make_stash` doc-comment overstated certainty** about the libgit2 stat-cache cause — softened to match the diagnostic data (which only partially supports the hypothesis).
- **No error-path test coverage** for `pop`/`apply` — added `test_pop_error_returns_close_with_no_refresh` and `test_apply_error_returns_stay_with_no_refresh`, both inducing a conflict by writing the same untracked file the stash captures.
