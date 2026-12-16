use axum::{
    extract::State,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_icons as icons;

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
            return Ok(Redirect::to(&crate::routes::boards::show_board(&board_id)).into_response());
        }

        let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
        let icon_url = ctx.assets.url("icon.svg");
        let empty_body = maud! {
            section class="fz-panel-centered space-y-5 text-center" {
                div class="mx-auto fz-brand-mark fz-brand-mark-lg" {
                    img src=(icon_url) alt="" class="w-full h-full";
                }
                div class="space-y-1.5" {
                    h1 class="fz-signin-title" { "No boards available" }
                    p class="text-sm text-muted-foreground" {
                        "Your account does not have access to any boards in this workspace yet."
                    }
                }
                form method="post" action=(crate::routes::web::sign_out_form()) hx-post=(crate::routes::web::sign_out_form()) {
                    button class="fz-btn w-full py-2.5" type="submit" {
                        (icons::logout(""))
                        span { "Sign out" }
                    }
                }
            }
        };
        return Ok((
            jar,
            crate::discovered_slabs::_layout::auth(
                &ctx,
                "No boards · Fizzy",
                flash.as_ref(),
                empty_body,
            ),
        )
            .into_response());
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let icon_url = ctx.assets.url("icon.svg");

    let body = maud! {
        section class="fz-panel-centered space-y-6" {
            header class="text-center space-y-3" {
                div class="mx-auto fz-brand-mark fz-brand-mark-lg" {
                    img src=(icon_url) alt="" class="w-full h-full";
                }
                div class="space-y-1.5" {
                    h1 class="fz-signin-title" { "Sign in to Fizzy" }
                    p class="text-sm text-muted-foreground" {
                        "Enter your email to get a 6-digit sign-in code."
                        @if ctx.config.env.is_dev_or_test() {
                            " · "
                            a class="font-semibold underline underline-offset-4"
                              href="/_slabs/mail"
                              target="_blank" { "Open Dev Mail" }
                        }
                    }
                }
            }

            @if crate::is_demo_mode() {
                div class="fz-demo-box space-y-3 text-center" {
                    p class="text-xs font-medium text-foreground" {
                        "Explore this live instance with the locked read-only demo workspace. No email required."
                    }
                    form method="post" action=(crate::routes::auth::demo_sign_in()) {
                        button class="fz-btn fz-btn-reversed w-full" type="submit" {
                            span { "Enter Read-Only Demo" }
                            (icons::arrow_right(""))
                        }
                    }
                }
            }

            div class="space-y-3" {
                form class="space-y-3"
                     method="post"
                     action=(crate::routes::web::request_magic_link_form())
                     hx-post=(crate::routes::web::request_magic_link_form())
                     hx-target="#magic-status"
                     hx-swap="innerHTML"
                     data-swap-errors="429" {
                    label class="block space-y-1.5" {
                        span class="sr-only" { "Email address" }
                        input class="fz-input"
                              name="email"
                              type="email"
                              placeholder="Enter your email address…"
                              autocomplete="email"
                              autofocus
                              required;
                    }
                    div class="flex justify-center" {
                        button class="fz-btn fz-btn-link w-full py-2.5 text-base" type="submit" {
                            span { "Let's go" }
                            (icons::arrow_right(""))
                        }
                    }
                }
                div id="magic-status" class="text-center text-xs text-muted-foreground min-h-[1rem]" {}
            }

            div class="fz-divider fz-divider-fade" {
                span class="text-[0.6875rem] font-bold uppercase tracking-wider text-muted-foreground" {
                    "Check your email"
                }
            }

            div class="space-y-3" {
                label for="magic-code" class="block text-center text-xs text-muted-foreground" {
                    "Enter the code we emailed you."
                }
                form class="space-y-3"
                     method="post"
                     action=(crate::routes::web::consume_magic_link_form())
                     hx-post=(crate::routes::web::consume_magic_link_form())
                     hx-target="#consume-error"
                     hx-swap="innerHTML"
                     data-swap-errors="401,403,429" {
                    input class="fz-input"
                          name="email"
                          type="email"
                          placeholder="you@example.com"
                          autocomplete="email"
                          required;
                    input class="fz-input fz-input-code"
                          id="magic-code"
                          name="code"
                          type="text"
                          inputmode="numeric"
                          placeholder="••••••"
                          maxlength="6"
                          autocomplete="one-time-code"
                          spellcheck="false"
                          required;

                    details class="fz-setup-details" {
                        summary { "First time here? Optional workspace setup" }
                        div class="mt-3 space-y-2.5" {
                            input class="fz-input text-sm"
                                  name="name"
                                  placeholder="Your name (first sign-up)";
                            input class="fz-input text-sm"
                                  name="account_name"
                                  placeholder="Workspace name (first sign-up)";
                            input class="fz-input text-sm font-mono"
                                  name="join_code"
                                  placeholder="Workspace join code (joining existing)";
                        }
                    }

                    button class="fz-btn w-full py-2.5" type="submit" {
                        (icons::lock(""))
                        span { "Verify & Enter Fizzy" }
                    }
                }
                div id="consume-error" class="text-center text-xs font-semibold text-destructive" {}
            }
        }
    };

    Ok((
        jar,
        crate::discovered_slabs::_layout::auth(&ctx, "Sign in · Fizzy", flash.as_ref(), body),
    )
        .into_response())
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
        assert!(html.contains(r#"for="magic-code""#));
        assert!(html.contains(r#"id="magic-code" name="code" type="text" inputmode="numeric""#));
        assert!(html.contains(r#"autocomplete="one-time-code""#));
        assert!(html.contains(r#"<meta name="robots" content="noindex, follow">"#));
        assert!(!html.contains(r#"rel="canonical""#));
        assert!(html.contains(r#"rel="apple-touch-icon""#));
        assert!(html.contains(r#"rel="manifest" href="/manifest.webmanifest""#));
        assert!(html.contains(r#"data-swap-errors="401,403,429""#));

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

        // Signed-in user with zero accessible boards sees signed-in empty state instead of guest sign-in
        sqlx::query("DELETE FROM boards WHERE id = ?")
            .bind(&board_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        let no_boards = app.get_with_cookie("/", &cookie).await;
        assert_eq!(no_boards.status, StatusCode::OK);
        let empty_html = no_boards.text();
        assert!(empty_html.contains("No boards available"));
        assert!(empty_html.contains("/web/sign-out"));
        assert!(!empty_html.contains("Sign in to Fizzy"));
    }
}
