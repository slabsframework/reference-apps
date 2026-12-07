use serde::Deserialize;
use serde_json::Value;
use slabs::prelude::*;

pub fn job() -> JobDef {
    JobDef::new("send_alert_email", handle)
        .queue("alerts")
        .summary("Deliver a responsive HTML and plaintext alert email")
}

#[derive(Debug, Deserialize)]
pub struct AlertEmailPayload {
    pub to: String,
    pub subject: String,
    pub headline: String,
    pub body: String,
    #[serde(default)]
    pub cta_label: Option<String>,
    #[serde(default)]
    pub cta_url: Option<String>,
    #[serde(default)]
    pub footer_link_label: Option<String>,
    #[serde(default)]
    pub footer_link_url: Option<String>,
    /// Sign-in code. When set, the text and HTML parts lead with one sentence,
    /// `Your verification code is {code}.`, which is the shape Gmail extracts
    /// into its copy-code widget. The code stays in that sentence, not on its own line.
    #[serde(default)]
    pub code: Option<String>,
}

fn resolve_email_href(ctx: &AppCtx, url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Some(trimmed.to_string())
    } else if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        Some(crate::public_url(ctx, None, trimmed))
    } else {
        None
    }
}

async fn handle(ctx: AppCtx, payload: Value) -> SlabResult<()> {
    let input: AlertEmailPayload = serde_json::from_value(payload)
        .map_err(|e| SlabError::bad_request(format!("invalid send_alert_email payload: {e}")))?;

    let cta = input
        .cta_label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .zip(
            input
                .cta_url
                .as_deref()
                .and_then(|url| resolve_email_href(&ctx, url)),
        );

    let footer_link = input
        .footer_link_label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .zip(
            input
                .footer_link_url
                .as_deref()
                .and_then(|url| resolve_email_href(&ctx, url)),
        );

    let sign_in_code = input
        .code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty());

    let html_doc = email_layout(
        &input.headline,
        maud! {
            @if let Some(code) = sign_in_code {
                div style="display:none;max-height:0;overflow:hidden;mso-hide:all;" {
                    "Your verification code is " (code) "."
                }
            }
            h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                (input.headline)
            }
            @if let Some(code) = sign_in_code {
                p style="margin:0 0 16px;color:#3f3f46;line-height:1.5;" {
                    "Your verification code is "
                    span translate="no" style="font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:22px;font-weight:700;letter-spacing:0.2em;color:#18181b;" {
                        (code)
                    }
                    "."
                }
            }
            @for line in input.body.lines() {
                @if !line.trim().is_empty() {
                    p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" { (line) }
                }
            }
            @if let Some((label, url)) = cta.as_ref() {
                p style="margin:20px 0;" {
                    a
                        href=(url)
                        style="display:inline-block;padding:10px 18px;background:#18181b;color:#ffffff;text-decoration:none;border-radius:6px;font-weight:600;font-size:14px;"
                    {
                        (label)
                    }
                }
                p style="margin:0 0 12px;font-size:12px;color:#71717a;word-break:break-all;" {
                    "Or copy and paste this link: "
                    a href=(url) style="color:#3f3f46;" { (url) }
                }
            }
            @if let Some((label, url)) = footer_link.as_ref() {
                p style="margin:20px 0 0;padding-top:12px;border-top:1px solid #e4e4e7;font-size:12px;color:#71717a;" {
                    a href=(url) style="color:#71717a;text-decoration:underline;" { (label) }
                }
            }
        },
    );

    // The prompt and the code share one line. A blank line between them is
    // enough for Gmail, Apple Mail, and Outlook to miss the code.
    let mut text_body = match sign_in_code {
        Some(code) => format!(
            "Your verification code is {code}.\n\n{}\n\n{}",
            input.headline, input.body
        ),
        None => format!("{}\n\n{}", input.headline, input.body),
    };
    if let Some((label, url)) = cta.as_ref() {
        text_body.push_str(&format!("\n\n{label}: {url}"));
    }
    if let Some((label, url)) = footer_link.as_ref() {
        text_body.push_str(&format!("\n{label}: {url}"));
    }

    ctx.mail
        .send(Email {
            from: String::new(),
            to: input.to,
            subject: input.subject,
            text_body,
            html_body: Some(html_doc.into_string()),
        })
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[tokio::test]
    async fn delivers_responsive_html_and_plaintext_alert_email() {
        let app = crate::test_app().await;

        app.run_job_now(
            "send_alert_email",
            json!({
                "to": "oncall@example.com",
                "subject": "[Beacon Probes] API Outage",
                "headline": "Payments API is down",
                "body": "Two consecutive health checks failed.\nInvestigating now.",
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "oncall@example.com");
        assert_eq!(emails[0].subject, "[Beacon Probes] API Outage");
        assert!(emails[0].text_body.contains("Payments API is down"));

        let html = emails[0]
            .html_body
            .as_deref()
            .expect("html_body should be present");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("max-width:600px"));
        assert!(html.contains("Payments API is down"));
        assert!(html.contains("Two consecutive health checks failed."));
    }

    #[tokio::test]
    async fn renders_clickable_cta_and_footer_links_when_provided() {
        let app = crate::test_app().await;

        app.run_job_now(
            "send_alert_email",
            json!({
                "to": "alerts@example.com",
                "subject": "Confirm your Beacon Probes status subscription",
                "headline": "Confirm your subscription",
                "body": "Click below to confirm.",
                "cta_label": "Confirm subscription",
                "cta_url": "https://beaconprobes.com/subscribe/confirm?id=sub_1&sig=abc",
                "footer_link_label": "Unsubscribe",
                "footer_link_url": "https://beaconprobes.com/subscribe/unsubscribe?id=sub_1&sig=def",
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert!(emails[0].text_body.contains(
            "Confirm subscription: https://beaconprobes.com/subscribe/confirm?id=sub_1&sig=abc"
        ));
        let html = emails[0].html_body.as_deref().expect("html_body");
        assert!(html
            .contains("href=\"https://beaconprobes.com/subscribe/confirm?id=sub_1&amp;sig=abc\""));
        assert!(html.contains(
            "href=\"https://beaconprobes.com/subscribe/unsubscribe?id=sub_1&amp;sig=def\""
        ));
        assert!(!html.contains("Your verification code is"));
    }

    #[tokio::test]
    async fn puts_sign_in_code_in_one_sentence_gmail_can_extract() {
        let app = crate::test_app().await;

        app.run_job_now(
            "send_alert_email",
            json!({
                "to": "ops@example.com",
                "subject": "Your Beacon Probes verification code",
                "headline": "Sign in to Beacon Probes",
                "code": "RY7EKF",
                "body": "This code expires in 15 minutes. If you did not ask for it, you can ignore this email.",
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert!(emails[0]
            .text_body
            .starts_with("Your verification code is RY7EKF.\n"));
        assert!(
            !emails[0].text_body.contains("Your verification code is\n"),
            "a line break between the prompt and the code hides it from Gmail"
        );

        let html = emails[0].html_body.as_deref().expect("html_body");
        let phrase = html
            .find("Your verification code is <span")
            .expect("visible sentence");
        let code_at = html.find(">RY7EKF<").expect("code element");
        assert!(phrase < code_at);
        assert!(
            html[phrase..code_at].contains("Your verification code is <span"),
            "the code must stay inside the prompt sentence"
        );
        assert!(html.find("display:none").unwrap() < html.find("<h1").unwrap());
    }

    #[tokio::test]
    async fn upgrades_relative_paths_to_full_urls_and_rejects_unsafe_schemes() {
        let app = crate::test_app().await;

        crate::with_public_url(Some("https://beaconprobes.com"), async {
            assert_eq!(
                super::resolve_email_href(&app.ctx, "/incidents/inc_123").as_deref(),
                Some("https://beaconprobes.com/incidents/inc_123")
            );
            assert_eq!(
                super::resolve_email_href(&app.ctx, "javascript:alert(1)"),
                None
            );
            assert_eq!(
                super::resolve_email_href(&app.ctx, "//evil.example/phish"),
                None
            );
        })
        .await;

        app.run_job_now(
            "send_alert_email",
            json!({
                "to": "ops@example.com",
                "subject": "[Beacon] Link upgrade",
                "headline": "Incident opened",
                "body": "API check failed.",
                "cta_label": "View incident",
                "cta_url": "/incidents/inc_123",
                "footer_link_label": "Unsubscribe",
                "footer_link_url": "/subscribe/unsubscribe?id=sub_1",
            }),
        )
        .await;

        app.run_job_now(
            "send_alert_email",
            json!({
                "to": "ops@example.com",
                "subject": "[Beacon] Unsafe links",
                "headline": "Unsafe links",
                "body": "Only safe links render.",
                "cta_label": "Bad scheme",
                "cta_url": "javascript:alert(1)",
                "footer_link_label": "Protocol relative",
                "footer_link_url": "//evil.example/phish",
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 2);

        let upgraded = emails
            .iter()
            .find(|e| e.subject == "[Beacon] Link upgrade")
            .expect("upgraded email");
        let unsafe_email = emails
            .iter()
            .find(|e| e.subject == "[Beacon] Unsafe links")
            .expect("unsafe links email");

        assert!(upgraded
            .text_body
            .contains("View incident: http://127.0.0.1:3000/incidents/inc_123"));
        assert!(upgraded
            .text_body
            .contains("Unsubscribe: http://127.0.0.1:3000/subscribe/unsubscribe?id=sub_1"));
        let html0 = upgraded.html_body.as_deref().expect("html_body");
        assert!(html0.contains("href=\"http://127.0.0.1:3000/incidents/inc_123\""));
        assert!(html0.contains("href=\"http://127.0.0.1:3000/subscribe/unsubscribe?id=sub_1\""));

        let html1 = unsafe_email.html_body.as_deref().expect("html_body");
        assert!(!html1.contains("javascript:"));
        assert!(!html1.contains("evil.example"));
    }
}
