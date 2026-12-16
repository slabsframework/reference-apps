use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/tags", handle)
        .name("cards.toggle_tag")
        .summary("Find-or-create a tag and toggle it on a card atomically, replacing Fizzy Card::Taggable")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub tag: String,
    pub tagged: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let title = input
        .title
        .trim()
        .trim_start_matches('#')
        .trim()
        .to_lowercase();
    let mut v = Validate::new();
    v.required("title", &title)
        .max_len("title", &title, 64)
        .check("title", !title.contains(','), "must not contain commas");
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let card: Option<(String,)> = sqlx::query_as(
        "SELECT c.account_id
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let existing_tag: Option<(String,)> =
        sqlx::query_as("SELECT id FROM tags WHERE account_id = ? AND title = ?")
            .bind(&account_id)
            .bind(&title)
            .fetch_optional(&mut *tx)
            .await?;

    let tag_id = if let Some((tid,)) = existing_tag {
        tid
    } else {
        let tid = id::new("tag");
        sqlx::query("INSERT INTO tags (id, account_id, title) VALUES (?, ?, ?)")
            .bind(&tid)
            .bind(&account_id)
            .bind(&title)
            .execute(&mut *tx)
            .await?;
        tid
    };

    let existing_tagging: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM taggings WHERE card_id = ? AND tag_id = ? AND account_id = ?",
    )
    .bind(&card_id)
    .bind(&tag_id)
    .bind(&account_id)
    .fetch_optional(&mut *tx)
    .await?;

    let tagged = if let Some((tg_id,)) = existing_tagging {
        sqlx::query("DELETE FROM taggings WHERE id = ? AND account_id = ?")
            .bind(&tg_id)
            .bind(&account_id)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        sqlx::query("INSERT INTO taggings (id, account_id, card_id, tag_id) VALUES (?, ?, ?, ?)")
            .bind(id::new("tgg"))
            .bind(&account_id)
            .bind(&card_id)
            .bind(&tag_id)
            .execute(&mut *tx)
            .await?;
        true
    };

    tx.commit().await?;

    Ok((
        StatusCode::OK,
        Json(Output {
            card_id,
            tag: title,
            tagged,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn normalizes_and_toggles_tag_with_validation_and_auth_guards() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/cards/crd_x/tags", &json!({ "title": "bug" }))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "tag@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let auth_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "tag@example.com", "code": code, "name": "Tag" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Tag me" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let blank = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/tags"),
                &cookie,
                &json!({ "title": "###" }),
            )
            .await;
        assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);

        let comma = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/tags"),
                &cookie,
                &json!({ "title": "bug, urgent" }),
            )
            .await;
        assert_eq!(comma.status, StatusCode::UNPROCESSABLE_ENTITY);

        let added = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/tags"),
                &cookie,
                &json!({ "title": " #  BugFix " }),
            )
            .await;
        assert_eq!(added.status, StatusCode::OK);
        let added_body: Value = added.json();
        assert_eq!(added_body["tag"], "bugfix");
        assert_eq!(added_body["tagged"], true);

        let removed = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/tags"),
                &cookie,
                &json!({ "title": "bugfix" }),
            )
            .await;
        assert_eq!(removed.status, StatusCode::OK);
        assert_eq!(removed.json::<Value>()["tagged"], false);
    }
}
