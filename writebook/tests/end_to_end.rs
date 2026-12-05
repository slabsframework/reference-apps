use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use serde_json::{json, Value};

#[tokio::test]
async fn writebook_full_lifecycle_auth_access_markdown_pictures_concurrency_reordering_search_and_ui(
) {
    let app = writebook::test_app().await;

    // 1. First-run setup (singleton account, admin user, session cookie, optional demo book)
    let first_run = app
        .post_json(
            "/api/first_run",
            &json!({
                "account_name": "37signals Press",
                "admin_name": "Jason",
                "admin_email": "jason@37signals.com",
                "password": "super-secret-password",
                "create_demo_book": true
            }),
        )
        .await;
    assert_eq!(first_run.status, StatusCode::CREATED);
    let admin_cookie = first_run.session_cookie().expect("admin session cookie");
    let setup: Value = first_run.json();
    let join_code = setup["join_code"].as_str().unwrap().to_string();
    assert!(setup["demo_book_id"].as_str().unwrap().starts_with("bok_"));

    // Repeat first-run fails with 409 Conflict
    let repeat_setup = app
        .post_json(
            "/api/first_run",
            &json!({
                "account_name": "Duplicate",
                "admin_name": "Mallory",
                "admin_email": "mallory@example.com",
                "password": "super-secret-password"
            }),
        )
        .await;
    assert_eq!(repeat_setup.status, StatusCode::CONFLICT);

    // 2. Sign out and rate-limited sign-in
    let sign_out = app.delete_with_cookie("/api/session", &admin_cookie).await;
    assert_eq!(sign_out.status, StatusCode::OK);

    let sign_in = app
        .post_json(
            "/api/session",
            &json!({
                "email": "jason@37signals.com",
                "password": "super-secret-password"
            }),
        )
        .await;
    assert_eq!(sign_in.status, StatusCode::OK);
    let admin_cookie = sign_in.session_cookie().expect("re-issued session cookie");

    // Verify rate limiter enforces 429 + Retry-After on brute-force attempts
    for _ in 0..5 {
        let bad = app
            .post_json(
                "/api/session",
                &json!({ "email": "brute@example.com", "password": "wrong-password" }),
            )
            .await;
        assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    }
    let throttled = app
        .post_json(
            "/api/session",
            &json!({ "email": "brute@example.com", "password": "wrong-password" }),
        )
        .await;
    assert_eq!(throttled.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(throttled.headers.contains_key("retry-after"));

    // 3. Join account with valid join code (member user) + Bearer API token auth
    let join_res = app
        .post_json(
            &format!("/api/join/{join_code}"),
            &json!({
                "name": "Claire",
                "email": "claire@37signals.com",
                "password": "member-secret-password"
            }),
        )
        .await;
    assert_eq!(join_res.status, StatusCode::CREATED);
    let member_cookie = join_res.session_cookie().expect("member session cookie");
    let member: Value = join_res.json();
    let member_id = member["user_id"].as_str().unwrap().to_string();

    let token_res = app
        .post_json_with_cookie(
            "/api/tokens",
            &admin_cookie,
            &json!({ "description": "writebook-cli", "permission": "write" }),
        )
        .await;
    assert_eq!(token_res.status, StatusCode::CREATED);
    let token_body: Value = token_res.json();
    let admin_bearer = token_body["token"].as_str().unwrap().to_string();
    assert!(admin_bearer.starts_with("slb_"));

    // 4. Create private book via Bearer token & verify access control (403 before grant, 200 after grant)
    let book_res = app
        .post_json_with_bearer(
            "/api/books",
            &admin_bearer,
            &json!({
                "title": "Shape Up: Second Edition",
                "subtitle": "Stop Running in Circles and Ship Work that Matters",
                "author": "Ryan Singer",
                "theme": "violet",
                "published": false,
                "everyone_access": false
            }),
        )
        .await;
    assert_eq!(book_res.status, StatusCode::CREATED);
    let book: Value = book_res.json();
    let book_id = book["id"].as_str().unwrap().to_string();
    assert_eq!(book["slug"], "shape-up-second-edition");
    assert_eq!(book["theme"], "violet");

    // Guest and ungranted member receive uniform 404 on the private book (no ID oracle)
    let guest_denied = app.get(&format!("/api/books/{book_id}")).await;
    assert_eq!(guest_denied.status, StatusCode::NOT_FOUND);
    let member_denied = app
        .get_with_cookie(&format!("/api/books/{book_id}"), &member_cookie)
        .await;
    assert_eq!(member_denied.status, StatusCode::NOT_FOUND);

    // Grant reader access to member -> now member can read (200), still cannot edit (403)
    let grant_res = app
        .post_json_with_bearer(
            &format!("/api/books/{book_id}/accesses"),
            &admin_bearer,
            &json!({ "user_id": member_id, "level": "reader" }),
        )
        .await;
    assert_eq!(grant_res.status, StatusCode::OK);

    let member_allowed = app
        .get_with_cookie(&format!("/api/books/{book_id}"), &member_cookie)
        .await;
    assert_eq!(member_allowed.status, StatusCode::OK);

    let reader_edit_denied = app
        .post_json_with_cookie(
            &format!("/api/books/{book_id}/pages"),
            &member_cookie,
            &json!({ "title": "Unauthorized Edit", "body": "Nope" }),
        )
        .await;
    assert_eq!(reader_edit_denied.status, StatusCode::FORBIDDEN);

    // 5. Create section, Markdown page (with GFM + XSS/HTMX payload), and picture upload
    let section_res = app
        .post_json_with_bearer(
            &format!("/api/books/{book_id}/sections"),
            &admin_bearer,
            &json!({
                "title": "Part 1: Shaping",
                "body": "Setting boundaries before betting.",
                "section_theme": "violet"
            }),
        )
        .await;
    assert_eq!(section_res.status, StatusCode::CREATED);
    let section: Value = section_res.json();
    let section_id = section["id"].as_str().unwrap().to_string();

    let page1_res = app
        .post_json_with_bearer(
            &format!("/api/books/{book_id}/pages"),
            &admin_bearer,
            &json!({
                "title": "Principles of Shaping",
                "body": "# Shaping\n\n<script>alert('xss')</script>\n<div hx-get=\"/pwn\">evil</div>\n\n| Phase | Goal |\n| --- | --- |\n| Shape | Define appetite |\n| Bet | Commit 6 weeks |\n\nVisit [Basecamp](https://basecamp.com) and avoid [bad](javascript:alert(1))."
            }),
        )
        .await;
    assert_eq!(page1_res.status, StatusCode::CREATED);
    let page1: Value = page1_res.json();
    let page1_id = page1["id"].as_str().unwrap().to_string();
    let page1_fp = page1["fingerprint"].as_str().unwrap().to_string();

    // Verify safe Markdown rendering strips <script>, hx-get, javascript: while keeping GFM table
    let shown_leaf: Value = app
        .get_with_cookie(
            &format!("/api/books/{book_id}/leaves/{page1_id}"),
            &member_cookie,
        )
        .await
        .json();
    let rendered = shown_leaf["rendered_html"].as_str().unwrap();
    assert!(rendered.contains("<h1>Shaping</h1>"));
    assert!(rendered.contains("<table>"));
    assert!(rendered.contains("https://basecamp.com"));
    assert!(!rendered.contains("<script>"));
    assert!(!rendered.contains("hx-get"));
    assert!(!rendered.contains("javascript:"));
    assert_eq!(shown_leaf["prev_leaf_id"], section_id);
    assert_eq!(shown_leaf["edit_count"], 1);

    // Upload a picture leaf via multipart form
    let boundary = "----WritebookTestBoundary7MA4YWxkTrZu0gW";
    let mut mp_body = Vec::new();
    mp_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nBreadboard Sketch\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"caption\"\r\n\r\nFat marker breadboard diagram\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"breadboard.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    mp_body.extend_from_slice(b"\x89PNG\r\n\x1a\nfake-png-bytes");
    mp_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let pic_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/books/{book_id}/pictures"))
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(header::AUTHORIZATION, format!("Bearer {admin_bearer}"))
        .body(Body::from(mp_body))
        .unwrap();
    let pic_res = app.request(pic_req).await;
    assert_eq!(pic_res.status, StatusCode::CREATED);
    let pic: Value = pic_res.json();
    let pic_id = pic["id"].as_str().unwrap().to_string();
    let blob_id = pic["blob_id"].as_str().unwrap().to_string();
    assert_eq!(pic["image_url"], format!("/uploads/{blob_id}"));

    // Picture blob returns uniform 404 for guests while private, served safely to authorized member
    let guest_blob = app.get(&format!("/uploads/{blob_id}")).await;
    assert_eq!(guest_blob.status, StatusCode::NOT_FOUND);
    let member_blob = app
        .get_with_cookie(&format!("/uploads/{blob_id}"), &member_cookie)
        .await;
    assert_eq!(member_blob.status, StatusCode::OK);
    assert_eq!(
        member_blob
            .headers
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "image/png"
    );
    assert_eq!(
        member_blob
            .headers
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .unwrap()
            .to_str()
            .unwrap(),
        "nosniff"
    );
    assert_eq!(
        member_blob
            .headers
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap(),
        "default-src 'none'; sandbox"
    );
    assert_eq!(
        member_blob.bytes.as_ref(),
        b"\x89PNG\r\n\x1a\nfake-png-bytes"
    );

    // 6. Optimistic concurrency on update_page (409 on wrong fingerprint, 200 on matching fingerprint + edit history)
    let stale_update = app
        .patch_json_with_cookie(
            &format!("/api/books/{book_id}/pages/{page1_id}"),
            &admin_cookie,
            &json!({
                "title": "Stale Overwrite",
                "expected_fingerprint": "0000000000000000000000000000000000000000000000000000000000000000"
            }),
        )
        .await;
    assert_eq!(stale_update.status, StatusCode::CONFLICT);

    let ok_update = app
        .patch_json_with_cookie(
            &format!("/api/books/{book_id}/pages/{page1_id}"),
            &admin_cookie,
            &json!({
                "body": "# Shaping Revised\n\nFixed time, variable scope with crystal clear appetite boundaries.",
                "expected_fingerprint": page1_fp
            }),
        )
        .await;
    assert_eq!(ok_update.status, StatusCode::OK);
    let updated_page1: Value = ok_update.json();
    assert_ne!(updated_page1["fingerprint"].as_str().unwrap(), page1_fp);

    // Revision history requires auth + editor/admin permission
    let guest_edits = app
        .get(&format!("/api/books/{book_id}/leaves/{page1_id}/edits"))
        .await;
    assert_eq!(guest_edits.status, StatusCode::UNAUTHORIZED);
    let reader_edits = app
        .get_with_cookie(
            &format!("/api/books/{book_id}/leaves/{page1_id}/edits"),
            &member_cookie,
        )
        .await;
    assert_eq!(reader_edits.status, StatusCode::FORBIDDEN);

    let edits_body: Value = app
        .get_with_cookie(
            &format!("/api/books/{book_id}/leaves/{page1_id}/edits"),
            &admin_cookie,
        )
        .await
        .json();
    let edits = edits_body["edits"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0]["action"], "update");
    assert_eq!(edits[1]["action"], "create");

    // 7. O(1) fractional leaf reordering: move picture between section and page1
    let move_res = app
        .post_json_with_cookie(
            &format!("/api/books/{book_id}/leaves/moves"),
            &admin_cookie,
            &json!({
                "leaf_id": pic_id,
                "after_leaf_id": section_id,
                "before_leaf_id": page1_id
            }),
        )
        .await;
    assert_eq!(move_res.status, StatusCode::OK);

    let book_detail: Value = app
        .get_with_cookie(&format!("/api/books/{book_id}"), &admin_cookie)
        .await
        .json();
    let leaf_order: Vec<&str> = book_detail["leaves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        leaf_order,
        vec![section_id.as_str(), pic_id.as_str(), page1_id.as_str()]
    );

    // 8. Global + book-scoped FTS5 search
    let global_search: Value = app
        .get_with_cookie("/api/search?q=appetite+boundaries", &member_cookie)
        .await
        .json();
    assert_eq!(global_search["results"].as_array().unwrap().len(), 1);
    assert_eq!(global_search["results"][0]["leaf_id"], page1_id);

    let scoped_search: Value = app
        .get_with_cookie(
            &format!("/api/search?q=breadboard&book_id={book_id}"),
            &member_cookie,
        )
        .await
        .json();
    assert_eq!(scoped_search["results"].as_array().unwrap().len(), 1);
    assert_eq!(scoped_search["results"][0]["leaf_id"], pic_id);

    // Guest search cannot see private book hits
    let guest_search: Value = app.get("/api/search?q=appetite+boundaries").await.json();
    assert_eq!(guest_search["results"].as_array().unwrap().len(), 0);

    // 9. Soft-trash removes leaf from TOC and FTS5 search
    let trash_res = app
        .delete_with_cookie(
            &format!("/api/books/{book_id}/leaves/{pic_id}"),
            &admin_cookie,
        )
        .await;
    assert_eq!(trash_res.status, StatusCode::OK);

    let after_trash_book: Value = app
        .get_with_cookie(&format!("/api/books/{book_id}"), &admin_cookie)
        .await
        .json();
    assert_eq!(after_trash_book["leaves"].as_array().unwrap().len(), 2);

    let after_trash_search: Value = app
        .get_with_cookie(
            &format!("/api/search?q=breadboard&book_id={book_id}"),
            &admin_cookie,
        )
        .await
        .json();
    assert_eq!(after_trash_search["results"].as_array().unwrap().len(), 0);

    // Trashed picture blob is no longer served
    let trashed_blob = app
        .get_with_cookie(&format!("/uploads/{blob_id}"), &member_cookie)
        .await;
    assert_eq!(trashed_blob.status, StatusCode::NOT_FOUND);

    // 10. Update book (publish + re-slugify) & full-book Markdown export
    let patch_book = app
        .patch_json_with_cookie(
            &format!("/api/books/{book_id}"),
            &admin_cookie,
            &json!({ "title": "Shape Up Handbook", "published": true }),
        )
        .await;
    assert_eq!(patch_book.status, StatusCode::OK);
    let patched: Value = patch_book.json();
    assert_eq!(patched["slug"], "shape-up-handbook");
    assert_eq!(patched["published"], true);

    // Now guests can export full Markdown
    let md_res = app.get(&format!("/api/books/{book_id}/markdown")).await;
    assert_eq!(md_res.status, StatusCode::OK);
    assert_eq!(
        md_res
            .headers
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "text/markdown; charset=utf-8"
    );
    let md_text = md_res.text();
    assert!(md_text.contains("# Shape Up Handbook"));
    assert!(md_text.contains("# Part 1: Shaping"));
    assert!(md_text.contains("## Principles of Shaping"));
    assert!(md_text.contains("Fixed time, variable scope"));

    // 11. Drain background job `record_book_activity` and verify slabs-cache summary
    let drained = app.drain_jobs().await;
    assert!(drained > 0);
    let cached: Option<Value> = app
        .ctx
        .cache
        .get_json(&format!("book:{book_id}:summary"))
        .await
        .unwrap();
    let summary = cached.expect("cached book summary");
    assert_eq!(summary["book_id"], book_id);
    assert_eq!(summary["active_leaves"], 2);

    // 12. Full-stack HTML UI: Bookshelf, Book TOC, Leaf Reader, and HTMX POST /b/{book_id}/pages
    let shelf = app.get("/").await;
    assert_eq!(shelf.status, StatusCode::OK);
    let shelf_html = shelf.text();
    assert!(shelf_html.contains("37signals Press"));
    assert!(shelf_html.contains("Shape Up Handbook"));

    let toc = app.get(&format!("/b/{book_id}/shape-up-handbook")).await;
    assert_eq!(toc.status, StatusCode::OK);
    let toc_html = toc.text();
    assert!(toc_html.contains("Table of Contents"));
    assert!(toc_html.contains("Principles of Shaping"));
    assert!(toc_html.contains(&format!("/api/books/{book_id}/markdown")));

    let reader = app
        .get(&format!(
            "/b/{book_id}/shape-up-handbook/{page1_id}/principles-of-shaping"
        ))
        .await;
    assert_eq!(reader.status, StatusCode::OK);
    let reader_html = reader.text();
    assert!(reader_html.contains("<h1>Shaping Revised</h1>"));
    assert!(reader_html.contains("2 edits"));
    assert!(reader_html.contains("Part 1: Shaping"));

    let htmx_add = app
        .post_form_with_cookie(
            &format!("/b/{book_id}/pages"),
            &admin_cookie,
            "title=Betting+Table&body=Six-week+cycles+with+cooldown",
        )
        .await;
    assert_eq!(htmx_add.status, StatusCode::OK);
    let row_html = htmx_add.text();
    assert!(row_html.contains("Betting Table"));
    assert!(row_html.contains(&format!("/b/{book_id}/shape-up-handbook/")));

    // 13. PWA manifest, service worker, and OpenAPI 3.1 export
    let pwa_manifest = app.get("/manifest.webmanifest").await;
    assert_eq!(pwa_manifest.status, StatusCode::OK);
    let pwa_json: Value = pwa_manifest.json();
    assert_eq!(pwa_json["name"], "Writebook");
    assert_eq!(pwa_json["display"], "standalone");

    let sw = app.get("/sw.js").await;
    assert_eq!(sw.status, StatusCode::OK);
    assert!(sw.text().contains("writebook-v1"));

    let openapi: Value = app.get("/_slabs/openapi.json").await.json();
    assert_eq!(openapi["openapi"], "3.1.0");
    assert_eq!(openapi["info"]["title"], "writebook");
    assert_eq!(
        openapi["paths"]["/api/books"]["post"]["requestBody"]["content"]["application/json"]
            ["schema"]["required"][0],
        "title"
    );

    // 14. Multi-field Validate 422 response & transactional book audit log
    let bad_book = app
        .post_json_with_bearer(
            "/api/books",
            &admin_bearer,
            &json!({ "title": "   ", "theme": "neon" }),
        )
        .await;
    assert_eq!(bad_book.status, StatusCode::UNPROCESSABLE_ENTITY);
    let bad_book_body: Value = bad_book.json();
    assert_eq!(bad_book_body["error"], "validation_error");
    assert!(bad_book_body["fields"]["title"].is_array());
    assert!(bad_book_body["fields"]["theme"].is_array());

    let audit_res: Value = app
        .get_with_bearer(&format!("/api/books/{book_id}/audit"), &admin_bearer)
        .await
        .json();
    let audit_entries = audit_res["entries"].as_array().unwrap();
    assert_eq!(audit_entries.len(), 4);
    let audit_actions: Vec<&str> = audit_entries
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert!(audit_actions.contains(&"book.created"));
    assert!(audit_actions.contains(&"book.access_granted"));
    assert!(audit_actions.contains(&"leaf.trashed"));
    assert!(audit_actions.contains(&"book.published"));
    assert_eq!(audit_entries[0]["target_id"], book_id);
}
