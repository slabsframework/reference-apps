use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/magic-link", handle)
        .name("web.request_magic_link_form")
        .summary("Issue and email a 6-digit sign-in code from the form")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();
    let mut v = Validate::new();
    v.email("email", &email);
    if !v.is_empty() {
        let partial = maud! {
            div class="text-destructive" {
                (field_error(v.errors(), "email"))
            }
        };
        let full_page = crate::discovered_slabs::_layout::auth(
            &ctx,
            "Sign in · Fizzy",
            None,
            maud! {
                section class="fz-panel-centered space-y-4 text-center" {
                    (error_summary(v.errors()))
                    (field_error(v.errors(), "email"))
                    a class="fz-btn" href=(crate::routes::boards::show_home()) { "Back to sign in" }
                }
            },
        );
        return Ok(htmx::form_error_response(&headers, partial, full_page));
    }

    if ctx
        .rate_limit
        .check_in("magic_req_ip", &ip.to_string(), 20, 60)
        .is_err()
        || ctx
            .rate_limit
            .check_in("magic_req_email", &email, 5, 60)
            .is_err()
    {
        let msg = "Too many sign-in code requests. Wait a minute and try again.";
        if htmx::is_htmx(&headers) {
            return Ok((
                StatusCode::TOO_MANY_REQUESTS,
                maud! { span class="text-destructive font-semibold" { (msg) } },
            )
                .into_response());
        }
        return Ok((
            StatusCode::TOO_MANY_REQUESTS,
            crate::discovered_slabs::_layout::auth(
                &ctx,
                "Sign in · Fizzy",
                None,
                maud! {
                    section class="fz-panel-centered space-y-4 text-center" {
                        p class="text-sm font-semibold text-destructive" { (msg) }
                        a class="fz-btn" href=(crate::routes::boards::show_home()) { "Back to sign in" }
                    }
                },
            ),
        )
            .into_response());
    }

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;

    let purpose = if existing.is_some() {
        "sign_in"
    } else {
        "sign_up"
    };

    let issued = ctx.auth.issue_magic_link(&email, purpose, 15).await?;
    let html_doc = html::email_layout(
        "Your Fizzy sign-in code",
        maud! {
            h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                "Sign in to Fizzy"
            }
            p style="margin:0 0 16px;color:#3f3f46;line-height:1.5;" {
                "Enter this 6-digit code to sign in:"
            }
            p style="margin:0 0 16px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:28px;font-weight:800;letter-spacing:0.25em;color:#18181b;" {
                (issued.code)
            }
            p style="margin:0;font-size:12px;color:#71717a;" {
                "This code expires at " (issued.expires_at) "."
            }
        },
    );

    ctx.mail
        .send_with_quota(
            Email {
                from: ctx.mail.default_from().to_string(),
                to: issued.email.clone(),
                subject: format!("Your Fizzy sign-in code: {}", issued.code),
                text_body: format!(
                    "Enter this 6-digit code to sign in to Fizzy:\n\n  {}\n\nExpires at {}.",
                    issued.code, issued.expires_at
                ),
                html_body: Some(html_doc.into_string()),
            },
            None,
            true,
        )
        .await?;

    let status_markup = maud! {
        "If that email is valid, a sign-in code has been sent."
        @if ctx.config.env.is_dev_or_test() {
            " Check "
            a class="underline" href="/_slabs/mail" target="_blank" { "/_slabs/mail" }
            "."
        }
    };

    if htmx::is_htmx(&headers) {
        return Ok(status_markup.into_response());
    }

    Ok(crate::discovered_slabs::_layout::auth(
        &ctx,
        "Check your email · Fizzy",
        None,
        maud! {
            section class="fz-panel-centered space-y-4 text-center" {
                p class="text-sm text-foreground" { (status_markup) }
                a class="fz-btn" href=(crate::routes::boards::show_home()) { "Back to sign in" }
            }
        },
    )
    .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn validates_email_and_sends_magic_link_email_via_form() {
        let app = crate::test_app().await;

        let bad_htmx = app.post_form("/web/magic-link", "email=not-an-email").await;
        assert_eq!(bad_htmx.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(bad_htmx.text().contains("data-field-error=\"email\""));
        assert!(!bad_htmx.text().contains("<!DOCTYPE html>"));
        assert!(app.sent_emails().await.is_empty());

        let bad_plain = app
            .post_plain_form("/web/magic-link", "email=not-an-email")
            .await;
        assert_eq!(bad_plain.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(bad_plain.text().contains("<!DOCTYPE html>"));
        assert!(bad_plain.text().contains("data-field-error=\"email\""));

        let good_res = app
            .post_form("/web/magic-link", "email=magic%40example.com")
            .await;
        assert_eq!(good_res.status, StatusCode::OK);
        assert!(good_res
            .text()
            .contains("If that email is valid, a sign-in code has been sent."));

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "magic@example.com");
        let code = emails[0].subject.rsplit(": ").next().unwrap();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
        assert!(emails[0].text_body.contains(code));
        let html = emails[0]
            .html_body
            .as_deref()
            .expect("magic link email should include html_body");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains(code));

        let good_plain = app
            .post_plain_form("/web/magic-link", "email=plain%40example.com")
            .await;
        assert_eq!(good_plain.status, StatusCode::OK);
        assert!(good_plain.text().contains("<!DOCTYPE html>"));
        assert!(good_plain.text().contains("Back to sign in"));
    }
}
