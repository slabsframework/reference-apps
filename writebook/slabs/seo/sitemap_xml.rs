use axum::{extract::State, http::HeaderMap, response::Response};
use slabs::prelude::*;
use slabs::time::OffsetDateTime;
use slabs::{Sitemap, SitemapUrl};

pub fn slab() -> SlabDef {
    SlabDef::get("/sitemap.xml", handle)
        .name("seo.sitemap_xml")
        .summary("Serve sitemap.xml listing the bookshelf, every published book, and each of its active pages")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<Response> {
    // Only published books are public, so drafts and member-only books never appear. One sitemap
    // file holds `Sitemap::MAX_URLS` entries; the queries stop short of that so a very large
    // library degrades to a partial sitemap instead of a 500.
    let books: Vec<(String, String, OffsetDateTime)> = sqlx::query_as(
        "SELECT id, slug, updated_at
         FROM books
         WHERE published = 1
         ORDER BY updated_at DESC, id DESC
         LIMIT ?",
    )
    .bind(i64::try_from(Sitemap::MAX_URLS / 2).unwrap_or(i64::MAX))
    .fetch_all(ctx.db.reader())
    .await?;

    let leaf_budget = Sitemap::MAX_URLS.saturating_sub(books.len() + 1);
    let leaves: Vec<(String, String, String, String, OffsetDateTime)> = sqlx::query_as(
        "SELECT b.id, b.slug, l.id, l.slug, l.updated_at
         FROM books b
         JOIN leaves l ON l.book_id = b.id
         WHERE b.published = 1 AND l.status = 'active'
         ORDER BY b.updated_at DESC, b.id DESC, l.position_score ASC, l.id ASC
         LIMIT ?",
    )
    .bind(i64::try_from(leaf_budget).unwrap_or(i64::MAX))
    .fetch_all(ctx.db.reader())
    .await?;

    let mut sitemap = Sitemap::new().url(crate::routes::web::show_bookshelf());
    for (id, slug, updated_at) in books {
        sitemap.push(
            SitemapUrl::new(crate::routes::web::show_book_page(&id, &slug)).lastmod(updated_at),
        );
    }
    for (book_id, book_slug, leaf_id, leaf_slug, updated_at) in leaves {
        sitemap.push(
            SitemapUrl::new(crate::routes::web::show_leaf_page(
                &book_id, &book_slug, &leaf_id, &leaf_slug,
            ))
            .lastmod(updated_at),
        );
    }
    sitemap.respond(&ctx, &headers)
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    #[tokio::test]
    async fn lists_only_published_books_and_their_active_pages() {
        let app = crate::test_app().await;
        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Sitemap Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let public: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Open Book", "published": true }),
            )
            .await
            .json();
        let public_id = public["id"].as_str().unwrap();
        let public_slug = public["slug"].as_str().unwrap();
        let page: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{public_id}/pages"),
                &cookie,
                &json!({ "title": "Chapter One", "body": "Hello" }),
            )
            .await
            .json();
        let trashed: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{public_id}/pages"),
                &cookie,
                &json!({ "title": "Cut Chapter", "body": "Gone" }),
            )
            .await
            .json();
        app.delete_with_cookie(
            &format!(
                "/api/books/{public_id}/leaves/{}",
                trashed["id"].as_str().unwrap()
            ),
            &cookie,
        )
        .await
        .assert_ok();

        let draft: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Draft Book", "published": false, "everyone_access": true }),
            )
            .await
            .json();
        let draft_id = draft["id"].as_str().unwrap();
        app.post_json_with_cookie(
            &format!("/api/books/{draft_id}/pages"),
            &cookie,
            &json!({ "title": "Draft Chapter", "body": "Not yet" }),
        )
        .await;

        let res = app.get("/sitemap.xml").await;
        res.assert_ok();
        let xml = res.text();
        assert!(xml.contains(&format!("/b/{public_id}/{public_slug}</loc>")));
        assert!(xml.contains(&format!(
            "/b/{public_id}/{public_slug}/{}/chapter-one</loc>",
            page["id"].as_str().unwrap()
        )));
        assert!(xml.contains("<lastmod>"));
        assert!(!xml.contains(draft_id));
        assert!(!xml.contains(trashed["id"].as_str().unwrap()));
    }
}
