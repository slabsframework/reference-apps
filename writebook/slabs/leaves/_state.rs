//! Pure transition core for Writebook's leaf lifecycle and fractional ordering.
//!
//! Shared by `slabs/leaves/*.rs` and the Stateright formal model
//! (`tests/formal_leaf_ordering.rs`) so production handlers and the model
//! execute the exact same transition logic with zero spec drift.

use axum::http::{header, HeaderMap};
use slabs::prelude::{position, SlabError};

/// Leaf content type stored in `leaves.kind`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LeafKind {
    Page,
    Section,
    Picture,
}

impl LeafKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Section => "section",
            Self::Picture => "picture",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, TransitionError> {
        match raw {
            "page" => Ok(Self::Page),
            "section" => Ok(Self::Section),
            "picture" => Ok(Self::Picture),
            _ => Err(TransitionError::UnknownKind),
        }
    }
}

/// Leaf lifecycle status stored in `leaves.status`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LeafStatus {
    Active,
    Trashed,
}

impl LeafStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Trashed => "trashed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, TransitionError> {
        match raw {
            "active" => Ok(Self::Active),
            "trashed" => Ok(Self::Trashed),
            _ => Err(TransitionError::UnknownStatus),
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Trashed)
    }
}

/// Revision snapshot action stored in `edits.action`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EditAction {
    Create,
    Update,
    Trash,
}

impl EditAction {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Trash => "trash",
        }
    }
}

/// Required synchronization action on `leaf_search_index` (FTS5).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FtsSync {
    None,
    Insert,
    Replace,
    Delete,
}

/// Activity action emitted to the `record_book_activity` background job.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActivityAction {
    PageCreated,
    SectionCreated,
    PictureCreated,
    PageUpdated,
    LeafTrashed,
}

impl ActivityAction {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PageCreated => "page_created",
            Self::SectionCreated => "section_created",
            Self::PictureCreated => "picture_created",
            Self::PageUpdated => "page_updated",
            Self::LeafTrashed => "leaf_trashed",
        }
    }
}

/// Persisted leaf fields governing lifecycle transitions and optimistic locking.
///
/// Production slabs pass `F = &str` (SHA-256 content fingerprint); the bounded
/// Stateright model passes `F = u8` so `Model::State` stays `Copy` and compact.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LeafSnapshot<F> {
    pub kind: LeafKind,
    pub status: LeafStatus,
    pub fingerprint: F,
}

/// Domain command applied to a leaf record inside a `BEGIN IMMEDIATE` transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LeafCommand<F> {
    Create {
        kind: LeafKind,
        fingerprint: F,
    },
    UpdatePage {
        expected_fingerprint: Option<F>,
        new_fingerprint: F,
    },
    Move,
    Trash {
        expected_fingerprint: Option<F>,
    },
}

/// Output of a valid leaf transition, including all transactional side effects.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Transition<F> {
    pub next: LeafSnapshot<F>,
    pub mutated: bool,
    pub edit_action: Option<EditAction>,
    pub fts_sync: FtsSync,
    pub record_audit: bool,
    pub activity_action: Option<ActivityAction>,
}

/// Pure domain rejection returned by [`apply`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TransitionError {
    AlreadyExists,
    NotFound,
    AlreadyTrashed,
    NotAPage,
    FingerprintConflict,
    UnknownKind,
    UnknownStatus,
}

/// Pure transition function executed identically by production slabs and Stateright.
pub fn apply<F: Copy + Eq>(
    current: Option<LeafSnapshot<F>>,
    cmd: LeafCommand<F>,
) -> Result<Transition<F>, TransitionError> {
    match (current, cmd) {
        (None, LeafCommand::Create { kind, fingerprint }) => Ok(Transition {
            next: LeafSnapshot {
                kind,
                status: LeafStatus::Active,
                fingerprint,
            },
            mutated: true,
            edit_action: Some(EditAction::Create),
            fts_sync: FtsSync::Insert,
            record_audit: false,
            activity_action: Some(match kind {
                LeafKind::Page => ActivityAction::PageCreated,
                LeafKind::Section => ActivityAction::SectionCreated,
                LeafKind::Picture => ActivityAction::PictureCreated,
            }),
        }),
        (Some(_), LeafCommand::Create { .. }) => Err(TransitionError::AlreadyExists),
        (None, LeafCommand::UpdatePage { .. } | LeafCommand::Move | LeafCommand::Trash { .. }) => {
            Err(TransitionError::NotFound)
        }
        (
            Some(cur),
            LeafCommand::UpdatePage {
                expected_fingerprint,
                new_fingerprint,
            },
        ) => {
            if cur.kind != LeafKind::Page {
                return Err(TransitionError::NotAPage);
            }
            if cur.status != LeafStatus::Active {
                return Err(TransitionError::AlreadyTrashed);
            }
            if let Some(expected) = expected_fingerprint {
                if expected != cur.fingerprint {
                    return Err(TransitionError::FingerprintConflict);
                }
            }
            if new_fingerprint == cur.fingerprint {
                return Ok(Transition {
                    next: cur,
                    mutated: false,
                    edit_action: None,
                    fts_sync: FtsSync::None,
                    record_audit: false,
                    activity_action: None,
                });
            }
            Ok(Transition {
                next: LeafSnapshot {
                    kind: cur.kind,
                    status: cur.status,
                    fingerprint: new_fingerprint,
                },
                mutated: true,
                edit_action: Some(EditAction::Update),
                fts_sync: FtsSync::Replace,
                record_audit: false,
                activity_action: Some(ActivityAction::PageUpdated),
            })
        }
        (Some(cur), LeafCommand::Move) => {
            if cur.status != LeafStatus::Active {
                return Err(TransitionError::AlreadyTrashed);
            }
            Ok(Transition {
                next: cur,
                mutated: true,
                edit_action: None,
                fts_sync: FtsSync::None,
                record_audit: false,
                activity_action: None,
            })
        }
        (
            Some(cur),
            LeafCommand::Trash {
                expected_fingerprint,
            },
        ) => {
            if cur.status != LeafStatus::Active {
                return Err(TransitionError::AlreadyTrashed);
            }
            if let Some(expected) = expected_fingerprint {
                if expected != cur.fingerprint {
                    return Err(TransitionError::FingerprintConflict);
                }
            }
            Ok(Transition {
                next: LeafSnapshot {
                    kind: cur.kind,
                    status: LeafStatus::Trashed,
                    fingerprint: cur.fingerprint,
                },
                mutated: true,
                edit_action: Some(EditAction::Trash),
                fts_sync: FtsSync::Delete,
                record_audit: true,
                activity_action: Some(ActivityAction::LeafTrashed),
            })
        }
    }
}

