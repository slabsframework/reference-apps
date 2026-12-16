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
    pub organization_id: Option<String>,
    #[serde(default)]
    pub is_auth_email: bool,
    #[serde(default)]
    pub cta_label: Option<String>,
    #[serde(default)]
    pub cta_url: Option<String>,
    #[serde(default)]
    pub footer_link_label: Option<String>,
    #[serde(default)]
    pub footer_link_url: Option<String>,
    /// One-time verification or reset code. When set, the preheader and plaintext
    /// lead with `{code} is your verification code.`, and the HTML renders a short
    /// prompt followed by the code on its own line without trailing punctuation so
    /// Gmail and mobile OTP autofill extract it cleanly.
    #[serde(default)]
    pub code: Option<String>,
}

fn resolve_email_url(ctx: &AppCtx, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        return Some(ctx.public_url(None, trimmed));
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Some(trimmed.to_string());
    }
    None
}

fn email_cta(label: &str, url: &str) -> Markup {
    maud! {
        p style="margin:20px 0 0;" {
            a href=(url) style="display:inline-block;padding:10px 18px;border-radius:6px;background-color:#18181b;color:#ffffff;font-size:14px;font-weight:600;text-decoration:none;" {
                (label)
            }
        }
    }
}

fn email_link(label: &str, url: &str) -> Markup {
    maud! {
        a href=(url) style="color:#52525b;text-decoration:underline;" { (label) }
    }
}

async fn handle(ctx: AppCtx, payload: Value) -> SlabResult<()> {
    let input: AlertEmailPayload = serde_json::from_value(payload)
        .map_err(|e| SlabError::bad_request(format!("invalid send_alert_email payload: {e}")))?;

    let is_auth =
        input.is_auth_email || input.code.as_deref().is_some_and(|c| !c.trim().is_empty());
    let cta = input
        .cta_label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .zip(
            input
                .cta_url
                .as_deref()
                .and_then(|url| resolve_email_url(&ctx, url)),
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
                .and_then(|url| resolve_email_url(&ctx, url)),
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
                    (code) " is your verification code."
                }
            }
            h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                (input.headline)
            }
            @if let Some(code) = sign_in_code {
                p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" {
                    "Enter this verification code when prompted:"
                }
                p translate="no" style="margin:0 0 18px;font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:28px;font-weight:700;letter-spacing:0.15em;line-height:1.2;color:#18181b;" {
                    (code)
                }
            }
            @for line in input.body.lines() {
                @if !line.trim().is_empty() {
                    p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" { (line) }
                }
            }
            @if let Some((label, url)) = cta.as_ref() {
                (email_cta(label, url))
            }
            @if let Some((label, url)) = footer_link.as_ref() {
                p style="margin:20px 0 0;padding-top:12px;border-top:1px solid #e4e4e7;font-size:12px;color:#71717a;" {
                    (email_link(label, url))
                }
            }
        },
    );

    // Lead plaintext with `{code} is your verification code.` so Gmail, Apple Mail,
    // and Outlook extract the code directly from the opening line.
    let mut text_body = match sign_in_code {
        Some(code) => format!(
            "{code} is your verification code.\n\n{}\n\n{}",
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

    // Mailer drops the email and logs a warning when the global or per-organization
    // quota is spent. Auth emails skip the per-organization cap but not the global ones.
    let organization_scope = input
        .organization_id
        .as_deref()
        .map(str::trim)
        .filter(|org_id| !org_id.is_empty());
    ctx.mail
        .send_with_quota(
            Email {
                from: String::new(),
                to: input.to,
                subject: input.subject,
                text_body,
                html_body: Some(html_doc.into_string()),
            },
            organization_scope,
            is_auth,
        )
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
        assert!(!html.contains("is your verification code"));
    }

    #[tokio::test]
    async fn renders_standalone_verification_code_for_gmail_extraction() {
        let app = crate::test_app().await;

        app.run_job_now(
            "send_alert_email",
            json!({
                "to": "ops@example.com",
                "subject": "659217 is your Beacon Probes verification code",
                "headline": "Sign in to Beacon Probes",
                "code": "659217",
                "body": "This code expires in 15 minutes. If you did not ask for it, you can ignore this email.",
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert!(emails[0]
            .text_body
            .starts_with("659217 is your verification code.\n"));

        let html = emails[0].html_body.as_deref().expect("html_body");
        let preheader = html
            .find("659217 is your verification code.")
            .expect("preheader");
        let heading = html.find("<h1").expect("heading");
        assert!(preheader < heading);

        let prompt = html
            .find("Enter this verification code when prompted:")
            .expect("visible prompt");
        let code_block = html.find(">659217</p>").expect("standalone code block");
        assert!(heading < prompt);
        assert!(prompt < code_block);
        assert!(!html.contains("659217</span"));
        assert!(!html.contains("659217.</p>"));
    }

    #[tokio::test]
    async fn upgrades_relative_paths_to_full_urls_and_rejects_unsafe_schemes() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;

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
            .contains("View incident: https://beaconprobes.com/incidents/inc_123"));
        assert!(upgraded
            .text_body
            .contains("Unsubscribe: https://beaconprobes.com/subscribe/unsubscribe?id=sub_1"));
        let html0 = upgraded.html_body.as_deref().expect("html_body");
        assert!(html0.contains("href=\"https://beaconprobes.com/incidents/inc_123\""));
        assert!(html0.contains("href=\"https://beaconprobes.com/subscribe/unsubscribe?id=sub_1\""));

        let html1 = unsafe_email.html_body.as_deref().expect("html_body");
        assert!(!html1.contains("javascript:"));
        assert!(!html1.contains("evil.example"));
    }

    #[tokio::test]
    async fn drops_non_auth_email_once_per_org_daily_quota_is_exhausted() {
        let app = crate::test_app_with_config(|c| c.with_mail_max_per_scope_day(Some(50))).await;

        for idx in 0..52 {
            app.run_job_now(
                "send_alert_email",
                json!({
                    "organization_id": "org_beacon",
                    "to": format!("user{idx}@example.com"),
                    "subject": format!("Alert {idx}"),
                    "headline": "Monitor down",
                    "body": "Check failed.",
                }),
            )
            .await;
        }

        assert_eq!(app.sent_emails().await.len(), 50);

        // Auth sign-in code emails bypass the per-org quota (subject only to global cap).
        app.run_job_now(
            "send_alert_email",
            json!({
                "to": "admin@example.com",
                "subject": "Sign-in code",
                "headline": "Sign in",
                "code": "ABC123",
                "is_auth_email": true,
                "body": "Code expires in 15 minutes.",
            }),
        )
        .await;
        assert_eq!(app.sent_emails().await.len(), 51);
    }
}
