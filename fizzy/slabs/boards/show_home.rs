use axum::{
    extract::State,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("boards.show_home")
        .summary("Hypermedia entry page (Tailwind v4 + Basecoat shadcn + HTMX + Alpine)")
        .public()
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    if let Some(session) = ctx.auth.optional_session(&jar).await? {
        let first_board: Option<(String,)> = sqlx::query_as(
            "SELECT b.id FROM boards b
             JOIN users u ON u.id = ?
             LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
             WHERE b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)
             ORDER BY b.created_at ASC
             LIMIT 1",
        )
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?;

        if let Some((board_id,)) = first_board {
            return Ok(Redirect::to(&format!("/boards/{board_id}")).into_response());
        }
    }

    let body = maud! {
        section class="fz-auth-card" {
            div class="fz-rainbow-bar" {}
            div class="p-7 sm:p-8 space-y-6" {
                header class="text-center space-y-2.5" {
                    div class="mx-auto fz-bubble-mark" aria-hidden="true" { "🫧" }
                    div class="space-y-1" {
                        h1 class="text-2xl font-bold tracking-tight" { "Sign in to Fizzy" }
                        p class="text-sm text-muted-foreground" {
                            "Passwordless 6-character magic code"
                            @if ctx.config.env.is_dev_or_test() {
                                " · "
                                a class="font-medium underline underline-offset-4 hover:text-foreground"
                                  href="/_slabs/mail"
                                  target="_blank" { "Open Dev Mail" }
                            }
                        }
                    }
                }

                @if crate::is_demo_mode() {
                    div class="rounded-xl border border-amber-500/35 bg-amber-500/10 p-4 space-y-3 text-center" {
                        p class="text-xs font-medium text-amber-900 dark:text-amber-200" {
                            "Explore this live instance with the locked read-only demo account — no email required."
                        }
                        form method="post" action="/web/demo-sign-in" {
                            button class="btn w-full rounded-full font-semibold cursor-pointer" type="submit" {
                                "Enter Read-Only Demo →"
                            }
                        }
                    }
                }

                div class="space-y-3" {
                    div class="flex items-center gap-2" {
                        span class="fz-step-badge" { "Step 1" }
                        span class="text-xs font-medium text-muted-foreground" { "Send a sign-in code to your inbox" }
                    }
                    form class="form space-y-2.5"
                         hx-post="/web/magic-link"
                         hx-target="#magic-status"
                         hx-swap="innerHTML" {
                        input class="input w-full rounded-xl"
                              name="email"
                              type="email"
                              placeholder="you@example.com"
                              autocomplete="email"
                              required;
                        button class="btn w-full rounded-full font-semibold cursor-pointer" type="submit" {
                            "Send Magic Code"
                        }
                    }
                    div id="magic-status" class="text-xs text-muted-foreground min-h-[1rem]" {}
                }

                div class="relative flex items-center" {
                    div class="flex-1 border-t border-border" {}
                    span class="px-3 text-[0.6875rem] font-semibold uppercase tracking-wider text-muted-foreground" {
                        "Then enter your code"
                    }
                    div class="flex-1 border-t border-border" {}
                }

                div class="space-y-3" {
                    div class="flex items-center gap-2" {
                        span class="fz-step-badge" { "Step 2" }
                        span class="text-xs font-medium text-muted-foreground" { "Verify your 6-character code" }
                    }
                    form class="form space-y-3"
                         hx-post="/web/magic-link/consume"
                         hx-target="#consume-error"
                         hx-swap="innerHTML" {
                        input class="input w-full rounded-xl"
                              name="email"
                              type="email"
                              placeholder="you@example.com"
                              autocomplete="email"
                              required;
                        input class="input w-full rounded-xl py-2.5 text-center font-mono text-lg font-semibold uppercase tracking-[0.35em]"
                              name="code"
                              placeholder="A1B2C3"
                              maxlength="6"
                              autocomplete="one-time-code"
                              required;
                        div class="rounded-xl border border-border bg-muted/50 p-3.5 space-y-2.5" {
                            p class="text-[0.6875rem] font-semibold uppercase tracking-wider text-muted-foreground" {
                                "First time here? Optional setup"
                            }
                            input class="input w-full rounded-lg text-sm"
                                  name="name"
                                  placeholder="Your name (first sign-up)";
                            input class="input w-full rounded-lg text-sm"
                                  name="account_name"
                                  placeholder="Workspace name (first sign-up)";
                            input class="input w-full rounded-lg text-sm font-mono"
                                  name="join_code"
                                  placeholder="Workspace join code (joining existing)";
                        }
                        button class="btn-outline w-full rounded-full font-semibold cursor-pointer" type="submit" {
                            "Verify & Enter Fizzy"
                        }
                    }
                    div id="consume-error" class="text-xs font-medium text-destructive" {}
                }
            }
        }
    };

    Ok(crate::discovered_slabs::_layout::auth(&ctx, "Sign in · Fizzy", body).into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_sign_in_for_guests_and_redirects_authenticated_users_to_board() {
        let app = crate::test_app().await;

        let guest = app.get("/").await;
        assert_eq!(guest.status, StatusCode::OK);
        let html = guest.text();
        assert!(html.contains("Sign in to Fizzy"));
        assert!(html.contains("/web/magic-link"));

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "home@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let auth_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "home@example.com", "code": code, "name": "Home" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let authed = app.get_with_cookie("/", &cookie).await;
        assert_eq!(authed.status, StatusCode::SEE_OTHER);
        assert_eq!(
            authed.headers.get(header::LOCATION).unwrap(),
            &format!("/boards/{board_id}")
        );
    }
}
