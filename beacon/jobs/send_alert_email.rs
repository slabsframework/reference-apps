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
}

fn is_safe_email_href(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("https://") || trimmed.starts_with("http://") || trimmed.starts_with('/')
}

async fn handle(ctx: AppCtx, payload: Value) -> SlabResult<()> {
    let input: AlertEmailPayload = serde_json::from_value(payload)
        .map_err(|e| SlabError::bad_request(format!("invalid send_alert_email payload: {e}")))?;

    let cta = input
        .cta_label
        .as_deref()
        .zip(input.cta_url.as_deref())
        .filter(|(label, url)| !label.trim().is_empty() && is_safe_email_href(url));

    let footer_link = input
        .footer_link_label
        .as_deref()
        .zip(input.footer_link_url.as_deref())
        .filter(|(label, url)| !label.trim().is_empty() && is_safe_email_href(url));

    let html_doc = email_layout(
        &input.headline,
        maud! {
            h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#18181b;" {
                (input.headline)
            }
            @for line in input.body.lines() {
                @if !line.trim().is_empty() {
                    p style="margin:0 0 12px;color:#3f3f46;line-height:1.5;" { (line) }
                }
            }
            @if let Some((label, url)) = cta {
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
            @if let Some((label, url)) = footer_link {
                p style="margin:20px 0 0;padding-top:12px;border-top:1px solid #e4e4e7;font-size:12px;color:#71717a;" {
                    a href=(url) style="color:#71717a;text-decoration:underline;" { (label) }
                }
            }
        },
    );

    let mut text_body = format!("{}\n\n{}", input.headline, input.body);
    if let Some((label, url)) = cta {
        text_body.push_str(&format!("\n\n{label}: {url}"));
    }
    if let Some((label, url)) = footer_link {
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
                "subject": "[Beacon] API Outage",
                "headline": "Payments API is down",
                "body": "Two consecutive health checks failed.\nInvestigating now.",
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "oncall@example.com");
        assert_eq!(emails[0].subject, "[Beacon] API Outage");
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
                "subject": "Confirm your Beacon status subscription",
                "headline": "Confirm your subscription",
                "body": "Click below to confirm.",
                "cta_label": "Confirm subscription",
                "cta_url": "https://slabs-beacon.fly.dev/subscribe/confirm?id=sub_1&sig=abc",
                "footer_link_label": "Unsubscribe",
                "footer_link_url": "https://slabs-beacon.fly.dev/subscribe/unsubscribe?id=sub_1&sig=def",
            }),
        )
        .await;

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert!(emails[0].text_body.contains(
            "Confirm subscription: https://slabs-beacon.fly.dev/subscribe/confirm?id=sub_1&sig=abc"
        ));
        let html = emails[0].html_body.as_deref().expect("html_body");
        assert!(html.contains(
            "href=\"https://slabs-beacon.fly.dev/subscribe/confirm?id=sub_1&amp;sig=abc\""
        ));
        assert!(html.contains(
            "href=\"https://slabs-beacon.fly.dev/subscribe/unsubscribe?id=sub_1&amp;sig=def\""
        ));
    }
}
