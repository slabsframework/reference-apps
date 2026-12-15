//! Pure card lifecycle state machine and shared transactional SQLite executor.
//!
//! Shared across API slabs (`slabs/cards/{close,postpone,reopen,triage}_card.rs`),
//! HTMX form twins (`slabs/web/{close,postpone,reopen,triage}_card_form.rs`),
//! the hourly entropy job (`jobs/auto_postpone_stale_cards.rs`), and the
//! Stateright formal model (`tests/formal_card_lifecycle.rs`) so production
//! handlers and formal checks execute the exact same transition function.

use serde_json::json;
use slabs::prelude::*;

/// Abstract column position used by the pure transition core:
/// `Triage` represents `cards.column_id IS NULL` ("Maybe?"), while `Column(n)`
/// represents an assigned board column mapped to a compact `u8` tag.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ColumnRef {
    Triage,
    Column(u8),
}

/// Pure snapshot of a card's lifecycle flags inside a `BEGIN IMMEDIATE` transaction.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CardSnapshot {
    pub published: bool,
    pub is_closed: bool,
    pub is_not_now: bool,
    pub column: ColumnRef,
}

/// Lifecycle transition commands issued by API slabs, HTMX form slabs, and the entropy job.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CardCommand {
    /// Close a card (`POST /api/cards/{id}/closure` and `POST /web/cards/{id}/closure`).
    Close,
    /// Remove a closure only (`DELETE /api/cards/{id}/closure`).
    ReopenClosure,
    /// Reopen a closed or postponed card (`POST /web/cards/{id}/reopen`).
    Reopen,
    /// Move a card to Not Now (`POST /api/cards/{id}/not-now` and `POST /web/cards/{id}/not-now`).
    Postpone,
    /// Move a card into a column or back to Triage (`POST /api/cards/{id}/triage` and `POST /web/cards/{id}/triage`).
    Triage {
        target: ColumnRef,
        belongs_to_board: bool,
    },
    /// Hourly entropy sweep (`jobs/auto_postpone_stale_cards.rs`).
    AutoPostpone { is_stale: bool },
}

/// Domain event and webhook action emitted by a state transition.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CardEventAction {
    CardClosed,
    CardReopened,
    CardPostponed,
    CardAutoPostponed,
    CardTriaged,
    CardSentBackToTriage,
}

impl CardEventAction {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CardClosed => "card_closed",
            Self::CardReopened => "card_reopened",
            Self::CardPostponed => "card_postponed",
            Self::CardAutoPostponed => "card_auto_postponed",
            Self::CardTriaged => "card_triaged",
            Self::CardSentBackToTriage => "card_sent_back_to_triage",
        }
    }
}

/// Mutation to apply to `closures` or `card_not_nows`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TableMutation {
    Keep,
    Insert,
    Delete,
}

/// Deterministic output of [`apply`] describing the next state and transactional side effects.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Transition {
    pub next: CardSnapshot,
    pub changed: bool,
    pub closure_op: TableMutation,
    pub not_now_op: TableMutation,
    pub update_column: bool,
    pub touch_last_active: bool,
    pub event: Option<CardEventAction>,
    pub emit_system_comment: bool,
}

/// Domain rejection returned by [`apply`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TransitionError {
    ForeignColumn,
    NotEligibleForAutoPostpone,
}

impl Transition {
    #[must_use]
    const fn noop(current: CardSnapshot) -> Self {
        Self {
            next: current,
            changed: false,
            closure_op: TableMutation::Keep,
            not_now_op: TableMutation::Keep,
            update_column: false,
            touch_last_active: false,
            event: None,
            emit_system_comment: false,
        }
    }
}

/// Map concrete `Option<&str>` column IDs to compact [`ColumnRef`] equality tags.
#[must_use]
pub fn column_refs(current: Option<&str>, target: Option<&str>) -> (ColumnRef, ColumnRef) {
    let current_ref = if current.is_some() {
        ColumnRef::Column(1)
    } else {
        ColumnRef::Triage
    };
    let target_ref = match (current, target) {
        (_, None) => ColumnRef::Triage,
        (Some(cur), Some(tgt)) if cur == tgt => ColumnRef::Column(1),
        (None, Some(_)) => ColumnRef::Column(1),
        (Some(_), Some(_)) => ColumnRef::Column(2),
    };
    (current_ref, target_ref)
}

