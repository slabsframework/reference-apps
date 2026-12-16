use axum::{
    extract::State,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::{_icons, _layout};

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
            section class="cf-nametag" {
                div class="cf-nametag-inner" {
                    header class="cf-auth-header" {
                        (_layout::flame_badge(true))
                        h1 class="cf-auth-title" { "Set up Campfire on Slabs" }
                        p class="cf-auth-subtitle" {
                            "Create your team's workspace, admin account, and General room in a single SQLite transaction."
                        }
                    }
                    form class="space-y-3.5"
                         method="post"
                         action=(crate::routes::web::setup_form())
                         hx-post=(crate::routes::web::setup_form())
                         hx-target="#setup-error"
                         hx-swap="innerHTML" {
                        div {
                            label class="cf-field-label" for="account_name" { "Workspace" }
                            label class="cf-input-actor" {
                                (_icons::messages_add("cf-input-actor-icon"))
                                input id="account_name" class="cf-input" name="account_name" placeholder="Workspace name (e.g. 37signals)" required;
                            }
                        }
                        div class="grid grid-cols-1 sm:grid-cols-2 gap-3" {
                            div {
                                label class="cf-field-label" for="admin_name" { "Your name" }
                                label class="cf-input-actor" {
                                    (_icons::person("cf-input-actor-icon"))
                                    input id="admin_name" class="cf-input" name="admin_name" placeholder="Your name" required;
                                }
                            }
                            div {
                                label class="cf-field-label" for="admin_handle" { "Handle" }
                                label class="cf-input-actor" {
                                    (_icons::person("cf-input-actor-icon"))
                                    input id="admin_handle" class="cf-input" name="admin_handle" placeholder="Handle (e.g. dhh)" required;
                                }
                            }
                        }
                        div {
                            label class="cf-field-label" for="admin_email" { "Email address" }
                            label class="cf-input-actor" {
                                (_icons::email("cf-input-actor-icon"))
                                input id="admin_email" class="cf-input" name="admin_email" type="email" placeholder="you@company.com" required;
                            }
                        }
                        div {
                            label class="cf-field-label" for="password" { "Password" }
                            label class="cf-input-actor" {
                                (_icons::password("cf-input-actor-icon"))
                                input id="password" class="cf-input" name="password" type="password" placeholder="Password (min 8 chars)" required;
                            }
                        }
                        div class="pt-2 flex justify-center" {
                            button class="cf-btn cf-btn-reversed w-full" type="submit" {
                                span { "Create Workspace" }
                                (_icons::arrow_right("cf-icon-sm"))
                            }
                        }
                        div id="setup-error" class="cf-auth-error" {}
                    }
                }
            }
        };
        return Ok((
            jar,
            _layout::auth(&ctx, "Setup · Campfire", flash.as_ref(), body),
        )
            .into_response());
    };

    if let Some(session) = ctx.auth.optional_session(&jar).await? {
        let first_room: Option<(String,)> = sqlx::query_as(
            "SELECT r.id FROM rooms r
             JOIN users u ON u.id = ?
             LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
             WHERE r.account_id = u.account_id
               AND (r.kind = 'open' OR m.id IS NOT NULL)
             ORDER BY r.created_at ASC
             LIMIT 1",
        )
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;

        if let Some((room_id,)) = first_room {
            return Ok(Redirect::to(&crate::routes::rooms::show_room(&room_id)).into_response());
        }
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let body = maud! {
        section class="cf-panel cf-shadow" {
            header class="cf-auth-header" {
                (_layout::flame_badge(true))
                h1 class="cf-auth-title" { "Sign in to " (account_name) }
                p class="cf-auth-subtitle" {
                    "Pick up right where your team left off."
                }
            }
            @if crate::is_demo_mode() {
                div class="cf-demo-box space-y-3" {
                    p class="text-xs font-medium text-muted-foreground" {
                        "Explore this live instance with the locked read-only demo account."
                    }
                    form method="post" action=(crate::routes::auth::demo_sign_in()) {
                        button class="cf-btn cf-btn-reversed w-full" type="submit" {
                            span { "Enter Read-Only Demo" }
                            (_icons::arrow_right("cf-icon-sm"))
                        }
                    }
                }
            }
            form class="space-y-3.5"
                 method="post"
                 action=(crate::routes::web::sign_in_form())
                 hx-post=(crate::routes::web::sign_in_form())
                 hx-target="#auth-error"
                 hx-swap="innerHTML" {
                div {
                    label class="cf-field-label" for="signin_email" { "Email" }
                    label class="cf-input-actor" {
                        (_icons::email("cf-input-actor-icon"))
                        input id="signin_email" class="cf-input" name="email" type="email" autocomplete="username" placeholder="you@company.com" required;
                    }
                }
                div {
                    label class="cf-field-label" for="signin_password" { "Password" }
                    label class="cf-input-actor" {
                        (_icons::password("cf-input-actor-icon"))
                        input id="signin_password" class="cf-input" name="password" type="password" autocomplete="current-password" placeholder="Password" required;
                    }
                }
                div class="pt-2 flex justify-center" {
                    button class="cf-btn cf-btn-reversed w-full" type="submit" {
                        span { "Sign In" }
                        (_icons::arrow_right("cf-icon-sm"))
                    }
                }
                div id="auth-error" class="cf-auth-error" {}
            }
        }
        section class="cf-panel cf-panel-compact space-y-4" {
            header class="space-y-0.5" {
                h2 class="text-base font-bold tracking-tight" { "Join workspace" }
                p class="text-xs text-muted-foreground" { "New here? Enter your invite code to join the conversation." }
            }
            form class="space-y-3"
                 method="post"
                 action=(crate::routes::web::sign_up_form())
                 hx-post=(crate::routes::web::sign_up_form())
                 hx-target="#signup-error"
                 hx-swap="innerHTML" {
                label class="cf-input-actor" {
                    (_icons::key("cf-input-actor-icon"))
                    input class="cf-input" name="join_code" aria-label="Workspace join code" placeholder="Ask your workspace admin for a join code" required;
                }
                div class="grid grid-cols-1 sm:grid-cols-2 gap-3" {
                    label class="cf-input-actor" {
                        (_icons::person("cf-input-actor-icon"))
                        input class="cf-input" name="name" aria-label="Your name" placeholder="Name" required;
                    }
                    label class="cf-input-actor" {
                        (_icons::person("cf-input-actor-icon"))
                        input class="cf-input" name="handle" aria-label="Handle" placeholder="Handle" required;
                    }
                }
                label class="cf-input-actor" {
                    (_icons::email("cf-input-actor-icon"))
                    input class="cf-input" name="email" type="email" aria-label="Email address" placeholder="Email" required;
                }
                label class="cf-input-actor" {
                    (_icons::password("cf-input-actor-icon"))
                    input class="cf-input" name="password" type="password" aria-label="Password" placeholder="Password (min 8 chars)" required;
                }
                button class="cf-btn w-full" type="submit" {
                    span { "Create Account" }
                    (_icons::arrow_right("cf-icon-sm"))
                }
                div id="signup-error" class="cf-auth-error" {}
            }
        }
    };

    Ok((
        jar,
        _layout::auth(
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
        assert!(body.contains("name=\"robots\" content=\"noindex, nofollow\""));
        assert!(!body.contains("rel=\"canonical\""));
        assert!(body.contains("rel=\"icon\""));
        assert!(body.contains("rel=\"apple-touch-icon\""));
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
        assert!(body.contains("method=\"post\" action=\"/web/sign-in\""));
        assert!(body.contains("method=\"post\" action=\"/web/sign-up\""));
        assert!(body.contains("hx-target=\"#signup-error\""));
        assert!(body.contains("id=\"signup-error\""));
    }
}
