use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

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

    let target_exists: Option<(String,)> =
        sqlx::query_as("SELECT id FROM leaves WHERE id = ? AND book_id = ? AND status = 'active'")
            .bind(&input.leaf_id)
            .bind(&book_id)
            .fetch_optional(&mut *tx)
            .await?;
    if target_exists.is_none() {
        return Err(SlabError::not_found("leaf not found"));
    }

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

    let (prev_score, next_score) = match (&input.after_leaf_id, &input.before_leaf_id) {
        (Some(after_id), Some(before_id)) => {
            let after_idx = others
                .iter()
                .position(|(id, _)| id == after_id)
                .ok_or_else(|| SlabError::not_found("after_leaf_id not found"))?;
            let before_idx = others
                .iter()
                .position(|(id, _)| id == before_id)
                .ok_or_else(|| SlabError::not_found("before_leaf_id not found"))?;
            if after_idx >= before_idx {
                return Err(SlabError::validation(
                    "after_leaf_id",
                    "after_leaf_id must precede before_leaf_id",
                ));
            }
            if before_idx != after_idx + 1 {
                return Err(SlabError::conflict(
                    "leaf order changed concurrently; reload and retry",
                ));
            }
            let prev = others.get(after_idx).map(|(_, s)| *s);
            let next = others.get(before_idx).map(|(_, s)| *s);
            (prev, next)
        }
        (Some(after_id), None) => {
            let idx = others
                .iter()
                .position(|(id, _)| id == after_id)
                .ok_or_else(|| SlabError::not_found("after_leaf_id not found"))?;
            let prev = others.get(idx).map(|(_, s)| *s);
            let next = others.get(idx + 1).map(|(_, s)| *s);
            (prev, next)
        }
        (None, Some(before_id)) => {
            let idx = others
                .iter()
                .position(|(id, _)| id == before_id)
                .ok_or_else(|| SlabError::not_found("before_leaf_id not found"))?;
            let prev = idx
                .checked_sub(1)
                .and_then(|i| others.get(i))
                .map(|(_, s)| *s);
            let next = others.get(idx).map(|(_, s)| *s);
            (prev, next)
        }
        (None, None) => {
            let next = others.first().map(|(_, s)| *s);
            (None, next)
        }
    };

    let new_score = position::between(prev_score, next_score);
    let now = ctx.clock.now_rfc3339();

    sqlx::query("UPDATE leaves SET position_score = ?, updated_at = ? WHERE id = ?")
        .bind(new_score)
        .bind(&now)
        .bind(&input.leaf_id)
        .execute(&mut *tx)
        .await?;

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
    }
}
