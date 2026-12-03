use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/events", handle)
        .name("events.list_events")
        .summary("List the chronological activity event timeline across accessible boards")
}

#[derive(Debug, Deserialize)]
pub struct Params {
    pub board_id: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    50
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EventItem {
    pub id: String,
    pub board_id: String,
    pub card_id: Option<String>,
    pub creator_name: Option<String>,
    pub action: String,
    pub particulars_json: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub events: Vec<EventItem>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;
    let limit = params.limit.clamp(1, 200);

    let mut qb: QueryBuilder<'_, sqlx::Sqlite> = QueryBuilder::new(
        "SELECT e.id, e.board_id, e.card_id, u.name AS creator_name,
                e.action, e.particulars_json, e.created_at
         FROM events e
         JOIN boards b ON b.id = e.board_id
         JOIN users cu ON cu.id = ",
    );
    qb.push_bind(&principal.user_id);
    qb.push(
        " LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = cu.id
          LEFT JOIN users u ON u.id = e.creator_id
          WHERE b.account_id = cu.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    );

    if let Some(board_id) = &params.board_id {
        qb.push(" AND e.board_id = ");
        qb.push_bind(board_id);
    }

    qb.push(" ORDER BY e.created_at DESC, e.id DESC LIMIT ");
    qb.push_bind(limit);

    let events: Vec<EventItem> = qb.build_query_as().fetch_all(ctx.db.reader()).await?;
    Ok(Json(Output { events }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn lists_board_events_and_hides_private_board_activity() {
        let app = crate::test_app().await;

        assert_eq!(
            app.get("/api/events").await.status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "evowner@example.com" }),
        )
        .await;
        let owner_code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let owner_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "evowner@example.com", "code": owner_code, "name": "Owner" }),
            )
            .await;
        let owner_cookie = owner_res.session_cookie().unwrap();
        let owner: Value = owner_res.json();
        let public_board_id = owner["default_board_id"].as_str().unwrap();
        let join_code = owner["join_code"].as_str().unwrap().to_string();

        let priv_board: Value = app
            .post_json_with_cookie(
                "/api/boards",
                &owner_cookie,
                &json!({ "name": "Secret Ops", "all_access": false }),
            )
            .await
            .json();
        let priv_board_id = priv_board["id"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/boards/{public_board_id}/cards"),
            &owner_cookie,
            &json!({ "title": "Public card" }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/boards/{priv_board_id}/cards"),
            &owner_cookie,
            &json!({ "title": "Secret card" }),
        )
        .await;

        let owner_events: Value = app
            .get_with_cookie(
                &format!("/api/events?board_id={priv_board_id}"),
                &owner_cookie,
            )
            .await
            .json();
        assert_eq!(owner_events["events"].as_array().unwrap().len(), 1);
        assert_eq!(owner_events["events"][0]["action"], "card_published");

        // Second member should not see events from the private board
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "evmember@example.com" }),
        )
        .await;
        let member_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "evmember@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let member_cookie = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "evmember@example.com",
                    "code": member_code,
                    "join_code": join_code
                }),
            )
            .await
            .session_cookie()
            .unwrap();

        let member_priv: Value = app
            .get_with_cookie(
                &format!("/api/events?board_id={priv_board_id}"),
                &member_cookie,
            )
            .await
            .json();
        assert!(member_priv["events"].as_array().unwrap().is_empty());

        let member_all: Value = app
            .get_with_cookie("/api/events", &member_cookie)
            .await
            .json();
        assert_eq!(member_all["events"].as_array().unwrap().len(), 1);
        assert_eq!(member_all["events"][0]["board_id"], public_board_id);
    }
}