/// Pure card lifecycle transition core.
///
/// Enforces:
/// - `closures` and `card_not_nows` are mutually exclusive.
/// - `Not Now` always clears `column_id` back to `Triage`.
/// - `Triage` rejects foreign-board columns and is idempotent when the card is
///   already open in the requested column.
/// - `Close`, `Postpone`, `Reopen`, and `ReopenClosure` are idempotent and emit
///   at most one event/webhook per actual state change.
/// - `AutoPostpone` only accepts stale, published, open, non-postponed cards.
pub fn apply(current: CardSnapshot, cmd: CardCommand) -> Result<Transition, TransitionError> {
    match cmd {
        CardCommand::Close => {
            if current.is_closed && !current.is_not_now {
                return Ok(Transition::noop(current));
            }
            let was_closed = current.is_closed;
            Ok(Transition {
                next: CardSnapshot {
                    published: current.published,
                    is_closed: true,
                    is_not_now: false,
                    column: current.column,
                },
                changed: true,
                closure_op: if was_closed {
                    TableMutation::Keep
                } else {
                    TableMutation::Insert
                },
                not_now_op: if current.is_not_now {
                    TableMutation::Delete
                } else {
                    TableMutation::Keep
                },
                update_column: false,
                touch_last_active: !was_closed,
                event: if was_closed {
                    None
                } else {
                    Some(CardEventAction::CardClosed)
                },
                emit_system_comment: false,
            })
        }
        CardCommand::ReopenClosure => {
            if !current.is_closed {
                return Ok(Transition::noop(current));
            }
            Ok(Transition {
                next: CardSnapshot {
                    published: current.published,
                    is_closed: false,
                    is_not_now: current.is_not_now,
                    column: current.column,
                },
                changed: true,
                closure_op: TableMutation::Delete,
                not_now_op: TableMutation::Keep,
                update_column: false,
                touch_last_active: true,
                event: Some(CardEventAction::CardReopened),
                emit_system_comment: false,
            })
        }
        CardCommand::Reopen => {
            if !current.is_closed && !current.is_not_now {
                return Ok(Transition::noop(current));
            }
            Ok(Transition {
                next: CardSnapshot {
                    published: current.published,
                    is_closed: false,
                    is_not_now: false,
                    column: current.column,
                },
                changed: true,
                closure_op: if current.is_closed {
                    TableMutation::Delete
                } else {
                    TableMutation::Keep
                },
                not_now_op: if current.is_not_now {
                    TableMutation::Delete
                } else {
                    TableMutation::Keep
                },
                update_column: false,
                touch_last_active: true,
                event: Some(CardEventAction::CardReopened),
                emit_system_comment: false,
            })
        }
        CardCommand::Postpone => {
            if current.is_not_now && !current.is_closed && current.column == ColumnRef::Triage {
                return Ok(Transition::noop(current));
            }
            let was_not_now = current.is_not_now;
            Ok(Transition {
                next: CardSnapshot {
                    published: current.published,
                    is_closed: false,
                    is_not_now: true,
                    column: ColumnRef::Triage,
                },
                changed: true,
                closure_op: if current.is_closed {
                    TableMutation::Delete
                } else {
                    TableMutation::Keep
                },
                not_now_op: if was_not_now {
                    TableMutation::Keep
                } else {
                    TableMutation::Insert
                },
                update_column: true,
                touch_last_active: !was_not_now,
                event: if was_not_now {
                    None
                } else {
                    Some(CardEventAction::CardPostponed)
                },
                emit_system_comment: false,
            })
        }
        CardCommand::Triage {
            target,
            belongs_to_board,
        } => {
            if target != ColumnRef::Triage && !belongs_to_board {
                return Err(TransitionError::ForeignColumn);
            }
            if !current.is_closed && !current.is_not_now && current.column == target {
                return Ok(Transition::noop(current));
            }
            let event_action = if target == ColumnRef::Triage {
                CardEventAction::CardSentBackToTriage
            } else {
                CardEventAction::CardTriaged
            };
            Ok(Transition {
                next: CardSnapshot {
                    published: current.published,
                    is_closed: false,
                    is_not_now: false,
                    column: target,
                },
                changed: true,
                closure_op: if current.is_closed {
                    TableMutation::Delete
                } else {
                    TableMutation::Keep
                },
                not_now_op: if current.is_not_now {
                    TableMutation::Delete
                } else {
                    TableMutation::Keep
                },
                update_column: true,
                touch_last_active: true,
                event: Some(event_action),
                emit_system_comment: true,
            })
        }
        CardCommand::AutoPostpone { is_stale } => {
            if !current.published || current.is_closed || current.is_not_now || !is_stale {
                return Err(TransitionError::NotEligibleForAutoPostpone);
            }
            Ok(Transition {
                next: CardSnapshot {
                    published: current.published,
                    is_closed: false,
                    is_not_now: true,
                    column: ColumnRef::Triage,
                },
                changed: true,
                closure_op: TableMutation::Keep,
                not_now_op: TableMutation::Insert,
                update_column: true,
                touch_last_active: false,
                event: Some(CardEventAction::CardAutoPostponed),
                emit_system_comment: false,
            })
        }
    }
}

