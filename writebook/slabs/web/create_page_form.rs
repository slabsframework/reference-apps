use std::collections::BTreeMap;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/b/{book_id}/pages", handle)
        .name("web.create_page_form")
        .summary(
            "HTMX/browser form handler: create a Markdown page and return the new TOC item fragment or flash redirect",
        )
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
}

fn render_error_partial(errors: &BTreeMap<String, Vec<String>>) -> Markup {
    maud! {
        div class="space-y-2" {
            (error_summary(errors))
            (field_error(errors, "title"))
            (field_error(errors, "body"))
        }
    }
}

fn render_error_page(
    ctx: &AppCtx,
    book_id: &str,
    book_title: &str,
    book_slug: &str,
    errors: &BTreeMap<String, Vec<String>>,
    title: &str,
    body_text: &str,
) -> Markup {
    let book_href = crate::routes::web::show_book_page(book_id, book_slug);
    let form_action = crate::routes::web::create_page_form(book_id);
    let page_body = maud! {
        div class="wb-page items-center justify-center px-4 py-12" {
            main id="main" class="w-full max-w-2xl" {
                section class="wb-panel wb-shadow w-full flex flex-col gap-5" {
                    header class="flex items-center justify-between gap-3" {
                        h1 class="text-xl font-extrabold tracking-tight m-0" {
                            "New Page · " (book_title)
                        }
                        a href=(book_href) class="wb-btn wb-btn-small" { "Back to book" }
                    }
                    (error_summary(errors))
                    form method="post" action=(form_action) class="flex flex-col gap-3.5" {
                        div class="flex flex-col gap-1" {
                            label for="page-title" class="text-xs font-semibold text-muted-foreground" { "Page Title" }
                            input id="page-title" class="wb-input" name="title" value=(title) placeholder="Chapter 1: Getting Started" required;
                            (field_error(errors, "title"))
                        }
                        div class="flex flex-col gap-1" {
                            label for="page-body" class="text-xs font-semibold text-muted-foreground" { "Markdown Body" }
                            textarea id="page-body" class="wb-input wb-textarea font-mono text-sm" name="body" placeholder="Write your chapter in GitHub-flavored Markdown..." { (body_text) }
                            (field_error(errors, "body"))
                        }
                        div class="flex justify-end gap-2 pt-2" {
                            a href=(book_href) class="wb-btn" { "Cancel" }
                            button type="submit" class="wb-btn wb-btn-positive" { "Add Page" }
                        }
                    }
                }
            }
        }
    };
    crate::discovered_slabs::_layout::page(
        ctx,
        &format!("New Page · {book_title}"),
        Some("Fix the highlighted fields and resubmit."),
        page_body,
    )
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let title = input.title.trim();

    let mut tx = ctx.db.begin().await?;

    let book: Option<(String, String, bool, bool)> = sqlx::query_as(
        "SELECT title, slug, (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((book_title, book_slug, published, everyone_access)) = book else {
        return Err(SlabError::not_found("book not found"));
    };

    let (can_read, can_edit) = if session.role == "admin" {
        (true, true)
    } else {
        let level: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&session.user_id)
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

    let mut v = Validate::new();
    v.required("title", title)
        .max_len("title", title, 200)
        .max_len("body", &input.body, 200_000);
    if !v.is_empty() {
        drop(tx);
        if htmx::wants_json(&headers) {
            return Err(SlabError::ValidationErrors(v.errors().clone()));
        }
        let partial = render_error_partial(v.errors());
        let full_page = render_error_page(
            &ctx,
            &book_id,
            &book_title,
            &book_slug,
            v.errors(),
            title,
            &input.body,
        );
        return Ok(htmx::form_error_retarget(
            &headers,
            "#new-page-errors",
            partial,
            full_page,
        ));
    }

    let (max_pos,): (Option<f64>,) = sqlx::query_as(
        "SELECT MAX(position_score) FROM leaves WHERE book_id = ? AND status = 'active'",
    )
    .bind(&book_id)
    .fetch_one(&mut *tx)
    .await?;

    let position_score = position::between(max_pos, None);
    let leaf_id = id::new("lef");
    let leaf_slug = slug::slugify(title);
    let fp = fingerprint(&[title, &input.body]);
    let now = ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO leaves
            (id, book_id, kind, title, slug, body, caption, position_score, status, fingerprint, created_at, updated_at)
         VALUES (?, ?, 'page', ?, ?, ?, '', ?, 'active', ?, ?, ?)",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(title)
    .bind(&leaf_slug)
    .bind(&input.body)
    .bind(position_score)
    .bind(&fp)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
         VALUES (?, ?, ?, 'create', ?, ?, ?)",
    )
    .bind(id::new("edt"))
    .bind(&leaf_id)
    .bind(&session.user_id)
    .bind(title)
    .bind(&input.body)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO leaf_search_index (leaf_id, book_id, title, content)
         VALUES (?, ?, ?, ?)",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(title)
    .bind(&input.body)
    .execute(&mut *tx)
    .await?;

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "record_book_activity",
            json!({
                "book_id": book_id,
                "leaf_id": leaf_id,
                "action": "page_created"
            }),
        )
        .await?;

    tx.commit().await?;

    if htmx::is_htmx(&headers) {
        let item = crate::discovered_slabs::_layout::render_toc_leaf_item(
            &book_id,
            &book_slug,
            &leaf_id,
            "page",
            title,
            &leaf_slug,
            &input.body,
            None,
            None,
        );
        let clear_errors =
            htmx::oob_replace("new-page-errors", maud! { div id="new-page-errors" {} });
        let clear_empty = if max_pos.is_none() {
            htmx::oob_delete("book-empty-state")
        } else {
            maud! {}
        };
        return Ok((
            StatusCode::OK,
            maud! {
                (item)
                (clear_errors)
                (clear_empty)
            },
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::web::show_book_page(&book_id, &book_slug),
        &Flash::success("Page added."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::{json, Value};

    #[tokio::test]
    async fn htmx_create_page_form_returns_toc_row_fragment_and_progressive_errors() {
        let app = crate::test_app().await;

        app.post_form("/b/bk_missing/pages", "title=Unauthorized&body=Nope")
            .await
            .assert_unauthorized();

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Field Guide", "theme": "green" }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();
        let form_url = format!("/b/{book_id}/pages");

        // HTMX validation error returns 422 partial retargeted to #new-page-errors inside the dialog
        let htmx_err = app
            .post_form_with_cookie(&form_url, &cookie, "title=+++&body=Draft")
            .await;
        htmx_err
            .assert_unprocessable()
            .assert_contains("data-field-error=\"title\"")
            .assert_contains("data-form-errors=\"true\"");
        assert_eq!(
            htmx_err
                .headers
                .get("hx-retarget")
                .and_then(|v| v.to_str().ok()),
            Some("#new-page-errors")
        );
        assert_eq!(
            htmx_err
                .headers
                .get("hx-reswap")
                .and_then(|v| v.to_str().ok()),
            Some("innerHTML")
        );
        assert!(!htmx_err.text().contains("<!DOCTYPE html>"));

        // Plain browser validation error returns 422 full HTML page
        let plain_err = app
            .post_plain_form_with_cookie(&form_url, &cookie, "title=&body=Draft")
            .await;
        plain_err
            .assert_unprocessable()
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("data-field-error=\"title\"")
            .assert_contains("data-form-errors=\"true\"");

        // HTMX valid submission on an empty book returns 200 TOC row fragment + OOB empty-state cleanup
        let res = app
            .post_form_with_cookie(&form_url, &cookie, "title=Chapter+One&body=Hello+Markdown")
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("Chapter One"));
        assert!(html.contains(&format!("/b/{book_id}/field-guide/")));
        assert!(html.contains("id=\"book-empty-state\""));
        assert!(html.contains("id=\"new-page-errors\""));

        // Plain browser valid submission returns 303 flash redirect and book page renders flash once
        let plain_ok = app
            .post_plain_form_with_cookie(
                &form_url,
                &cookie,
                "title=Chapter+Two&body=Second+chapter",
            )
            .await;
        assert_eq!(plain_ok.status, StatusCode::SEE_OTHER);
        assert_eq!(
            plain_ok
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some(format!("/b/{book_id}/field-guide").as_str())
        );
        let flash_cookie = plain_ok.cookie("slabs_flash").expect("flash cookie");
        let combined_cookie = format!("{cookie}; {flash_cookie}");
        let book_page = app
            .get_with_cookie(&format!("/b/{book_id}/field-guide"), &combined_cookie)
            .await;
        assert_eq!(book_page.status, StatusCode::OK);
        book_page
            .assert_contains("Page added.")
            .assert_contains("Chapter Two");
    }
}
