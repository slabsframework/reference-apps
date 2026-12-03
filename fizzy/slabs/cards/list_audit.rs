use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/cards/{card_id}/audit", handle)
        .name("cards.list_audit")
        .summary("List transactional audit log entries for a card")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub entries: Vec<AuditEntry>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&card_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::not_found("card not found or no access"));
    }

    let entries = ctx.audit.list_for_target("card", &card_id, 50).await?;

    Ok(Json(Output { card_id, entries }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn lists_card_creation_audit_entries() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "aud@example.com" }),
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
                &json!({ "email": "aud@example.com", "code": code, "name": "Audrey", "account_name": "Audit Co" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let user: Value = auth_res.json();
        let board_id = user["default_board_id"].as_str().unwrap();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Audited card" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let audit_res = app
            .get_with_cookie(&format!("/api/cards/{card_id}/audit"), &cookie)
            .await;
        assert_eq!(audit_res.status, StatusCode::OK);
        let body: Value = audit_res.json();
        let entries = body["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["action"], "card.created");
        assert_eq!(entries[0]["target_id"], card_id);
    }
}