/// Current persisted card fields loaded inside a `BEGIN IMMEDIATE` transaction.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CardRow {
    pub id: String,
    pub account_id: String,
    pub board_id: String,
    pub number: i64,
    pub title: String,
    pub status: String,
    pub column_id: Option<String>,
    pub is_closed: bool,
    pub is_not_now: bool,
}

impl CardRow {
    #[must_use]
    pub fn snapshot(&self) -> CardSnapshot {
        let column = if self.column_id.is_some() {
            ColumnRef::Column(1)
        } else {
            ColumnRef::Triage
        };
        self.snapshot_with_column(column)
    }

    #[must_use]
    pub fn snapshot_with_column(&self, column: ColumnRef) -> CardSnapshot {
        CardSnapshot {
            published: self.status == "published",
            is_closed: self.is_closed,
            is_not_now: self.is_not_now,
            column,
        }
    }
}

/// Load a card and its lifecycle flags inside `tx`, enforcing tenant and board access.
pub async fn load_accessible_card_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: &str,
    card_id: &str,
) -> SlabResult<Option<CardRow>> {
    let row: Option<CardRow> = sqlx::query_as(
        "SELECT c.id, c.account_id, c.board_id, c.number, c.title, c.status, c.column_id,
                (cl.id IS NOT NULL) AS is_closed,
                (nn.id IS NOT NULL) AS is_not_now
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(user_id)
    .bind(card_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row)
}

/// Contextual parameters for persisting a [`Transition`] inside a SQLite transaction.
#[derive(Debug, Clone, Copy)]
pub struct PersistContext<'a> {
    pub card: &'a CardRow,
    pub actor_id: Option<&'a str>,
    pub target_column_id: Option<&'a str>,
    pub target_column_name: Option<&'a str>,
    pub now_str: &'a str,
}

