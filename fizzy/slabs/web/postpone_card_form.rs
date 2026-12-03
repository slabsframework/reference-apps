use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/not-now", handle)
        .name("web.postpone_card_form")
        .summary("HTMX Transaction Script: move card to Not Now and broadcast hx-swap-oob delete over SSE")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let mut tx = ctx.db.begin().await?;

    let card: Option<(String, String)> = sqlx::query_as(
        "SELECT c.account_id, c.board_id FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_id)) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let now_str = Utc::now().to_rfc3339();
    sqlx::query("INSERT OR IGNORE INTO card_not_nows (id, account_id, card_id, user_id, created_at) VALUES (?, ?, ?, ?, ?)")
        .bind(id::new("nnw"))
        .bind(&account_id)
        .bind(&card_id)
        .bind(&session.user_id)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE cards SET column_id = NULL, updated_at = ? WHERE id = ?")
        .bind(&now_str)
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let oob = htmx::oob_delete(&format!("card-{card_id}"));
    ctx.realtime.publish_html(
        &format!("board:{board_id}"),
        "board-oob",
        oob.clone().into_string(),
    );
    Ok(oob)
}
