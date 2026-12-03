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
        .fetch_optional(ctx.db.pool())
        .await?;

        if let Some((board_id,)) = first_board {
            return Ok(Redirect::to(&format!("/boards/{board_id}")).into_response());
        }
    }

    let styles = ctx.assets.stylesheet_urls();
    let scripts = ctx.assets.behavior_urls();

    let body = maud! {
        main class="mx-auto max-w-md px-4 py-16" {
            section class="card p-6 space-y-5" {
                header class="space-y-1" {
                    h1 class="text-xl font-semibold tracking-tight" { "🫧 Sign in to Fizzy" }
                    p class="text-sm text-muted-foreground" {
                        "Passwordless 6-character magic link code"
                        @if ctx.config.env.is_dev_or_test() {
                            " (check dev mail at "
                            a class="underline" href="/_slabs/mail" target="_blank" { "/_slabs/mail" }
                            ")"
                        }
                        "."
                    }
                }
                form class="form space-y-3"
                     hx-post="/web/magic-link"
                     hx-target="#magic-status"
                     hx-swap="innerHTML" {
                    input class="input w-full" name="email" type="email" placeholder="you@example.com" required;
                    button class="btn w-full" type="submit" { "Send Magic Code" }
                }
                div id="magic-status" class="text-sm text-muted-foreground" {}
                hr class="border-border";
                form class="form space-y-3"
                     hx-post="/web/magic-link/consume"
                     hx-target="#consume-error"
                     hx-swap="innerHTML" {
                    input class="input w-full" name="email" type="email" placeholder="you@example.com" required;
                    input class="input w-full font-mono uppercase tracking-widest" name="code" placeholder="6-character code" required;
                    input class="input w-full" name="name" placeholder="Your name (first sign-up)";
                    input class="input w-full" name="account_name" placeholder="Workspace name (first sign-up)";
                    input class="input w-full" name="join_code" placeholder="Workspace join code (joining existing workspace)";
                    button class="btn-outline w-full" type="submit" { "Verify & Enter" }
                }
                div id="consume-error" class="text-sm text-destructive" {}
            }
        }
    };

    Ok(html::document("Sign in · Fizzy", &styles, &scripts, body).into_response())
}