/// Persist a [`Transition`] produced by [`apply`] inside an open `BEGIN IMMEDIATE`
/// transaction, including `closures` / `card_not_nows` mutations, `cards` column and
/// activity timestamp updates, `events`, system `comments`, and transactional webhooks.
///
/// Returns `Ok(true)` when a state change was persisted, or `Ok(false)` on an
/// idempotent no-op.
pub async fn persist_transition_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    transition: Transition,
    pctx: &PersistContext<'_>,
) -> SlabResult<bool> {
    if !transition.changed {
        return Ok(false);
    }

    let mut inserted_closure = true;
    match transition.closure_op {
        TableMutation::Keep => {}
        TableMutation::Delete => {
            sqlx::query("DELETE FROM closures WHERE card_id = ? AND account_id = ?")
                .bind(&pctx.card.id)
                .bind(&pctx.card.account_id)
                .execute(&mut **tx)
                .await?;
        }
        TableMutation::Insert => {
            let Some(actor_id) = pctx.actor_id else {
                return Err(SlabError::internal("closing a card requires an actor_id"));
            };
            let rows = sqlx::query(
                "INSERT OR IGNORE INTO closures (id, account_id, card_id, user_id, created_at)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id::new("cls"))
            .bind(&pctx.card.account_id)
            .bind(&pctx.card.id)
            .bind(actor_id)
            .bind(pctx.now_str)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            inserted_closure = rows > 0;
        }
    }

    let mut inserted_not_now = true;
    match transition.not_now_op {
        TableMutation::Keep => {}
        TableMutation::Delete => {
            sqlx::query("DELETE FROM card_not_nows WHERE card_id = ? AND account_id = ?")
                .bind(&pctx.card.id)
                .bind(&pctx.card.account_id)
                .execute(&mut **tx)
                .await?;
        }
        TableMutation::Insert => {
            let rows = sqlx::query(
                "INSERT OR IGNORE INTO card_not_nows (id, account_id, card_id, user_id, created_at)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id::new("nnw"))
            .bind(&pctx.card.account_id)
            .bind(&pctx.card.id)
            .bind(pctx.actor_id)
            .bind(pctx.now_str)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            inserted_not_now = rows > 0;
        }
    }

    // Defense-in-depth: if an INSERT OR IGNORE was ignored by SQLite's UNIQUE(card_id),
    // skip updating timestamps or emitting duplicate events/webhooks.
    if !inserted_closure || !inserted_not_now {
        return Ok(false);
    }

    let next_column_id = if transition.update_column {
        match transition.next.column {
            ColumnRef::Triage => None,
            ColumnRef::Column(_) => pctx.target_column_id,
        }
    } else {
        None
    };

    match (transition.update_column, transition.touch_last_active) {
        (true, true) => {
            sqlx::query(
                "UPDATE cards SET column_id = ?, last_active_at = ?, updated_at = ?
                 WHERE id = ? AND account_id = ?",
            )
            .bind(next_column_id)
            .bind(pctx.now_str)
            .bind(pctx.now_str)
            .bind(&pctx.card.id)
            .bind(&pctx.card.account_id)
            .execute(&mut **tx)
            .await?;
        }
        (true, false) => {
            sqlx::query(
                "UPDATE cards SET column_id = ?, updated_at = ?
                 WHERE id = ? AND account_id = ?",
            )
            .bind(next_column_id)
            .bind(pctx.now_str)
            .bind(&pctx.card.id)
            .bind(&pctx.card.account_id)
            .execute(&mut **tx)
            .await?;
        }
        (false, true) => {
            sqlx::query(
                "UPDATE cards SET last_active_at = ?, updated_at = ?
                 WHERE id = ? AND account_id = ?",
            )
            .bind(pctx.now_str)
            .bind(pctx.now_str)
            .bind(&pctx.card.id)
            .bind(&pctx.card.account_id)
            .execute(&mut **tx)
            .await?;
        }
        (false, false) => {
            sqlx::query("UPDATE cards SET updated_at = ? WHERE id = ? AND account_id = ?")
                .bind(pctx.now_str)
                .bind(&pctx.card.id)
                .bind(&pctx.card.account_id)
                .execute(&mut **tx)
                .await?;
        }
    }

    if let Some(event_action) = transition.event {
        let particulars = match event_action {
            CardEventAction::CardAutoPostponed => {
                json!({ "reason": "entropy_auto_postpone" }).to_string()
            }
            CardEventAction::CardTriaged | CardEventAction::CardSentBackToTriage => {
                json!({ "column": pctx.target_column_name }).to_string()
            }
            CardEventAction::CardClosed
            | CardEventAction::CardReopened
            | CardEventAction::CardPostponed => "{}".to_string(),
        };

        sqlx::query(
            "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id::new("evt"))
        .bind(&pctx.card.account_id)
        .bind(&pctx.card.board_id)
        .bind(&pctx.card.id)
        .bind(pctx.actor_id)
        .bind(event_action.as_str())
        .bind(&particulars)
        .bind(pctx.now_str)
        .execute(&mut **tx)
        .await?;

        if transition.emit_system_comment {
            let sys_body = match pctx.target_column_name {
                Some(name) => format!("Moved to {name}"),
                None => "Sent back to Triage".to_string(),
            };
            sqlx::query(
                "INSERT INTO comments (id, account_id, card_id, creator_id, body, is_system, created_at)
                 VALUES (?, ?, ?, ?, ?, 1, ?)",
            )
            .bind(id::new("cmt"))
            .bind(&pctx.card.account_id)
            .bind(&pctx.card.id)
            .bind(pctx.actor_id)
            .bind(&sys_body)
            .bind(pctx.now_str)
            .execute(&mut **tx)
            .await?;
        }

        let webhook_payload = match event_action {
            CardEventAction::CardTriaged | CardEventAction::CardSentBackToTriage => json!({
                "card_id": pctx.card.id,
                "number": pctx.card.number,
                "title": pctx.card.title,
                "column": pctx.target_column_name,
            }),
            CardEventAction::CardClosed
            | CardEventAction::CardReopened
            | CardEventAction::CardPostponed
            | CardEventAction::CardAutoPostponed => json!({
                "card_id": pctx.card.id,
                "number": pctx.card.number,
                "title": pctx.card.title,
            }),
        };

        ctx.scoped(&pctx.card.board_id)
            .webhooks
            .dispatch_in_tx(tx, event_action.as_str(), &webhook_payload)
            .await?;
    }

    Ok(true)
}