/// Output of [`plan_move`]: either an O(1) fractional score update or a full
/// active-leaf rebalance when IEEE-754 midpoint precision is exhausted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MovePlan {
    SingleScore { score: f64 },
    Rebalance { insert_idx: usize },
}

/// Pure rejection returned by [`plan_move`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MoveError {
    SelfReference,
    AfterNotFound,
    BeforeNotFound,
    InvertedNeighbors,
    StaleNeighbors,
}

/// Plan a fractional leaf move against all other active leaves ordered by
/// `(position_score ASC, id ASC)`.
pub fn plan_move<T: Eq>(
    target_id: &T,
    others: &[(T, f64)],
    after_id: Option<&T>,
    before_id: Option<&T>,
) -> Result<MovePlan, MoveError> {
    if after_id.is_some_and(|id| id == target_id) || before_id.is_some_and(|id| id == target_id) {
        return Err(MoveError::SelfReference);
    }

    let (insert_idx, prev_score, next_score) = match (after_id, before_id) {
        (Some(aid), Some(bid)) => {
            let after_idx = others
                .iter()
                .position(|(id, _)| id == aid)
                .ok_or(MoveError::AfterNotFound)?;
            let before_idx = others
                .iter()
                .position(|(id, _)| id == bid)
                .ok_or(MoveError::BeforeNotFound)?;
            if after_idx >= before_idx {
                return Err(MoveError::InvertedNeighbors);
            }
            if before_idx != after_idx + 1 {
                return Err(MoveError::StaleNeighbors);
            }
            let prev = others.get(after_idx).map(|(_, s)| *s);
            let next = others.get(before_idx).map(|(_, s)| *s);
            (before_idx, prev, next)
        }
        (Some(aid), None) => {
            let idx = others
                .iter()
                .position(|(id, _)| id == aid)
                .ok_or(MoveError::AfterNotFound)?;
            let prev = others.get(idx).map(|(_, s)| *s);
            let next = others.get(idx + 1).map(|(_, s)| *s);
            (idx + 1, prev, next)
        }
        (None, Some(bid)) => {
            let idx = others
                .iter()
                .position(|(id, _)| id == bid)
                .ok_or(MoveError::BeforeNotFound)?;
            let prev = idx
                .checked_sub(1)
                .and_then(|i| others.get(i))
                .map(|(_, s)| *s);
            let next = others.get(idx).map(|(_, s)| *s);
            (idx, prev, next)
        }
        (None, None) => {
            let next = others.first().map(|(_, s)| *s);
            (0, None, next)
        }
    };

    let candidate = position::between(prev_score, next_score);
    let strictly_after_prev = prev_score.is_none_or(|p| candidate > p);
    let strictly_before_next = next_score.is_none_or(|n| candidate < n);
    if candidate.is_finite() && strictly_after_prev && strictly_before_next {
        Ok(MovePlan::SingleScore { score: candidate })
    } else {
        Ok(MovePlan::Rebalance { insert_idx })
    }
}

/// Resolve an optional optimistic concurrency fingerprint from an explicit
/// request parameter (`expected_fingerprint`) and/or the HTTP `If-Match` header.
///
/// - `If-Match: *` acts as an unconditional wildcard.
/// - Weak (`W/"..."`) and strong (`"..."`) ETag quotes are stripped.
/// - If both sources are supplied and disagree, returns `409 Conflict`.
pub fn resolve_expected_fingerprint(
    explicit: Option<&str>,
    headers: &HeaderMap,
) -> Result<Option<String>, SlabError> {
    let header_fp = headers
        .get(header::IF_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "*")
        .map(|raw| {
            let unweak = raw.strip_prefix("W/").unwrap_or(raw).trim();
            unweak
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(unweak)
                .trim()
                .to_string()
        });

    match (explicit, header_fp) {
        (Some(exp), Some(hdr)) if exp != hdr => Err(SlabError::conflict(
            "expected_fingerprint and If-Match header disagree",
        )),
        (Some(exp), _) => Ok(Some(exp.to_string())),
        (None, Some(hdr)) => Ok(Some(hdr)),
        (None, None) => Ok(None),
    }
}
