use axum::{
    extract::{Path, State},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/uploads/{blob_id}", handle)
        .name("uploads.download_file")
        .summary(
            "Serve a scoped blob via authorized session or purpose-bound expiring signed token with XSS-safe headers",
        )
}

#[derive(Debug, Deserialize)]
pub struct QueryParams {
    pub token: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(blob_id): Path<String>,
    SlabQuery(params): SlabQuery<QueryParams>,
) -> SlabResult<Response> {
    if let Some(token) = params.token.as_deref() {
        let signed_blob_id: String = ctx.auth.verify_token("blob_download", token)?;
        if signed_blob_id != blob_id {
            return Err(SlabError::unauthorized(
                "signed token does not match requested blob",
            ));
        }
    } else {
        let session = ctx.auth.require_session(&jar).await?;

        let attached_access: Option<(i64,)> = sqlx::query_as(
            "SELECT 1
             FROM messages msg
             JOIN rooms r ON r.id = msg.room_id
             JOIN users u ON u.id = ?
             LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
             WHERE msg.attachment_blob_id = ?
               AND r.account_id = u.account_id
               AND (r.kind = 'open' OR m.id IS NOT NULL)
             LIMIT 1",
        )
        .bind(&session.user_id)
        .bind(&blob_id)
        .fetch_optional(ctx.db.reader())
        .await?;

        let authorized = if attached_access.is_some() {
            true
        } else {
            let owner_access: Option<(i64,)> = sqlx::query_as(
                "SELECT 1
                 FROM upload_owners uo
                 JOIN users u ON u.id = ?
                 WHERE uo.blob_id = ?
                   AND uo.account_id = u.account_id
                   AND (uo.user_id = u.id OR u.role = 'admin')
                 LIMIT 1",
            )
            .bind(&session.user_id)
            .bind(&blob_id)
            .fetch_optional(ctx.db.reader())
            .await?;
            owner_access.is_some()
        };

        if !authorized {
            return Err(SlabError::not_found("blob not found"));
        }
    }

    let Some((meta, body)) = ctx
        .storage
        .scoped("campfire_upload")
        .get_stream(&blob_id)
        .await?
    else {
        return Err(SlabError::not_found("blob not found"));
    };

    Ok(meta.into_safe_stream_response(body, true))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};
    use std::time::Duration;

    async fn upload_bytes(
        app: &slabs::test::TestApp,
        cookie: &str,
        filename: &str,
        content_type: &str,
        body: &[u8],
    ) -> Value {
        let boundary = "----CampfireTestBoundary";
        let mut payload = Vec::new();
        payload.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
            )
            .as_bytes(),
        );
        payload.extend_from_slice(body);
        payload.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/uploads")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(header::COOKIE, cookie)
            .body(Body::from(payload))
            .unwrap();
        let res = app.request(req).await;
        assert_eq!(res.status, StatusCode::CREATED);
        res.json()
    }

    #[tokio::test]
    async fn scoped_upload_and_authenticated_download_roundtrip() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Files",
                    "admin_name": "Sam",
                    "admin_handle": "sam",
                    "admin_email": "sam@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();

        let uploaded = upload_bytes(&app, &cookie, "notes.txt", "text/plain", b"hello slabs").await;
        let blob_id = uploaded["id"].as_str().unwrap();

        let dl = app
            .get_with_cookie(&format!("/uploads/{blob_id}"), &cookie)
            .await;
        assert_eq!(dl.status, StatusCode::OK);
        assert_eq!(dl.text(), "hello slabs");
        assert_eq!(
            dl.headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );

        // Signed expiring token allows download without a session cookie
        let token = app
            .ctx
            .auth
            .sign_token("blob_download", &blob_id, Duration::from_hours(1))
            .unwrap();
        let signed_dl = app.get(&format!("/uploads/{blob_id}?token={token}")).await;
        assert_eq!(signed_dl.status, StatusCode::OK);
        assert_eq!(signed_dl.text(), "hello slabs");

        // Wrong-purpose token is rejected with 401
        let wrong_purpose = app
            .ctx
            .auth
            .sign_token("other_purpose", &blob_id, Duration::from_hours(1))
            .unwrap();
        let rejected = app
            .get(&format!("/uploads/{blob_id}?token={wrong_purpose}"))
            .await;
        assert_eq!(rejected.status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn svg_upload_is_forced_to_attachment_with_sandbox_csp() {
        let app = crate::test_app().await;
        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "XSS Check",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();

        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
        let uploaded = upload_bytes(&app, &cookie, "evil.svg", "image/svg+xml", svg).await;
        let blob_id = uploaded["id"].as_str().unwrap();

        let dl = app
            .get_with_cookie(&format!("/uploads/{blob_id}"), &cookie)
            .await;
        assert_eq!(dl.status, StatusCode::OK);
        let cd = dl
            .headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            cd.starts_with("attachment;"),
            "SVG must never be served inline; got Content-Disposition: {cd}"
        );
        assert_eq!(
            dl.headers
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some("default-src 'none'; sandbox")
        );
        assert_eq!(
            dl.headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
    }

    #[tokio::test]
    async fn download_blocks_idor_and_framework_bug_report_blobs() {
        let app = crate::test_app().await;
        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Vault",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let join_code = setup["join_code"].as_str().unwrap();

        // Create a closed room only Alice is a member of
        let closed_room: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &admin_cookie,
                &json!({ "name": "Secret", "kind": "closed" }),
            )
            .await
            .json();
        let closed_room_id = closed_room["id"].as_str().unwrap();

        // Sign up regular member Bob (not in closed room)
        let bob_res = app
            .post_json(
                "/api/auth/sign-up",
                &json!({
                    "join_code": join_code,
                    "name": "Bob",
                    "handle": "bob",
                    "email": "bob@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let bob_cookie = bob_res.session_cookie().unwrap();

        // Alice uploads a file and attaches it to the closed room
        let secret_upload = upload_bytes(
            &app,
            &admin_cookie,
            "secret.txt",
            "text/plain",
            b"top secret",
        )
        .await;
        let secret_blob_id = secret_upload["id"].as_str().unwrap();

        let post_res = app
            .post_json_with_cookie(
                &format!("/api/rooms/{closed_room_id}/messages"),
                &admin_cookie,
                &json!({ "body": "classified", "attachment_blob_id": secret_blob_id }),
            )
            .await;
        assert_eq!(post_res.status, StatusCode::CREATED);

        // Bob cannot download Alice's closed-room attachment (IDOR blocked)
        let idor_dl = app
            .get_with_cookie(&format!("/uploads/{secret_blob_id}"), &bob_cookie)
            .await;
        assert_eq!(idor_dl.status, StatusCode::NOT_FOUND);

        // Bob cannot attach Alice's blob to an open room message
        let open_room_id = setup["general_room_id"].as_str().unwrap();
        let hijack_attach = app
            .post_json_with_cookie(
                &format!("/api/rooms/{open_room_id}/messages"),
                &bob_cookie,
                &json!({ "body": "stealing attachment", "attachment_blob_id": secret_blob_id }),
            )
            .await;
        assert_eq!(hijack_attach.status, StatusCode::FORBIDDEN);

        // Framework bug_report scoped blob cannot be downloaded even by an admin
        let bug_blob = app
            .ctx
            .storage
            .put_scoped(
                "bug_report",
                "screenshot.png",
                Some("image/png"),
                b"pngdata",
            )
            .await
            .unwrap();
        let bug_dl = app
            .get_with_cookie(&format!("/uploads/{}", bug_blob.id), &admin_cookie)
            .await;
        assert_eq!(bug_dl.status, StatusCode::NOT_FOUND);

        // Unattached upload owned by Bob: Alice (admin) can download until demoted in users.role
        let bob_upload = upload_bytes(&app, &bob_cookie, "draft.txt", "text/plain", b"draft").await;
        let bob_blob_id = bob_upload["id"].as_str().unwrap();

        let admin_dl = app
            .get_with_cookie(&format!("/uploads/{bob_blob_id}"), &admin_cookie)
            .await;
        assert_eq!(admin_dl.status, StatusCode::OK);

        let admin_id = setup["admin_user_id"].as_str().unwrap();
        sqlx::query("UPDATE users SET role = 'member' WHERE id = ?")
            .bind(admin_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let demoted_dl = app
            .get_with_cookie(&format!("/uploads/{bob_blob_id}"), &admin_cookie)
            .await;
        assert_eq!(demoted_dl.status, StatusCode::NOT_FOUND);
    }
}
