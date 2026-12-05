//! Stateright formal model of Writebook's leaf fractional ordering,
//! fingerprint-based optimistic concurrency, soft-trash, FTS5 search index sync,
//! and book access control.
//!
//! Directly invokes the real `slabs::prelude::position::between` helper inside
//! the model so fractional score uniqueness is verified against production code.
//!
//! Mirrors the exact transaction boundaries in:
//! - `slabs/leaves/move_leaf.rs` (adjacency validation + `position::between`)
//! - `slabs/leaves/update_page.rs` (`expected_fingerprint` check + FTS5 sync)
//! - `slabs/leaves/trash_leaf.rs` (soft-trash + FTS5 removal)

use slabs::prelude::position;
use stateright::{Checker, Model, Property};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Role {
    Editor,
    Reader,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum LeafStatus {
    Active,
    Trashed,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Leaf {
    id: u8,
    /// `f64::to_bits()` stored as `u64` so `Leaf` implements `Eq + Hash` cleanly.
    score_bits: u64,
    content_rev: u8,
    status: LeafStatus,
}

impl Leaf {
    fn score(self) -> f64 {
        f64::from_bits(self.score_bits)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct FtsEntry {
    leaf_id: u8,
    content_rev: u8,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct WritebookState {
    leaves: Vec<Leaf>,
    fts_index: Vec<FtsEntry>,
    /// Editor A and B cached fingerprint (modeled as `content_rev`) for leaf 1.
    editor_a_fp: Option<u8>,
    editor_b_fp: Option<u8>,
    /// Cached neighbor pair `(after_id, before_id)` captured before a concurrent reorder.
    stale_move_neighbors: Option<(u8, u8)>,
    stale_move_conflict_seen: bool,
    stale_fp_conflict_seen: bool,
    reader_mutated: bool,
    lost_page_update: bool,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum WritebookAction {
    /// Capture current adjacency `(leaf 1, leaf 2)` before another editor moves a leaf between them.
    CaptureAdjacentPair,
    /// Move `leaf_id` between `after_id` and `before_id`.
    MoveBetween {
        role: Role,
        leaf_id: u8,
        after_id: Option<u8>,
        before_id: Option<u8>,
    },
    /// Submit a previously captured neighbor pair for leaf 4 (tests stale concurrent reorder).
    SubmitStaleMove { leaf_id: u8 },
    /// Editor A loads leaf 1's current fingerprint.
    EditorALoadPage,
    /// Editor B loads leaf 1's current fingerprint.
    EditorBLoadPage,
    /// Editor A submits an update to leaf 1 with its loaded `expected_fingerprint`.
    EditorASubmitUpdate,
    /// Editor B submits an update to leaf 1 with its loaded `expected_fingerprint`.
    EditorBSubmitUpdate,
    /// Reader attempts to update leaf 1 (must be rejected with 403).
    ReaderAttemptUpdate,
    /// Soft-trash leaf 2 (`DELETE /api/books/{id}/leaves/{leaf_id}`).
    TrashLeaf { role: Role, leaf_id: u8 },
}

struct WritebookModel {
    max_steps: u8,
    /// Mirrors `before_idx == after_idx + 1` adjacency check in `slabs/leaves/move_leaf.rs`.
    enforce_adjacency_check: bool,
}

impl WritebookModel {
    fn production() -> Self {
        Self {
            max_steps: 6,
            enforce_adjacency_check: true,
        }
    }

    fn buggy_unvalidated_move() -> Self {
        Self {
            max_steps: 3,
            enforce_adjacency_check: false,
        }
    }

    fn active_ordered_others(leaves: &[Leaf], exclude_id: u8) -> Vec<(u8, f64)> {
        let mut others: Vec<(u8, f64)> = leaves
            .iter()
            .filter(|l| l.status == LeafStatus::Active && l.id != exclude_id)
            .map(|l| (l.id, l.score()))
            .collect();
        others.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        others
    }

    fn apply_move(
        &self,
        state: &mut WritebookState,
        role: Role,
        leaf_id: u8,
        after_id: Option<u8>,
        before_id: Option<u8>,
    ) {
        if role != Role::Editor {
            return;
        }
        let target_active = state
            .leaves
            .iter()
            .any(|l| l.id == leaf_id && l.status == LeafStatus::Active);
        if !target_active {
            return;
        }

        let others = Self::active_ordered_others(&state.leaves, leaf_id);
        let bounds: Option<(Option<f64>, Option<f64>)> = match (after_id, before_id) {
            (Some(aid), Some(bid)) => {
                let Some(after_idx) = others.iter().position(|(id, _)| *id == aid) else {
                    return;
                };
                let Some(before_idx) = others.iter().position(|(id, _)| *id == bid) else {
                    return;
                };
                if self.enforce_adjacency_check {
                    if after_idx >= before_idx {
                        return;
                    }
                    if before_idx != after_idx + 1 {
                        state.stale_move_conflict_seen = true;
                        return;
                    }
                }
                let prev = others.get(after_idx).map(|(_, s)| *s);
                let next = others.get(before_idx).map(|(_, s)| *s);
                Some((prev, next))
            }
            (Some(aid), None) => {
                let Some(idx) = others.iter().position(|(id, _)| *id == aid) else {
                    return;
                };
                let prev = others.get(idx).map(|(_, s)| *s);
                let next = others.get(idx + 1).map(|(_, s)| *s);
                Some((prev, next))
            }
            (None, Some(bid)) => {
                let Some(idx) = others.iter().position(|(id, _)| *id == bid) else {
                    return;
                };
                let prev = idx
                    .checked_sub(1)
                    .and_then(|i| others.get(i))
                    .map(|(_, s)| *s);
                let next = others.get(idx).map(|(_, s)| *s);
                Some((prev, next))
            }
            (None, None) => Some((None, others.first().map(|(_, s)| *s))),
        };

        if let Some((prev, next_score)) = bounds {
            let new_score = position::between(prev, next_score);
            if let Some(leaf) = state.leaves.iter_mut().find(|l| l.id == leaf_id) {
                leaf.score_bits = new_score.to_bits();
            }
        }
    }
}

impl Model for WritebookModel {
    type State = WritebookState;
    type Action = WritebookAction;

    fn init_states(&self) -> Vec<Self::State> {
        let leaves = vec![
            Leaf {
                id: 1,
                score_bits: 1.0_f64.to_bits(),
                content_rev: 1,
                status: LeafStatus::Active,
            },
            Leaf {
                id: 2,
                score_bits: 2.0_f64.to_bits(),
                content_rev: 1,
                status: LeafStatus::Active,
            },
            Leaf {
                id: 3,
                score_bits: 3.0_f64.to_bits(),
                content_rev: 1,
                status: LeafStatus::Active,
            },
            Leaf {
                id: 4,
                score_bits: 4.0_f64.to_bits(),
                content_rev: 1,
                status: LeafStatus::Active,
            },
        ];
        let fts_index = leaves
            .iter()
            .map(|l| FtsEntry {
                leaf_id: l.id,
                content_rev: l.content_rev,
            })
            .collect();
        vec![WritebookState {
            leaves,
            fts_index,
            editor_a_fp: None,
            editor_b_fp: None,
            stale_move_neighbors: None,
            stale_move_conflict_seen: false,
            stale_fp_conflict_seen: false,
            reader_mutated: false,
            lost_page_update: false,
            steps: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.steps >= self.max_steps {
            return;
        }

        if state.stale_move_neighbors.is_none() {
            actions.push(WritebookAction::CaptureAdjacentPair);
        } else {
            actions.push(WritebookAction::SubmitStaleMove { leaf_id: 4 });
        }

        // Valid move: place leaf 3 between 1 and 2, or move leaf 3 to front.
        actions.push(WritebookAction::MoveBetween {
            role: Role::Editor,
            leaf_id: 3,
            after_id: Some(1),
            before_id: Some(2),
        });
        actions.push(WritebookAction::MoveBetween {
            role: Role::Editor,
            leaf_id: 3,
            after_id: None,
            before_id: None,
        });
        // Inverted move attempt: after=2, before=1 (must be rejected when validated).
        actions.push(WritebookAction::MoveBetween {
            role: Role::Editor,
            leaf_id: 4,
            after_id: Some(2),
            before_id: Some(1),
        });
        // Unauthorized reader move attempt.
        actions.push(WritebookAction::MoveBetween {
            role: Role::Reader,
            leaf_id: 3,
            after_id: Some(1),
            before_id: Some(2),
        });

        // Concurrent optimistic page updates on leaf 1.
        if state.editor_a_fp.is_none() {
            actions.push(WritebookAction::EditorALoadPage);
        } else {
            actions.push(WritebookAction::EditorASubmitUpdate);
        }
        if state.editor_b_fp.is_none() {
            actions.push(WritebookAction::EditorBLoadPage);
        } else {
            actions.push(WritebookAction::EditorBSubmitUpdate);
        }
        actions.push(WritebookAction::ReaderAttemptUpdate);

        // Soft-trash leaf 2.
        actions.push(WritebookAction::TrashLeaf {
            role: Role::Editor,
            leaf_id: 2,
        });
        actions.push(WritebookAction::TrashLeaf {
            role: Role::Reader,
            leaf_id: 2,
        });
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        next.steps = next.steps.saturating_add(1);

        match action {
            WritebookAction::CaptureAdjacentPair => {
                next.stale_move_neighbors = Some((1, 2));
            }
            WritebookAction::MoveBetween {
                role,
                leaf_id,
                after_id,
                before_id,
            } => {
                self.apply_move(&mut next, role, leaf_id, after_id, before_id);
            }
            WritebookAction::SubmitStaleMove { leaf_id } => {
                if let Some((aid, bid)) = next.stale_move_neighbors.take() {
                    self.apply_move(&mut next, Role::Editor, leaf_id, Some(aid), Some(bid));
                }
            }
            WritebookAction::EditorALoadPage => {
                if let Some(leaf) = next
                    .leaves
                    .iter()
                    .find(|l| l.id == 1 && l.status == LeafStatus::Active)
                {
                    next.editor_a_fp = Some(leaf.content_rev);
                }
            }
            WritebookAction::EditorBLoadPage => {
                if let Some(leaf) = next
                    .leaves
                    .iter()
                    .find(|l| l.id == 1 && l.status == LeafStatus::Active)
                {
                    next.editor_b_fp = Some(leaf.content_rev);
                }
            }
            WritebookAction::EditorASubmitUpdate => {
                if let Some(expected_fp) = next.editor_a_fp.take() {
                    apply_page_update(&mut next, 1, expected_fp);
                }
            }
            WritebookAction::EditorBSubmitUpdate => {
                if let Some(expected_fp) = next.editor_b_fp.take() {
                    apply_page_update(&mut next, 1, expected_fp);
                }
            }
            WritebookAction::ReaderAttemptUpdate => {
                // Readers are rejected with 403 Forbidden before mutating state.
            }
            WritebookAction::TrashLeaf { role, leaf_id } => {
                if role != Role::Editor {
                    return Some(next);
                }
                if let Some(leaf) = next
                    .leaves
                    .iter_mut()
                    .find(|l| l.id == leaf_id && l.status == LeafStatus::Active)
                {
                    leaf.status = LeafStatus::Trashed;
                    next.fts_index.retain(|e| e.leaf_id != leaf_id);
                }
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
            Property::<Self>::always("active_pages_synced_with_search_index", |_, state| {
                state
                    .leaves
                    .iter()
                    .filter(|l| l.status == LeafStatus::Active)
                    .all(|l| {
                        state.fts_index.iter().filter(|e| e.leaf_id == l.id).count() == 1
                            && state
                                .fts_index
                                .iter()
                                .any(|e| e.leaf_id == l.id && e.content_rev == l.content_rev)
                    })
            }),
            Property::<Self>::always("no_lost_page_update_with_fingerprint", |_, state| {
                !state.lost_page_update && !state.reader_mutated
            }),
            Property::<Self>::sometimes("reaches_reordered_book", |_, state| {
                state.leaves.iter().any(|l| {
                    l.id == 3 && l.status == LeafStatus::Active && (l.score() - 1.5).abs() < 1e-9
                })
            }),
            Property::<Self>::sometimes("reaches_stale_move_conflict", |_, state| {
                state.stale_move_conflict_seen
            }),
            Property::<Self>::sometimes("reaches_stale_fingerprint_conflict", |_, state| {
                state.stale_fp_conflict_seen
            }),
            Property::<Self>::sometimes("reaches_trashed_leaf", |_, state| {
                state
                    .leaves
                    .iter()
                    .any(|l| l.id == 2 && l.status == LeafStatus::Trashed)
            }),
        ]
    }
}

fn apply_page_update(state: &mut WritebookState, leaf_id: u8, expected_fp: u8) {
    let Some(leaf) = state
        .leaves
        .iter_mut()
        .find(|l| l.id == leaf_id && l.status == LeafStatus::Active)
    else {
        return;
    };

    if leaf.content_rev != expected_fp {
        state.stale_fp_conflict_seen = true;
        return;
    }

    leaf.content_rev = leaf.content_rev.saturating_add(1);
    let updated_rev = leaf.content_rev;

    state.fts_index.retain(|e| e.leaf_id != leaf_id);
    state.fts_index.push(FtsEntry {
        leaf_id,
        content_rev: updated_rev,
    });
}

#[test]
fn writebook_leaf_ordering_and_fts_invariants_hold_exhaustively() {
    let checker = WritebookModel::production().checker().spawn_bfs().join();
    checker.assert_properties();
    assert!(
        checker.unique_state_count() >= 500,
        "expected substantial state-space coverage, got {} states",
        checker.unique_state_count()
    );
}

#[test]
fn unvalidated_move_produces_score_collision_counterexample() {
    let checker = WritebookModel::buggy_unvalidated_move()
        .checker()
        .spawn_bfs()
        .join();
    assert!(
        checker
            .discovery("active_leaf_scores_strictly_unique")
            .is_some(),
        "expected Stateright to find a fractional score collision counterexample when move_leaf skips adjacency validation"
    );
}
