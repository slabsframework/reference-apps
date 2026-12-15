use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use super::_state::{
    apply, plan_move, LeafCommand, LeafKind, LeafSnapshot, LeafStatus, MoveError, MovePlan,
    TransitionError,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/books/{book_id}/leaves/moves", handle)
        .name("leaves.move_leaf")
        .summary("Reorder a leaf in O(1) using fractional position::between(prev, next)")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub leaf_id: String,
    pub after_leaf_id: Option<String>,
    pub before_leaf_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub book_id: String,
    pub position_score: f64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let mut tx = ctx.db.begin().await?;

    let book: Option<(bool, bool)> = sqlx::query_as(
        "SELECT (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((published, everyone_access)) = book else {
        return Err(SlabError::not_found("book not found"));
    };

    let (can_read, can_edit) = if principal.role == "admin" {
        (true, true)
    } else {
        let level: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&principal.user_id)
                .fetch_optional(&mut *tx)
                .await?;
        let read = published || everyone_access || level.is_some();
        let edit = level.as_ref().is_some_and(|(l,)| l == "editor");
        (read, edit)
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }
    if !can_edit {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let target: Option<(String, String, String)> =
        sqlx::query_as("SELECT kind, status, fingerprint FROM leaves WHERE id = ? AND book_id = ?")
            .bind(&input.leaf_id)
            .bind(&book_id)
            .fetch_optional(&mut *tx)
            .await?;

    let snapshot = match &target {
        Some((kind, status, fp)) => Some(LeafSnapshot {
            kind: LeafKind::parse(kind)
                .map_err(|_| SlabError::internal("invalid leaf kind in database"))?,
            status: LeafStatus::parse(status)
                .map_err(|_| SlabError::internal("invalid leaf status in database"))?,
            fingerprint: fp.as_str(),
        }),
        None => None,
    };

    let _transition = apply(snapshot, LeafCommand::Move).map_err(|err| match err {
        TransitionError::NotFound | TransitionError::AlreadyTrashed => {
            SlabError::not_found("leaf not found")
        }
        TransitionError::AlreadyExists
        | TransitionError::NotAPage
        | TransitionError::FingerprintConflict
        | TransitionError::UnknownKind
        | TransitionError::UnknownStatus => SlabError::internal("unexpected move transition error"),
    })?;

    let others: Vec<(String, f64)> = sqlx::query_as(
        "SELECT id, position_score
         FROM leaves
         WHERE book_id = ? AND status = 'active' AND id != ?
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .bind(&input.leaf_id)
    .fetch_all(&mut *tx)
    .await?;

    let move_plan = plan_move(
        &input.leaf_id,
        &others,
        input.after_leaf_id.as_ref(),
        input.before_leaf_id.as_ref(),
    )
    .map_err(|err| match err {
        MoveError::SelfReference => {
            SlabError::validation("leaf_id", "cannot position a leaf relative to itself")
        }
        MoveError::AfterNotFound => SlabError::not_found("after_leaf_id not found"),
        MoveError::BeforeNotFound => SlabError::not_found("before_leaf_id not found"),
        MoveError::InvertedNeighbors => {
            SlabError::validation("after_leaf_id", "after_leaf_id must precede before_leaf_id")
        }
        MoveError::StaleNeighbors => {
            SlabError::conflict("leaf order changed concurrently; reload and retry")
        }
    })?;

    let now = ctx.clock.now_rfc3339();
    let new_score = match move_plan {
        MovePlan::SingleScore { score } => {
            let updated = sqlx::query(
                "UPDATE leaves
                 SET position_score = ?, updated_at = ?
                 WHERE id = ? AND book_id = ? AND status = ?",
            )
            .bind(score)
            .bind(&now)
            .bind(&input.leaf_id)
            .bind(&book_id)
            .bind(LeafStatus::Active.as_str())
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() == 0 {
                return Err(SlabError::conflict(
                    "leaf changed concurrently; reload and retry",
                ));
            }
            score
        }
        MovePlan::Rebalance { insert_idx } => {
            let mut ordered: Vec<&str> = others.iter().map(|(id, _)| id.as_str()).collect();
            let clamped = insert_idx.min(ordered.len());
            ordered.insert(clamped, input.leaf_id.as_str());
            for (idx, id) in ordered.iter().enumerate() {
                let rebalanced_score = (idx + 1) as f64;
                sqlx::query(
                    "UPDATE leaves
                     SET position_score = ?, updated_at = ?
                     WHERE id = ? AND book_id = ? AND status = ?",
                )
                .bind(rebalanced_score)
                .bind(&now)
                .bind(id)
                .bind(&book_id)
                .bind(LeafStatus::Active.as_str())
                .execute(&mut *tx)
                .await?;
            }
            (clamped + 1) as f64
        }
    };

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(Json(Output {
        id: input.leaf_id,
        book_id,
        position_score: new_score,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn reorders_leaves_fractionally_and_checks_permissions() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Move Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Ordered Book", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let p1: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &cookie,
                &json!({ "title": "One" }),
            )
            .await
            .json();
        let p2: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &cookie,
                &json!({ "title": "Two" }),
            )
            .await
            .json();
        let p3: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &cookie,
                &json!({ "title": "Three" }),
            )
            .await
            .json();

        let (id1, id2, id3) = (
            p1["id"].as_str().unwrap(),
            p2["id"].as_str().unwrap(),
            p3["id"].as_str().unwrap(),
        );
        let url = format!("/api/books/{book_id}/leaves/moves");

        assert_eq!(
            app.post_json(&url, &json!({ "leaf_id": id3 })).await.status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.post_json_with_cookie(&url, &cookie, &json!({ "leaf_id": "lef_missing" }))
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        // Move p3 between p1 and p2 -> order becomes [p1, p3, p2]
        let moved = app
            .post_json_with_cookie(
                &url,
                &cookie,
                &json!({ "leaf_id": id3, "after_leaf_id": id1, "before_leaf_id": id2 }),
            )
            .await;
        assert_eq!(moved.status, StatusCode::OK);
        let score3 = moved.json::<Value>()["position_score"].as_f64().unwrap();
        assert!(score3 > p1["position_score"].as_f64().unwrap());
        assert!(score3 < p2["position_score"].as_f64().unwrap());

        let shown: Value = app.get(&format!("/api/books/{book_id}")).await.json();
        let ids: Vec<&str> = shown["leaves"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec![id1, id3, id2]);

        // Stale client passing non-adjacent neighbors (p1 and p2 now have p3 between them) -> 409 Conflict
        let p4: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &cookie,
                &json!({ "title": "Four" }),
            )
            .await
            .json();
        let id4 = p4["id"].as_str().unwrap();
        let stale_move = app
            .post_json_with_cookie(
                &url,
                &cookie,
                &json!({ "leaf_id": id4, "after_leaf_id": id1, "before_leaf_id": id2 }),
            )
            .await;
        assert_eq!(stale_move.status, StatusCode::CONFLICT);

        // Inverted neighbors (after_leaf_id comes after before_leaf_id) -> 422
        let inverted = app
            .post_json_with_cookie(
                &url,
                &cookie,
                &json!({ "leaf_id": id4, "after_leaf_id": id2, "before_leaf_id": id1 }),
            )
            .await;
        assert_eq!(inverted.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Self-referencing neighbor -> 422
        let self_ref = app
            .post_json_with_cookie(
                &url,
                &cookie,
                &json!({ "leaf_id": id4, "after_leaf_id": id4 }),
            )
            .await;
        assert_eq!(self_ref.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Midpoint precision exhaustion triggers in-transaction rebalance instead of colliding
        let tiny_next = f64::from_bits(1.0_f64.to_bits() + 1);
        sqlx::query("UPDATE leaves SET position_score = 1.0 WHERE id = ?")
            .bind(id1)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        sqlx::query("UPDATE leaves SET position_score = ? WHERE id = ?")
            .bind(tiny_next)
            .bind(id3)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        let rebalanced = app
            .post_json_with_cookie(
                &url,
                &cookie,
                &json!({ "leaf_id": id4, "after_leaf_id": id1, "before_leaf_id": id3 }),
            )
            .await;
        assert_eq!(rebalanced.status, StatusCode::OK);
        let after_rebalance: Value = app.get(&format!("/api/books/{book_id}")).await.json();
        let rebalanced_leaves = after_rebalance["leaves"].as_array().unwrap();
        let rebalanced_ids: Vec<&str> = rebalanced_leaves
            .iter()
            .map(|l| l["id"].as_str().unwrap())
            .collect();
        assert_eq!(rebalanced_ids, vec![id1, id4, id3, id2]);
        let scores: Vec<f64> = rebalanced_leaves
            .iter()
            .map(|l| l["position_score"].as_f64().unwrap())
            .collect();
        assert_eq!(scores, vec![1.0, 2.0, 3.0, 4.0]);
    }
}
