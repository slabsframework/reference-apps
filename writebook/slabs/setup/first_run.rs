use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/first_run", handle)
        .name("setup.first_run")
        .summary("First-run setup: create singleton account, admin user, session cookie, and optional demo book")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub account_name: String,
    pub admin_name: String,
    pub admin_email: String,
    pub password: String,
    #[serde(default)]
    pub create_demo_book: bool,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub account_id: String,
    pub account_name: String,
    pub join_code: String,
    pub admin_user_id: String,
    pub demo_book_id: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, CookieJar, Json<Output>)> {
    let account_name = input.account_name.trim();
    let admin_name = input.admin_name.trim();
    let admin_email = input.admin_email.trim().to_lowercase();

    ctx.rate_limit
        .check_in("first_run_ip", &ip.to_string(), 10, 60)?;
    ctx.rate_limit
        .check_in("first_run_email", &admin_email, 5, 60)?;

    let mut v = Validate::new();
    v.required("account_name", account_name)
        .max_len("account_name", account_name, 160)
        .required("admin_name", admin_name)
        .max_len("admin_name", admin_name, 120)
        .email("admin_email", &admin_email)
        .password_len("password", &input.password, 8, 128);
    v.finish()?;

    // Reject already-initialized installations BEFORE Argon2id hashing to prevent pre-auth CPU DoS.
    let existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(ctx.db.reader())
        .await?;
    if existing.0 > 0 {
        return Err(SlabError::conflict(
            "writebook account has already been initialized",
        ));
    }

    let password_hash = ctx.auth.hash_password(&input.password).await?;
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;

    let existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(&mut *tx)
        .await?;
    if existing.0 > 0 {
        return Err(SlabError::conflict(
            "writebook account has already been initialized",
        ));
    }

    let account_id = id::new("acc");
    let join_code = ctx.auth.generate_short_code(12);
    let admin_id = id::new("usr");

    sqlx::query(
        "INSERT INTO accounts (id, name, join_code, custom_styles, created_at)
         VALUES (?, ?, ?, '', ?)",
    )
    .bind(&account_id)
    .bind(account_name)
    .bind(&join_code)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO users (id, name, email, password_hash, role, active, created_at)
         VALUES (?, ?, ?, ?, 'admin', 1, ?)",
    )
    .bind(&admin_id)
    .bind(admin_name)
    .bind(&admin_email)
    .bind(&password_hash)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let mut demo_book_id = None;
    if input.create_demo_book {
        let book_id = id::new("bok");
        let book_title = "Welcome to Writebook";
        let book_slug = slug::slugify(book_title);

        sqlx::query(
            "INSERT INTO books
                (id, title, subtitle, author, slug, theme, published, everyone_access, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, 'blue', 1, 1, ?, ?)",
        )
        .bind(&book_id)
        .bind(book_title)
        .bind("A guide to publishing simple books on the web")
        .bind(admin_name)
        .bind(&book_slug)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO accesses (user_id, book_id, level, created_at)
             VALUES (?, ?, 'editor', ?)",
        )
        .bind(&admin_id)
        .bind(&book_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let section_id = id::new("lef");
        let section_title = "Part I: Getting Started";
        let section_slug = slug::slugify(section_title);
        let section_fp = fingerprint(&[section_title, ""]);

        sqlx::query(
            "INSERT INTO leaves
                (id, book_id, kind, title, slug, body, caption, section_theme, position_score, status, fingerprint, created_at, updated_at)
             VALUES (?, ?, 'section', ?, ?, '', '', 'blue', ?, 'active', ?, ?, ?)",
        )
        .bind(&section_id)
        .bind(&book_id)
        .bind(section_title)
        .bind(&section_slug)
        .bind(position::between(None, None))
        .bind(&section_fp)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
             VALUES (?, ?, ?, 'create', ?, '', ?)",
        )
        .bind(id::new("edt"))
        .bind(&section_id)
        .bind(&admin_id)
        .bind(section_title)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO leaf_search_index (leaf_id, book_id, title, content)
             VALUES (?, ?, ?, '')",
        )
        .bind(&section_id)
        .bind(&book_id)
        .bind(section_title)
        .execute(&mut *tx)
        .await?;

        let page_id = id::new("lef");
        let page_title = "Writing Your First Chapter";
        let page_slug = slug::slugify(page_title);
        let page_body = "Writebook keeps your documentation, handbooks, and manuals **simple and readable**.\n\n- Organize chapters with sections\n- Write in GitHub-flavored Markdown\n- Export the entire book as clean Markdown at any time";
        let page_fp = fingerprint(&[page_title, page_body]);

        sqlx::query(
            "INSERT INTO leaves
                (id, book_id, kind, title, slug, body, caption, position_score, status, fingerprint, created_at, updated_at)
             VALUES (?, ?, 'page', ?, ?, ?, '', ?, 'active', ?, ?, ?)",
        )
        .bind(&page_id)
        .bind(&book_id)
        .bind(page_title)
        .bind(&page_slug)
        .bind(page_body)
        .bind(position::between(Some(1.0), None))
        .bind(&page_fp)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
             VALUES (?, ?, ?, 'create', ?, ?, ?)",
        )
        .bind(id::new("edt"))
        .bind(&page_id)
        .bind(&admin_id)
        .bind(page_title)
        .bind(page_body)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO leaf_search_index (leaf_id, book_id, title, content)
             VALUES (?, ?, ?, ?)",
        )
        .bind(&page_id)
        .bind(&book_id)
        .bind(page_title)
        .bind(page_body)
        .execute(&mut *tx)
        .await?;

        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "record_book_activity",
                json!({
                    "book_id": book_id,
                    "leaf_id": page_id,
                    "action": "demo_created"
                }),
            )
            .await?;

        demo_book_id = Some(book_id);
    }

    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &admin_id, "admin", 30)
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        jar.add(cookie),
        Json(Output {
            account_id,
            account_name: account_name.to_string(),
            join_code,
            admin_user_id: admin_id,
            demo_book_id,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn first_run_creates_account_demo_book_and_blocks_repeat() {
        let app = crate::test_app().await;

        let res = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "37signals Library",
                    "admin_name": "Jason",
                    "admin_email": "jason@example.com",
                    "password": "super-secret-password",
                    "create_demo_book": true
                }),
            )
            .await;

        assert_eq!(res.status, StatusCode::CREATED);
        assert!(res.session_cookie().is_some());
        let body: Value = res.json();
        assert_eq!(body["account_name"], "37signals Library");
        let demo_book_id = body["demo_book_id"].as_str().unwrap();
        assert!(demo_book_id.starts_with("bok_"));

        let (edit_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM edits e JOIN leaves l ON l.id = e.leaf_id WHERE l.book_id = ?",
        )
        .bind(demo_book_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(edit_count, 2);

        let second = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Duplicate",
                    "admin_name": "Bob",
                    "admin_email": "bob@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        assert_eq!(second.status, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn first_run_counts_every_password_character_and_caps_length() {
        let app = crate::test_app().await;
        let body = |password: String| {
            json!({
                "account_name": "Press",
                "admin_name": "Ada",
                "admin_email": "ada@example.com",
                "password": password
            })
        };

        // Seven spaces and a letter is eight characters: a trimmed check would count one.
        let spaced = app
            .post_json("/api/first_run", &body("       a".to_owned()))
            .await;
        assert_eq!(spaced.status, StatusCode::CREATED);
    }

    #[tokio::test]
    async fn first_run_rejects_short_and_overlong_passwords() {
        let app = crate::test_app().await;
        let body = |password: String| {
            json!({
                "account_name": "Press",
                "admin_name": "Ada",
                "admin_email": "ada@example.com",
                "password": password
            })
        };

        let short = app
            .post_json("/api/first_run", &body("short".to_owned()))
            .await;
        assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);

        let long = app
            .post_json("/api/first_run", &body("x".repeat(129)))
            .await;
        assert_eq!(long.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
}
