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
    // slabs:allow-scan: accounts is a single-row singleton table
    let account: Option<(String, String)> = sqlx::query_as("SELECT id, name FROM accounts LIMIT 1")
        .fetch_optional(ctx.db.reader())
        .await?;

    let Some((_account_id, account_name)) = account else {
        let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
        let body = maud! {
            section class="cf-auth-sheet space-y-6" {
                header class="flex flex-col items-center text-center space-y-3" {
                    (crate::discovered_slabs::_layout::flame_badge(true))
                    div class="space-y-1.5" {
                        h1 class="text-2xl font-bold tracking-tight" { "Set up Campfire on Slabs" }
                        p class="text-sm text-muted-foreground leading-relaxed" {
                            "Create your team's workspace, admin account, and #General room in a single SQLite transaction."
                        }
                    }
                }
                form class="space-y-3.5"
                     hx-post="/web/setup"
                     hx-target="#setup-error"
                     hx-swap="innerHTML" {
                    div {
                        label class="cf-field-label" for="account_name" { "Workspace" }
                        input id="account_name" class="cf-input" name="account_name" placeholder="Workspace name (e.g. 37signals)" required;
                    }
                    div class="grid grid-cols-1 sm:grid-cols-2 gap-3" {
                        div {
                            label class="cf-field-label" for="admin_name" { "Your name" }
                            input id="admin_name" class="cf-input" name="admin_name" placeholder="Your name" required;
                        }
                        div {
                            label class="cf-field-label" for="admin_handle" { "Handle" }
                            input id="admin_handle" class="cf-input" name="admin_handle" placeholder="Handle (e.g. dhh)" required;
                        }
                    }
                    div {
                        label class="cf-field-label" for="admin_email" { "Email address" }
                        input id="admin_email" class="cf-input" name="admin_email" type="email" placeholder="you@company.com" required;
                    }
                    div {
                        label class="cf-field-label" for="password" { "Password" }
                        input id="password" class="cf-input" name="password" type="password" placeholder="Password (min 8 chars)" required;
                    }
                    div class="pt-1" {
                        button class="cf-btn-primary" type="submit" { "Create Workspace" }
                    }
                    div id="setup-error" class="text-center text-sm font-medium text-destructive empty:hidden" {}
                }
            }
        };
        return Ok((
            jar,
            crate::discovered_slabs::_layout::auth(&ctx, "Setup · Campfire", flash.as_ref(), body),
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
        section class="cf-auth-sheet space-y-6" {
            header class="flex flex-col items-center text-center space-y-3" {
                (crate::discovered_slabs::_layout::flame_badge(true))
                div class="space-y-1" {
                    h1 class="text-2xl font-bold tracking-tight" { "Sign in to " (account_name) }
                    p class="text-sm text-muted-foreground" {
                        "Pick up right where your team left off."
                    }
                }
            }
            @if crate::is_demo_mode() {
                div class="rounded-xl border border-amber-500/35 bg-amber-500/10 p-4 space-y-3 text-center" {
                    p class="text-xs font-medium text-amber-900 dark:text-amber-200" {
                        "Explore this live instance with the locked read-only demo account."
                    }
                    form method="post" action="/web/demo-sign-in" {
                        button class="cf-btn-primary" type="submit" { "Enter Read-Only Demo →" }
                    }
                }
            }
            form class="space-y-3.5"
                 hx-post="/web/sign-in"
                 hx-target="#auth-error"
                 hx-swap="innerHTML" {
                div {
                    label class="cf-field-label" for="signin_email" { "Email" }
                    input id="signin_email" class="cf-input" name="email" type="email" placeholder="you@company.com" required;
                }
                div {
                    label class="cf-field-label" for="signin_password" { "Password" }
                    input id="signin_password" class="cf-input" name="password" type="password" placeholder="Password" required;
                }
                div class="pt-1" {
                    button class="cf-btn-primary" type="submit" { "Sign In" }
                }
                div id="auth-error" class="text-center text-sm font-medium text-destructive empty:hidden" {}
            }
        }
        section class="cf-auth-sheet cf-auth-sheet-compact space-y-4" {
            header class="space-y-0.5" {
                h2 class="text-base font-bold tracking-tight" { "Join workspace" }
                p class="text-xs text-muted-foreground" { "New here? Enter your invite code to join the conversation." }
            }
            form class="space-y-3"
                 hx-post="/web/sign-up"
                 hx-target="#auth-error"
                 hx-swap="innerHTML" {
                input class="cf-input" name="join_code" placeholder="Ask your workspace admin for a join code" required;
                div class="grid grid-cols-1 sm:grid-cols-2 gap-3" {
                    input class="cf-input" name="name" placeholder="Name" required;
                    input class="cf-input" name="handle" placeholder="Handle" required;
                }
                input class="cf-input" name="email" type="email" placeholder="Email" required;
                input class="cf-input" name="password" type="password" placeholder="Password (min 8 chars)" required;
                button class="cf-btn-secondary" type="submit" { "Create Account" }
            }
        }
    };

    Ok((
        jar,
        crate::discovered_slabs::_layout::auth(
            &ctx,
            &format!("Sign in · {account_name}"),
            flash.as_ref(),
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
        assert!(body.contains("data-theme=\"system\""));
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
