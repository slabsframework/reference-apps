//! Formal Stateright model and live SQLite conformance tests for Writebook's
//! leaf lifecycle, optimistic concurrency (`expected_fingerprint` / `If-Match`),
//! fractional ordering (`plan_move`), edit snapshot monotonicity, FTS5 search
//! index parity, and transactional outbox jobs.
//!
//! Zero spec drift: both production slabs (`slabs/leaves/*.rs`) and this
//! Stateright model call the exact same pure transition functions in
//! `slabs/leaves/_state.rs`.

use std::time::Instant;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use serde_json::{json, Value};
use slabs::prelude::position;
use stateright::{Checker, Model, Property};
use writebook::discovered_slabs::leaves::_state::{
    apply, plan_move, ActivityAction, EditAction, FtsSync, LeafCommand, LeafKind, LeafSnapshot,
    LeafStatus, MoveError, MovePlan, TransitionError,
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct ModelLeaf {
    id: u8,
    kind: LeafKind,
    status: LeafStatus,
    /// `f64::to_bits()` stored as `u64` so `ModelLeaf` derives `Copy + Eq + Hash`.
    score_bits: u64,
    /// Abstract content fingerprint (incremented on every real content mutation).
    fingerprint: u8,
    /// Number of `edits` rows recorded for this leaf.
    edit_count: u8,
    /// Whether this leaf has ever been trashed (for terminal monotonicity checks).
    was_trashed: bool,
    /// Fingerprint at the moment it was trashed (must never change afterward).
    trashed_fp: Option<u8>,
    /// Edit count immediately after trashing (must never grow afterward).
    trashed_edit_count: Option<u8>,
}

impl ModelLeaf {
    fn score(self) -> f64 {
        f64::from_bits(self.score_bits)
    }

    fn snapshot(self) -> LeafSnapshot<u8> {
        LeafSnapshot {
            kind: self.kind,
            status: self.status,
            fingerprint: self.fingerprint,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct FtsEntry {
    leaf_id: u8,
    fingerprint: u8,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct WritebookState {
    leaves: [ModelLeaf; 4],
    fts_index: Vec<FtsEntry>,
    /// Cached fingerprints of Leaf 1 held by two concurrent editors.
    editor_a_fp: Option<u8>,
    editor_b_fp: Option<u8>,
    /// Cached neighbor pair `(after_id, before_id)` captured before a concurrent move.
    stale_move_neighbors: Option<(u8, u8)>,
    /// Exact counts of committed side effects.
    real_updates: u8,
    trashes: u8,
    activity_jobs: u8,
    audit_entries: u8,
    /// Safety violation trackers.
    unseen_edit_destroyed_by_delete: bool,
    section_mutated_by_page_update: bool,
    /// Reachability witnesses.
    stale_move_conflict_seen: bool,
    stale_update_conflict_seen: bool,
    stale_delete_conflict_seen: bool,
    noop_update_seen: bool,
    not_a_page_rejected: bool,
    rolled_back_tx_seen: bool,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum WritebookAction {
    /// Editor A loads Leaf 1's current fingerprint.
    EditorALoadLeaf1,
    /// Editor B loads Leaf 1's current fingerprint.
    EditorBLoadLeaf1,
    /// Editor A saves Leaf 1 with its cached `expected_fingerprint`.
    EditorASubmitUpdate { same_content: bool },
    /// Editor B saves Leaf 1 with its cached `expected_fingerprint`.
    EditorBSubmitUpdate { same_content: bool },
    /// Editor A trashes Leaf 1 using its cached `expected_fingerprint`.
    EditorASubmitTrash,
    /// Editor B trashes Leaf 1 using its cached `expected_fingerprint`.
    EditorBSubmitTrash,
    /// Attempt `UpdatePage` on Leaf 3 (`Section`) — must be rejected with `NotAPage`.
    UpdateSectionAttempt,
    /// Capture current adjacency `(1, 2)` before Leaf 3 moves between them.
    CaptureAdjacentPair,
    /// Move Leaf 3 between Leaf 1 and Leaf 2.
    MoveLeaf3Between1And2,
    /// Submit previously captured neighbor pair `(1, 2)` for Leaf 3 (or Leaf 2).
    SubmitStaleMove,
    /// Unconditional backwards-compatible trash of Leaf 2 (`expected_fingerprint: None`).
    TrashLeaf2Unconditional,
    /// Begin a transaction that runs `apply`, then roll it back before commit.
    RollbackPendingUpdate,
}

struct WritebookWorkflowModel {
    max_steps: u8,
    enforce_delete_fingerprint: bool,
    enforce_move_adjacency: bool,
}

impl WritebookWorkflowModel {
    fn production() -> Self {
        Self {
            max_steps: 6,
            enforce_delete_fingerprint: true,
            enforce_move_adjacency: true,
        }
    }

    fn buggy_unguarded_delete() -> Self {
        Self {
            max_steps: 4,
            enforce_delete_fingerprint: false,
            enforce_move_adjacency: true,
        }
    }

    fn buggy_unvalidated_move() -> Self {
        Self {
            max_steps: 3,
            enforce_delete_fingerprint: true,
            enforce_move_adjacency: false,
        }
    }

    fn active_ordered_others(leaves: &[ModelLeaf; 4], exclude_id: u8) -> Vec<(u8, f64)> {
        let mut others: Vec<(u8, f64)> = leaves
            .iter()
            .filter(|l| l.status == LeafStatus::Active && l.id != exclude_id)
            .map(|l| (l.id, l.score()))
            .collect();
        others.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        others
    }

    fn run_page_update(
        state: &mut WritebookState,
        leaf_idx: usize,
        expected_fp: Option<u8>,
        same_content: bool,
    ) {
        let current = state.leaves[leaf_idx];
        let new_fp = if same_content {
            expected_fp.unwrap_or(current.fingerprint)
        } else {
            current.fingerprint.saturating_add(1)
        };
        let cmd = LeafCommand::UpdatePage {
            expected_fingerprint: expected_fp,
            new_fingerprint: new_fp,
        };
        match apply(Some(current.snapshot()), cmd) {
            Ok(tr) => {
                if !tr.mutated {
                    state.noop_update_seen = true;
                    return;
                }
                let leaf = &mut state.leaves[leaf_idx];
                if leaf.kind != LeafKind::Page {
                    state.section_mutated_by_page_update = true;
                }
                leaf.status = tr.next.status;
                leaf.fingerprint = tr.next.fingerprint;
                if let Some(EditAction::Update) = tr.edit_action {
                    leaf.edit_count = leaf.edit_count.saturating_add(1);
                    state.real_updates = state.real_updates.saturating_add(1);
                }
                if tr.fts_sync == FtsSync::Replace {
                    let leaf_id = leaf.id;
                    let fp = leaf.fingerprint;
                    state.fts_index.retain(|e| e.leaf_id != leaf_id);
                    state.fts_index.push(FtsEntry {
                        leaf_id,
                        fingerprint: fp,
                    });
                }
                if tr.activity_action == Some(ActivityAction::PageUpdated) {
                    state.activity_jobs = state.activity_jobs.saturating_add(1);
                }
            }
            Err(TransitionError::FingerprintConflict) => {
                state.stale_update_conflict_seen = true;
            }
            Err(TransitionError::NotAPage) => {
                state.not_a_page_rejected = true;
            }
            Err(_) => {}
        }
    }

    fn run_trash(&self, state: &mut WritebookState, leaf_idx: usize, cached_fp: Option<u8>) {
        let current = state.leaves[leaf_idx];
        let effective_expected = if self.enforce_delete_fingerprint {
            cached_fp
        } else {
            None
        };
        let cmd = LeafCommand::Trash {
            expected_fingerprint: effective_expected,
        };
        match apply(Some(current.snapshot()), cmd) {
            Ok(tr) => {
                if let Some(seen_fp) = cached_fp {
                    if seen_fp != current.fingerprint {
                        state.unseen_edit_destroyed_by_delete = true;
                    }
                }
                let leaf = &mut state.leaves[leaf_idx];
                leaf.status = tr.next.status;
                leaf.was_trashed = true;
                leaf.trashed_fp = Some(leaf.fingerprint);
                if let Some(EditAction::Trash) = tr.edit_action {
                    leaf.edit_count = leaf.edit_count.saturating_add(1);
                    state.trashes = state.trashes.saturating_add(1);
                }
                leaf.trashed_edit_count = Some(leaf.edit_count);
                if tr.fts_sync == FtsSync::Delete {
                    let leaf_id = leaf.id;
                    state.fts_index.retain(|e| e.leaf_id != leaf_id);
                }
                if tr.record_audit {
                    state.audit_entries = state.audit_entries.saturating_add(1);
                }
                if tr.activity_action == Some(ActivityAction::LeafTrashed) {
                    state.activity_jobs = state.activity_jobs.saturating_add(1);
                }
            }
            Err(TransitionError::FingerprintConflict) => {
                state.stale_delete_conflict_seen = true;
            }
            Err(_) => {}
        }
    }

    fn run_move(
        &self,
        state: &mut WritebookState,
        leaf_idx: usize,
        after_id: Option<u8>,
        before_id: Option<u8>,
    ) {
        let current = state.leaves[leaf_idx];
        if apply(Some(current.snapshot()), LeafCommand::Move).is_err() {
            return;
        }
        let target_id = current.id;
        let others = Self::active_ordered_others(&state.leaves, target_id);

        if !self.enforce_move_adjacency {
            if let (Some(aid), Some(bid)) = (after_id, before_id) {
                let prev = others.iter().find(|(id, _)| *id == aid).map(|(_, s)| *s);
                let next = others.iter().find(|(id, _)| *id == bid).map(|(_, s)| *s);
                if let (Some(p), Some(n)) = (prev, next) {
                    state.leaves[leaf_idx].score_bits =
                        position::between(Some(p), Some(n)).to_bits();
                }
            }
            return;
        }

        match plan_move(&target_id, &others, after_id.as_ref(), before_id.as_ref()) {
            Ok(MovePlan::SingleScore { score }) => {
                state.leaves[leaf_idx].score_bits = score.to_bits();
            }
            Ok(MovePlan::Rebalance { insert_idx }) => {
                let mut ordered: Vec<u8> = others.iter().map(|(id, _)| *id).collect();
                let clamped = insert_idx.min(ordered.len());
                ordered.insert(clamped, target_id);
                for (idx, id) in ordered.iter().enumerate() {
                    if let Some(leaf) = state.leaves.iter_mut().find(|l| l.id == *id) {
                        leaf.score_bits = ((idx + 1) as f64).to_bits();
                    }
                }
            }
            Err(MoveError::StaleNeighbors) => {
                state.stale_move_conflict_seen = true;
            }
            Err(_) => {}
        }
    }
}

impl Model for WritebookWorkflowModel {
    type State = WritebookState;
    type Action = WritebookAction;

    fn init_states(&self) -> Vec<Self::State> {
        let leaves = [
            ModelLeaf {
                id: 1,
                kind: LeafKind::Page,
                status: LeafStatus::Active,
                score_bits: 1.0_f64.to_bits(),
                fingerprint: 1,
                edit_count: 1,
                was_trashed: false,
                trashed_fp: None,
                trashed_edit_count: None,
            },
            ModelLeaf {
                id: 2,
                kind: LeafKind::Page,
                status: LeafStatus::Active,
                score_bits: 2.0_f64.to_bits(),
                fingerprint: 1,
                edit_count: 1,
                was_trashed: false,
                trashed_fp: None,
                trashed_edit_count: None,
            },
            ModelLeaf {
                id: 3,
                kind: LeafKind::Section,
                status: LeafStatus::Active,
                score_bits: 3.0_f64.to_bits(),
                fingerprint: 1,
                edit_count: 1,
                was_trashed: false,
                trashed_fp: None,
                trashed_edit_count: None,
            },
            ModelLeaf {
                id: 4,
                kind: LeafKind::Picture,
                status: LeafStatus::Active,
                score_bits: 4.0_f64.to_bits(),
                fingerprint: 1,
                edit_count: 1,
                was_trashed: false,
                trashed_fp: None,
                trashed_edit_count: None,
            },
        ];
        let fts_index = leaves
            .iter()
            .map(|l| FtsEntry {
                leaf_id: l.id,
                fingerprint: l.fingerprint,
            })
            .collect();
        vec![WritebookState {
            leaves,
            fts_index,
            editor_a_fp: None,
            editor_b_fp: None,
            stale_move_neighbors: None,
            real_updates: 0,
            trashes: 0,
            activity_jobs: 0,
            audit_entries: 0,
            unseen_edit_destroyed_by_delete: false,
            section_mutated_by_page_update: false,
            stale_move_conflict_seen: false,
            stale_update_conflict_seen: false,
            stale_delete_conflict_seen: false,
            noop_update_seen: false,
            not_a_page_rejected: false,
            rolled_back_tx_seen: false,
            steps: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.steps >= self.max_steps {
            return;
        }

        // Concurrent editors A and B on Leaf 1 (symmetry breaking: B loads only once A has loaded).
        if state.editor_a_fp.is_none() {
            actions.push(WritebookAction::EditorALoadLeaf1);
        } else {
            actions.push(WritebookAction::EditorASubmitUpdate {
                same_content: false,
            });
            actions.push(WritebookAction::EditorASubmitUpdate { same_content: true });
            actions.push(WritebookAction::EditorASubmitTrash);
        }
        if state.editor_b_fp.is_none() && state.editor_a_fp.is_some() {
            actions.push(WritebookAction::EditorBLoadLeaf1);
        } else if state.editor_b_fp.is_some() {
            actions.push(WritebookAction::EditorBSubmitUpdate {
                same_content: false,
            });
            actions.push(WritebookAction::EditorBSubmitTrash);
        }

        // Ordering & stale-neighbor concurrency.
        if state.stale_move_neighbors.is_none() {
            actions.push(WritebookAction::CaptureAdjacentPair);
        } else {
            actions.push(WritebookAction::SubmitStaleMove);
        }
        actions.push(WritebookAction::MoveLeaf3Between1And2);

        // Kind guard, unconditional trash, and rolled-back transaction atomicity.
        if !state.not_a_page_rejected {
            actions.push(WritebookAction::UpdateSectionAttempt);
        }
        if state.leaves[1].status == LeafStatus::Active {
            actions.push(WritebookAction::TrashLeaf2Unconditional);
        }
        if !state.rolled_back_tx_seen && state.leaves[0].status == LeafStatus::Active {
            actions.push(WritebookAction::RollbackPendingUpdate);
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        next.steps = next.steps.saturating_add(1);

        match action {
            WritebookAction::EditorALoadLeaf1 => {
                if next.leaves[0].status == LeafStatus::Active {
                    next.editor_a_fp = Some(next.leaves[0].fingerprint);
                }
            }
            WritebookAction::EditorBLoadLeaf1 => {
                if next.leaves[0].status == LeafStatus::Active {
                    next.editor_b_fp = Some(next.leaves[0].fingerprint);
                }
            }
            WritebookAction::EditorASubmitUpdate { same_content } => {
                if let Some(fp) = next.editor_a_fp.take() {
                    Self::run_page_update(&mut next, 0, Some(fp), same_content);
                }
            }
            WritebookAction::EditorBSubmitUpdate { same_content } => {
                if let Some(fp) = next.editor_b_fp.take() {
                    Self::run_page_update(&mut next, 0, Some(fp), same_content);
                }
            }
            WritebookAction::EditorASubmitTrash => {
                if let Some(fp) = next.editor_a_fp.take() {
                    self.run_trash(&mut next, 0, Some(fp));
                }
            }
            WritebookAction::EditorBSubmitTrash => {
                if let Some(fp) = next.editor_b_fp.take() {
                    self.run_trash(&mut next, 0, Some(fp));
                }
            }
            WritebookAction::UpdateSectionAttempt => {
                Self::run_page_update(&mut next, 2, None, false);
            }
            WritebookAction::CaptureAdjacentPair => {
                next.stale_move_neighbors = Some((1, 2));
            }
            WritebookAction::MoveLeaf3Between1And2 => {
                self.run_move(&mut next, 2, Some(1), Some(2));
            }
            WritebookAction::SubmitStaleMove => {
                if let Some((aid, bid)) = next.stale_move_neighbors.take() {
                    self.run_move(&mut next, 3, Some(aid), Some(bid));
                }
            }
            WritebookAction::TrashLeaf2Unconditional => {
                self.run_trash(&mut next, 1, None);
            }
            WritebookAction::RollbackPendingUpdate => {
                // Execute `apply` inside a scratch clone, then drop it (simulating tx rollback).
                let mut scratch = next.clone();
                let fp = scratch.leaves[0].fingerprint;
                Self::run_page_update(&mut scratch, 0, Some(fp), false);
                drop(scratch);
                next.rolled_back_tx_seen = true;
            }
        }

        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("active_leaf_scores_strictly_unique", |_, state| {
                let mut scores: Vec<u64> = state
                    .leaves
                    .iter()
                    .filter(|l| l.status == LeafStatus::Active)
                    .map(|l| l.score_bits)
                    .collect();
                let before = scores.len();
                scores.sort_unstable();
                scores.dedup();
                scores.len() == before
            }),
            Property::<Self>::always("active_leaf_scores_finite", |_, state| {
                state
                    .leaves
                    .iter()
                    .filter(|l| l.status == LeafStatus::Active)
                    .all(|l| l.score().is_finite())
            }),
            Property::<Self>::always("trashed_leaves_absent_from_search_index", |_, state| {
                state
                    .leaves
                    .iter()
                    .filter(|l| l.status == LeafStatus::Trashed)
                    .all(|l| !state.fts_index.iter().any(|e| e.leaf_id == l.id))
            }),
            Property::<Self>::always("active_leaves_synced_with_search_index", |_, state| {
                state
                    .leaves
                    .iter()
                    .filter(|l| l.status == LeafStatus::Active)
                    .all(|l| {
                        state.fts_index.iter().filter(|e| e.leaf_id == l.id).count() == 1
                            && state
                                .fts_index
                                .iter()
                                .any(|e| e.leaf_id == l.id && e.fingerprint == l.fingerprint)
                    })
            }),
            Property::<Self>::always("trashed_status_and_snapshots_are_terminal", |_, state| {
                state.leaves.iter().all(|l| {
                    !l.was_trashed
                        || (l.status == LeafStatus::Trashed
                            && l.trashed_fp == Some(l.fingerprint)
                            && l.trashed_edit_count == Some(l.edit_count))
                })
            }),
            Property::<Self>::always("edits_jobs_and_audits_match_real_mutations", |_, state| {
                let total_edits: u8 = state.leaves.iter().map(|l| l.edit_count).sum();
                let expected_edits = 4_u8
                    .saturating_add(state.real_updates)
                    .saturating_add(state.trashes);
                let expected_jobs = state.real_updates.saturating_add(state.trashes);
                total_edits == expected_edits
                    && state.activity_jobs == expected_jobs
                    && state.audit_entries == state.trashes
            }),
            Property::<Self>::always("no_unseen_edit_destroyed_by_stale_delete", |_, state| {
                !state.unseen_edit_destroyed_by_delete
            }),
            Property::<Self>::always("section_never_mutated_by_page_update", |_, state| {
                !state.section_mutated_by_page_update
            }),
            // Reachability witnesses (proves safety invariants are non-vacuous)
            Property::<Self>::sometimes("reaches_reordered_book", |_, state| {
                state.leaves[2].status == LeafStatus::Active
                    && (state.leaves[2].score() - 1.5).abs() < 1e-9
            }),
            Property::<Self>::sometimes("reaches_stale_move_conflict", |_, state| {
                state.stale_move_conflict_seen
            }),
            Property::<Self>::sometimes("reaches_stale_update_conflict", |_, state| {
                state.stale_update_conflict_seen
            }),
            Property::<Self>::sometimes("reaches_stale_delete_conflict", |_, state| {
                state.stale_delete_conflict_seen
            }),
            Property::<Self>::sometimes("reaches_noop_update_without_extra_edit", |_, state| {
                state.noop_update_seen
            }),
            Property::<Self>::sometimes("reaches_trashed_leaf", |_, state| {
                state.leaves[0].status == LeafStatus::Trashed
                    && state.leaves[1].status == LeafStatus::Trashed
            }),
            Property::<Self>::sometimes("reaches_rolled_back_tx_zero_side_effects", |_, state| {
                state.rolled_back_tx_seen
            }),
            Property::<Self>::sometimes("reaches_not_a_page_rejection", |_, state| {
                state.not_a_page_rejected
            }),
        ]
    }
}

/// Dedicated small-horizon liveness model verifying that a leaf lifecycle
/// settles cleanly to terminal `Trashed` with empty FTS5 without deadlocking.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct SettlingState {
    leaf: LeafSnapshot<u8>,
    fts_indexed: bool,
    edits_done: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum SettlingAction {
    EditOnce,
    TrashWithCurrentFp,
}

struct LeafLivenessModel;

impl Model for LeafLivenessModel {
    type State = SettlingState;
    type Action = SettlingAction;

    fn init_states(&self) -> Vec<Self::State> {
        let tr = apply(
            None,
            LeafCommand::Create {
                kind: LeafKind::Page,
                fingerprint: 1_u8,
            },
        )
        .expect("create succeeds");
        vec![SettlingState {
            leaf: tr.next,
            fts_indexed: tr.fts_sync == FtsSync::Insert,
            edits_done: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.leaf.status.is_terminal() {
            return;
        }
        if state.edits_done < 2 {
            actions.push(SettlingAction::EditOnce);
        }
        actions.push(SettlingAction::TrashWithCurrentFp);
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = *state;
        match action {
            SettlingAction::EditOnce => {
                let tr = apply(
                    Some(state.leaf),
                    LeafCommand::UpdatePage {
                        expected_fingerprint: Some(state.leaf.fingerprint),
                        new_fingerprint: state.leaf.fingerprint.saturating_add(1),
                    },
                )
                .ok()?;
                next.leaf = tr.next;
                next.fts_indexed = tr.fts_sync == FtsSync::Replace;
                next.edits_done = next.edits_done.saturating_add(1);
            }
            SettlingAction::TrashWithCurrentFp => {
                let tr = apply(
                    Some(state.leaf),
                    LeafCommand::Trash {
                        expected_fingerprint: Some(state.leaf.fingerprint),
                    },
                )
                .ok()?;
                next.leaf = tr.next;
                if tr.fts_sync == FtsSync::Delete {
                    next.fts_indexed = false;
                }
            }
        }
        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("fts_iff_active", |_, s| {
                s.fts_indexed == (s.leaf.status == LeafStatus::Active)
            }),
            Property::<Self>::eventually("leaf_settles_to_trashed_without_fts", |_, s| {
                s.leaf.status.is_terminal() && !s.fts_indexed
            }),
        ]
    }
}

#[test]
fn writebook_leaf_workflow_invariants_hold_exhaustively() {
    let start = Instant::now();
    let checker = WritebookWorkflowModel::production()
        .checker()
        .spawn_bfs()
        .join();
    let elapsed = start.elapsed();
    checker.assert_properties();
    let states = checker.unique_state_count();
    assert!(
        states >= 1_000,
        "expected substantial state-space coverage, got {states} states in {elapsed:?}"
    );
    assert!(
        elapsed.as_secs_f64() < 5.0,
        "expected fast bounded model check, took {elapsed:?} for {states} states"
    );
}

#[test]
fn writebook_leaf_lifecycle_liveness_holds() {
    let checker = LeafLivenessModel.checker().spawn_bfs().join();
    checker.assert_properties();
    assert!(checker.unique_state_count() >= 4);
}

#[test]
fn unguarded_delete_destroys_unseen_concurrent_edit_counterexample() {
    let checker = WritebookWorkflowModel::buggy_unguarded_delete()
        .checker()
        .spawn_bfs()
        .join();
    assert!(
        checker
            .discovery("no_unseen_edit_destroyed_by_stale_delete")
            .is_some(),
        "expected Stateright counterexample when trash_leaf ignores expected_fingerprint"
    );
}

#[test]
fn unvalidated_move_produces_score_collision_counterexample() {
    let checker = WritebookWorkflowModel::buggy_unvalidated_move()
        .checker()
        .spawn_bfs()
        .join();
    assert!(
        checker
            .discovery("active_leaf_scores_strictly_unique")
            .is_some(),
        "expected Stateright counterexample when move_leaf skips adjacency validation"
    );
}

// ---------------------------------------------------------------------------
// Live SQLite conformance tests
// ---------------------------------------------------------------------------

async fn setup_book_for_conformance(app: &slabs::test::TestApp) -> (String, String) {
    let setup = app
        .post_json(
            "/api/first_run",
            &json!({
                "account_name": "Conformance Press",
                "admin_name": "Ada",
                "admin_email": "ada@example.com",
                "password": "super-secret-password"
            }),
        )
        .await;
    assert_eq!(setup.status, StatusCode::CREATED);
    let cookie = setup.session_cookie().expect("admin cookie");

    let book: Value = app
        .post_json_with_cookie(
            "/api/books",
            &cookie,
            &json!({ "title": "Concurrency Handbook", "published": true }),
        )
        .await
        .json();
    let book_id = book["id"].as_str().expect("book id").to_string();
    (cookie, book_id)
}

async fn count_leaf_side_effects(
    app: &slabs::test::TestApp,
    leaf_id: &str,
) -> (String, String, i64, i64, i64, i64) {
    let (status, fp): (String, String) =
        sqlx::query_as("SELECT status, fingerprint FROM leaves WHERE id = ?")
            .bind(leaf_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .expect("leaf row");
    let (edit_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM edits WHERE leaf_id = ?")
        .bind(leaf_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .expect("edit count");
    let (fts_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM leaf_search_index WHERE leaf_id = ?")
            .bind(leaf_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .expect("fts count");
    let (audit_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_audit_log WHERE action = 'leaf.trashed' AND metadata_json LIKE ?",
    )
    .bind(format!("%{leaf_id}%"))
    .fetch_one(app.ctx.db.reader())
    .await
    .expect("audit count");
    let (job_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_jobs WHERE job_name = 'record_book_activity' AND payload_json LIKE ?",
    )
    .bind(format!("%{leaf_id}%"))
    .fetch_one(app.ctx.db.reader())
    .await
    .expect("job count");
    (status, fp, edit_count, fts_count, audit_count, job_count)
}

#[tokio::test]
async fn sqlite_conformance_matches_pure_transition_core_across_races_and_noops() {
    let app = writebook::test_app().await;
    let (cookie, book_id) = setup_book_for_conformance(&app).await;

    // 1. Create a page (Actor A and Actor B both observe fp1)
    let created = app
        .post_json_with_cookie(
            &format!("/api/books/{book_id}/pages"),
            &cookie,
            &json!({ "title": "Chapter 1", "body": "initial draft alpha" }),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let page: Value = created.json();
    let leaf_id = page["id"].as_str().unwrap().to_string();
    let fp1 = page["fingerprint"].as_str().unwrap().to_string();

    let model_create = apply(
        None,
        LeafCommand::Create {
            kind: LeafKind::Page,
            fingerprint: fp1.as_str(),
        },
    )
    .expect("model create");
    let mut model_snap = model_create.next;

    let (status, fp, edits, fts, audits, jobs) = count_leaf_side_effects(&app, &leaf_id).await;
    assert_eq!(status, model_snap.status.as_str());
    assert_eq!(fp, model_snap.fingerprint);
    assert_eq!((edits, fts, audits, jobs), (1, 1, 0, 1));

    // Create a section leaf too and confirm UpdatePage rejects it with 404 matching NotAPage
    let sec: Value = app
        .post_json_with_cookie(
            &format!("/api/books/{book_id}/sections"),
            &cookie,
            &json!({ "title": "Part I", "body": "divider" }),
        )
        .await
        .json();
    let sec_id = sec["id"].as_str().unwrap().to_string();
    let sec_fp = sec["fingerprint"].as_str().unwrap().to_string();
    assert_eq!(
        apply(
            Some(LeafSnapshot {
                kind: LeafKind::Section,
                status: LeafStatus::Active,
                fingerprint: sec_fp.as_str(),
            }),
            LeafCommand::UpdatePage {
                expected_fingerprint: None,
                new_fingerprint: "other",
            },
        ),
        Err(TransitionError::NotAPage)
    );
    let patch_sec = app
        .patch_json_with_cookie(
            &format!("/api/books/{book_id}/pages/{sec_id}"),
            &cookie,
            &json!({ "title": "Illegal Page Edit" }),
        )
        .await;
    assert_eq!(patch_sec.status, StatusCode::NOT_FOUND);

    // 2. No-op update with matching fp1 -> 200 OK, zero extra edits/jobs
    let model_noop = apply(
        Some(model_snap),
        LeafCommand::UpdatePage {
            expected_fingerprint: Some(fp1.as_str()),
            new_fingerprint: fp1.as_str(),
        },
    )
    .expect("model noop");
    assert!(!model_noop.mutated);

    let noop_res = app
        .patch_json_with_cookie(
            &format!("/api/books/{book_id}/pages/{leaf_id}"),
            &cookie,
            &json!({
                "title": "  Chapter 1  ",
                "body": "initial draft alpha",
                "expected_fingerprint": fp1
            }),
        )
        .await;
    assert_eq!(noop_res.status, StatusCode::OK);
    let (status, fp, edits, fts, audits, jobs) = count_leaf_side_effects(&app, &leaf_id).await;
    assert_eq!(status, "active");
    assert_eq!(fp, fp1);
    assert_eq!((edits, fts, audits, jobs), (1, 1, 0, 1));

    // 3. Actor A updates page (fp1 -> fp2)
    let update_a = app
        .patch_json_with_cookie(
            &format!("/api/books/{book_id}/pages/{leaf_id}"),
            &cookie,
            &json!({
                "title": "Chapter 1",
                "body": "revised draft beta",
                "expected_fingerprint": fp1
            }),
        )
        .await;
    assert_eq!(update_a.status, StatusCode::OK);
    let updated_page: Value = update_a.json();
    let fp2 = updated_page["fingerprint"].as_str().unwrap().to_string();
    assert_ne!(fp1, fp2);

    let model_upd = apply(
        Some(model_snap),
        LeafCommand::UpdatePage {
            expected_fingerprint: Some(fp1.as_str()),
            new_fingerprint: fp2.as_str(),
        },
    )
    .expect("model update");
    assert!(model_upd.mutated);
    model_snap = model_upd.next;

    let (status, fp, edits, fts, audits, jobs) = count_leaf_side_effects(&app, &leaf_id).await;
    assert_eq!(status, model_snap.status.as_str());
    assert_eq!(fp, model_snap.fingerprint);
    assert_eq!((edits, fts, audits, jobs), (2, 1, 0, 2));

    // Verify FTS5 reflects beta and no longer matches alpha
    let hit_beta: Value = app
        .get(&format!("/api/search?q=beta&book_id={book_id}"))
        .await
        .json();
    assert_eq!(hit_beta["results"].as_array().unwrap().len(), 1);
    let hit_alpha: Value = app
        .get(&format!("/api/search?q=alpha&book_id={book_id}"))
        .await
        .json();
    assert_eq!(hit_alpha["results"].as_array().unwrap().len(), 0);

    // 4. Stale Actor B tries PATCH with fp1 -> 409 Conflict, zero side effects
    assert_eq!(
        apply(
            Some(model_snap),
            LeafCommand::UpdatePage {
                expected_fingerprint: Some(fp1.as_str()),
                new_fingerprint: "fp3",
            },
        ),
        Err(TransitionError::FingerprintConflict)
    );
    let stale_patch = app
        .patch_json_with_cookie(
            &format!("/api/books/{book_id}/pages/{leaf_id}"),
            &cookie,
            &json!({ "body": "clobbered gamma", "expected_fingerprint": fp1 }),
        )
        .await;
    assert_eq!(stale_patch.status, StatusCode::CONFLICT);
    assert_eq!(
        count_leaf_side_effects(&app, &leaf_id).await,
        ("active".to_string(), fp2.clone(), 2, 1, 0, 2)
    );

    // 5. Stale Actor B tries DELETE with ?expected_fingerprint=fp1 AND If-Match: "fp1" -> 409 Conflict!
    assert_eq!(
        apply(
            Some(model_snap),
            LeafCommand::Trash {
                expected_fingerprint: Some(fp1.as_str()),
            },
        ),
        Err(TransitionError::FingerprintConflict)
    );
    let stale_del_q = app
        .delete_with_cookie(
            &format!("/api/books/{book_id}/leaves/{leaf_id}?expected_fingerprint={fp1}"),
            &cookie,
        )
        .await;
    assert_eq!(stale_del_q.status, StatusCode::CONFLICT);

    let stale_del_hdr = app
        .request(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/books/{book_id}/leaves/{leaf_id}"))
                .header(header::COOKIE, &cookie)
                .header(header::IF_MATCH, format!("\"{fp1}\""))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(stale_del_hdr.status, StatusCode::CONFLICT);
    assert_eq!(
        count_leaf_side_effects(&app, &leaf_id).await,
        ("active".to_string(), fp2.clone(), 2, 1, 0, 2)
    );

    // 6. Actor B reloads fp2 and trashes with If-Match: "fp2" -> 200 OK, FTS5 removed, audit & job recorded
    let model_trash = apply(
        Some(model_snap),
        LeafCommand::Trash {
            expected_fingerprint: Some(fp2.as_str()),
        },
    )
    .expect("model trash");
    model_snap = model_trash.next;

    let ok_del = app
        .request(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/books/{book_id}/leaves/{leaf_id}"))
                .header(header::COOKIE, &cookie)
                .header(header::IF_MATCH, format!("\"{fp2}\""))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(ok_del.status, StatusCode::OK);
    assert_eq!(
        count_leaf_side_effects(&app, &leaf_id).await,
        ("trashed".to_string(), fp2.clone(), 3, 0, 1, 3)
    );

    // Verify FTS5 has zero matches for trashed leaf
    let after_trash_search: Value = app
        .get(&format!("/api/search?q=beta&book_id={book_id}"))
        .await
        .json();
    assert_eq!(after_trash_search["results"].as_array().unwrap().len(), 0);

    // 7. Terminal state: PATCH, MOVE, and repeat DELETE all fail with 404 and zero side effects
    assert_eq!(
        apply(
            Some(model_snap),
            LeafCommand::UpdatePage {
                expected_fingerprint: None,
                new_fingerprint: "fp4",
            },
        ),
        Err(TransitionError::AlreadyTrashed)
    );
    assert_eq!(
        apply(Some(model_snap), LeafCommand::Move),
        Err(TransitionError::AlreadyTrashed)
    );
    assert_eq!(
        apply(
            Some(model_snap),
            LeafCommand::Trash {
                expected_fingerprint: None,
            },
        ),
        Err(TransitionError::AlreadyTrashed)
    );

    assert_eq!(
        app.patch_json_with_cookie(
            &format!("/api/books/{book_id}/pages/{leaf_id}"),
            &cookie,
            &json!({ "body": "resurrect" }),
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post_json_with_cookie(
            &format!("/api/books/{book_id}/leaves/moves"),
            &cookie,
            &json!({ "leaf_id": leaf_id }),
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.delete_with_cookie(&format!("/api/books/{book_id}/leaves/{leaf_id}"), &cookie)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        count_leaf_side_effects(&app, &leaf_id).await,
        ("trashed".to_string(), fp2, 3, 0, 1, 3)
    );

    // Verify edit snapshot actions are strictly monotonic: create -> update -> trash
    let actions: Vec<(String,)> =
        sqlx::query_as("SELECT action FROM edits WHERE leaf_id = ? ORDER BY rowid ASC")
            .bind(&leaf_id)
            .fetch_all(app.ctx.db.reader())
            .await
            .unwrap();
    let action_names: Vec<&str> = actions.iter().map(|(a,)| a.as_str()).collect();
    assert_eq!(action_names, vec!["create", "update", "trash"]);

    // 8. Drain record_book_activity jobs and verify cached book summary matches SQLite
    let drained = app.drain_jobs().await;
    assert!(drained >= 4);
    let summary: Value = app
        .ctx
        .cache
        .get_json(&format!("book:{book_id}:summary"))
        .await
        .unwrap()
        .expect("cached book summary");
    assert_eq!(summary["active_leaves"], 1); // only the section remains active
    assert_eq!(summary["total_edits"], 4); // 3 page edits + 1 section create
}

#[tokio::test]
async fn sqlite_conformance_rolled_back_tx_leaves_zero_side_effects() {
    let app = writebook::test_app().await;
    let (cookie, book_id) = setup_book_for_conformance(&app).await;

    let page: Value = app
        .post_json_with_cookie(
            &format!("/api/books/{book_id}/pages"),
            &cookie,
            &json!({ "title": "Atomic Chapter", "body": "original body" }),
        )
        .await
        .json();
    let leaf_id = page["id"].as_str().unwrap().to_string();
    let fp1 = page["fingerprint"].as_str().unwrap().to_string();

    let before = count_leaf_side_effects(&app, &leaf_id).await;

    // Open BEGIN IMMEDIATE, perform leaf update + edit + FTS + job enqueue, then roll back
    let mut tx = app.ctx.db.begin().await.unwrap();
    let now = app.ctx.clock.now_rfc3339();
    sqlx::query("UPDATE leaves SET body = 'uncommitted', fingerprint = 'fp_uncommitted', updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&leaf_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
         VALUES ('edt_rollback', ?, NULL, 'update', 'Atomic Chapter', 'uncommitted', ?)",
    )
    .bind(&leaf_id)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("DELETE FROM leaf_search_index WHERE leaf_id = ?")
        .bind(&leaf_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    app.ctx
        .jobs
        .enqueue_in_tx(
            &mut tx,
            "record_book_activity",
            json!({ "book_id": book_id, "leaf_id": leaf_id, "action": "page_updated" }),
        )
        .await
        .unwrap();
    tx.rollback().await.unwrap();

    let after = count_leaf_side_effects(&app, &leaf_id).await;
    assert_eq!(after, before);
    assert_eq!(after.1, fp1);
}
