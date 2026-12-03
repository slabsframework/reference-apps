use axum::{
    extract::State,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("rooms.show_home")
        .summary("Hypermedia entry page (Tailwind v4 + Basecoat shadcn + HTMX + Alpine)")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let styles = ctx.assets.stylesheet_urls();
    let scripts = ctx.assets.behavior_urls();

    // slabs:allow-scan: accounts is a single-row singleton table
    let account: Option<(String, String)> = sqlx::query_as("SELECT id, name FROM accounts LIMIT 1")
        .fetch_optional(ctx.db.reader())
        .await?;

    let Some((_account_id, account_name)) = account else {
        let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
        let body = maud! {
            main class="mx-auto max-w-md px-4 py-16 space-y-4" {
                (html::flash_banner(flash.as_ref()))
                section class="card p-6 space-y-4" {
                    header class="space-y-1" {
                        h1 class="text-xl font-semibold tracking-tight" { "🔥 Set up Campfire on Slabs" }
                        p class="text-sm text-muted-foreground" {
                            "First-run setup creates your workspace, admin account, and #General room in one SQLite transaction."
                        }
                    }
                    form class="form space-y-3"
                         hx-post="/web/setup"
                         hx-target="#setup-error"
                         hx-swap="innerHTML" {
                        input class="input w-full" name="account_name" placeholder="Workspace name (e.g. 37signals)" required;
                        input class="input w-full" name="admin_name" placeholder="Your name" required;
                        input class="input w-full" name="admin_handle" placeholder="Handle (e.g. dhh)" required;
                        input class="input w-full" name="admin_email" type="email" placeholder="Email" required;
                        input class="input w-full" name="password" type="password" placeholder="Password (min 8 chars)" required;
                        button class="btn w-full" type="submit" { "Create Workspace" }
                        div id="setup-error" class="text-sm text-destructive" {}
                    }
                }
            }
        };
        return Ok((
            jar,
            html::document("Setup · Campfire", &styles, &scripts, body),
        )
            .into_response());
    };

    if let Some(session) = ctx.auth.optional_session(&jar).await? {
        let first_room: Option<(String,)> = sqlx::query_as(
            "SELECT r.id FROM rooms r
             JOIN memberships m ON m.room_id = r.id
             JOIN users u ON u.id = m.user_id
             WHERE m.user_id = ? AND r.account_id = u.account_id
             ORDER BY r.created_at ASC
             LIMIT 1",
        )
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;

        if let Some((room_id,)) = first_room {
            return Ok(Redirect::to(&format!("/rooms/{room_id}")).into_response());
        }
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let body = maud! {
        main class="mx-auto max-w-md px-4 py-16 space-y-6" {
            (html::flash_banner(flash.as_ref()))
            section class="card p-6 space-y-4" {
                h1 class="text-xl font-semibold tracking-tight" { "🔥 Sign in to " (account_name) }
                form class="form space-y-3"
                     hx-post="/web/sign-in"
                     hx-target="#auth-error"
                     hx-swap="innerHTML" {
                    input class="input w-full" name="email" type="email" placeholder="Email" required;
                    input class="input w-full" name="password" type="password" placeholder="Password" required;
                    button class="btn w-full" type="submit" { "Sign In" }
                    div id="auth-error" class="text-sm text-destructive" {}
                }
            }
            section class="card p-6 space-y-4" {
                h2 class="text-lg font-semibold tracking-tight" { "Join workspace" }
                form class="form space-y-3"
                     hx-post="/web/sign-up"
                     hx-target="#auth-error"
                     hx-swap="innerHTML" {
                    input class="input w-full" name="join_code" placeholder="Ask your workspace admin for a join code" required;
                    input class="input w-full" name="name" placeholder="Name" required;
                    input class="input w-full" name="handle" placeholder="Handle" required;
                    input class="input w-full" name="email" type="email" placeholder="Email" required;
                    input class="input w-full" name="password" type="password" placeholder="Password (min 8 chars)" required;
                    button class="btn-outline w-full" type="submit" { "Create Account" }
                }
            }
        }
    };

    Ok((
        jar,
        html::document(
            &format!("Sign in · {account_name}"),
            &styles,
            &scripts,
            body,
        ),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn home_renders_setup_wizard_with_basecoat_htmx_alpine() {
        let app = crate::test_app().await;
        let res = app.get("/").await;
        assert_eq!(res.status, StatusCode::OK);
        let body = res.text();
        assert!(body.contains("Set up Campfire on Slabs"));
        assert!(body.contains("/_slabs/vendor/basecoat.min.css"));
        assert!(body.contains("/_slabs/vendor/htmx.min.js"));
        assert!(body.contains("/_slabs/vendor/alpine.min.js"));
    }

    #[tokio::test]
    async fn unauthenticated_home_never_leaks_workspace_join_code() {
        let app = crate::test_app().await;
        let setup: Value = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Secret HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await
            .json();
        let join_code = setup["join_code"].as_str().expect("join_code");

        let res = app.get("/").await;
        assert_eq!(res.status, StatusCode::OK);
        let body = res.text();
        assert!(
            !body.contains(join_code),
            "unauthenticated GET / must never leak workspace join_code"
        );
        assert!(body.contains("Ask your workspace admin for a join code"));
    }
}
