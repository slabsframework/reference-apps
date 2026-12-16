use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use slabs::prelude::*;
use time::{
    format_description::well_known::{Rfc2822, Rfc3339},
    OffsetDateTime, UtcOffset,
};

use super::_helpers::load_or_build_snapshot;
use crate::discovered_slabs::_layout::load_brand;
use crate::discovered_slabs::_seo::strip_markdown_excerpt;

pub fn slab() -> SlabDef {
    SlabDef::get("/feed.rss", handle)
        .name("status.feed_rss")
        .summary(
            "Serve an RSS 2.0 feed of active outages, recent incidents, and maintenance windows",
        )
        .public()
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn to_rfc2822(raw: &str) -> Option<String> {
    OffsetDateTime::parse(raw, &Rfc3339)
        .ok()
        .and_then(|dt| dt.to_offset(UtcOffset::UTC).format(&Rfc2822).ok())
}

#[derive(sqlx::FromRow)]
struct RecentIncidentRow {
    id: String,
    title: String,
    status: String,
    body_md: String,
    updated_at: String,
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<Response> {
    let brand = load_brand(&ctx).await;
    let snapshot = load_or_build_snapshot(&ctx).await?;
    let base_url = ctx.public_base_url(Some(&headers));
    let feed_url = ctx.public_url(Some(&headers), crate::routes::status::feed_rss());
    let build_date = to_rfc2822(&snapshot.generated_at).unwrap_or_default();

    let recent_incidents: Vec<RecentIncidentRow> = sqlx::query_as(
        "SELECT id, title, status, body_md, updated_at \
         FROM status_incidents \
         ORDER BY updated_at DESC, id DESC \
         LIMIT 20",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let mut xml = String::with_capacity(2048);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n<channel>\n");
    xml.push_str(&format!(
        "<title>{}</title>\n",
        xml_escape(&brand.site_name)
    ));
    xml.push_str(&format!("<link>{}</link>\n", xml_escape(&base_url)));
    xml.push_str(&format!(
        "<atom:link href=\"{}\" rel=\"self\" type=\"application/rss+xml\"/>\n",
        xml_escape(&feed_url)
    ));
    xml.push_str(&format!(
        "<description>{}</description>\n",
        xml_escape(&brand.tagline)
    ));
    if !build_date.is_empty() {
        xml.push_str(&format!("<lastBuildDate>{build_date}</lastBuildDate>\n"));
    }

    for mon in snapshot
        .monitors
        .iter()
        .filter(|m| m.status == "down" || m.status == "degraded")
    {
        let label = if mon.status == "down" {
            "Down"
        } else {
            "Degraded"
        };
        let service_url = ctx.public_url(
            Some(&headers),
            &crate::routes::status::show_service(&mon.slug),
        );
        let pub_date = mon
            .last_checked_at
            .as_deref()
            .and_then(to_rfc2822)
            .unwrap_or_else(|| build_date.clone());
        xml.push_str("<item>\n");
        xml.push_str(&format!(
            "<title>{}: {label}</title>\n",
            xml_escape(&mon.name)
        ));
        xml.push_str(&format!(
            "<description>{} is currently {}.</description>\n",
            xml_escape(&mon.name),
            label.to_ascii_lowercase()
        ));
        xml.push_str(&format!("<link>{}</link>\n", xml_escape(&service_url)));
        if !pub_date.is_empty() {
            xml.push_str(&format!("<pubDate>{pub_date}</pubDate>\n"));
        }
        xml.push_str(&format!(
            "<guid isPermaLink=\"false\">service-{}-{}</guid>\n",
            xml_escape(&mon.id),
            xml_escape(
                mon.last_checked_at
                    .as_deref()
                    .unwrap_or(&snapshot.generated_at)
            )
        ));
        xml.push_str("</item>\n");
    }

    for m in &snapshot.active_maintenances {
        let status_label = if m.status == "in_progress" {
            "In progress"
        } else {
            "Scheduled"
        };
        let incidents_url =
            ctx.public_url(Some(&headers), crate::routes::incidents::list_incidents());
        let pub_date = to_rfc2822(&m.starts_at).unwrap_or_else(|| build_date.clone());
        let desc = if m.body_md.trim().is_empty() {
            format!(
                "Planned maintenance window from {} to {}.",
                m.starts_at, m.ends_at
            )
        } else {
            strip_markdown_excerpt(&m.body_md, 500)
        };
        xml.push_str("<item>\n");
        xml.push_str(&format!(
            "<title>{}: {status_label}</title>\n",
            xml_escape(&m.title)
        ));
        xml.push_str(&format!(
            "<description>{}</description>\n",
            xml_escape(&desc)
        ));
        xml.push_str(&format!("<link>{}</link>\n", xml_escape(&incidents_url)));
        if !pub_date.is_empty() {
            xml.push_str(&format!("<pubDate>{pub_date}</pubDate>\n"));
        }
        xml.push_str(&format!(
            "<guid isPermaLink=\"false\">maintenance-{}-{}</guid>\n",
            xml_escape(&m.id),
            xml_escape(&m.status)
        ));
        xml.push_str("</item>\n");
    }

    for inc in &recent_incidents {
        let inc_url = ctx.public_url(
            Some(&headers),
            &crate::routes::incidents::show_incident(&inc.id),
        );
        let pub_date = to_rfc2822(&inc.updated_at).unwrap_or_else(|| build_date.clone());
        let status_label = match inc.status.as_str() {
            "resolved" => "Resolved",
            "degraded" => "Degraded",
            _ => "Down",
        };
        xml.push_str("<item>\n");
        xml.push_str(&format!(
            "<title>{}: {status_label}</title>\n",
            xml_escape(&inc.title)
        ));
        let plain_desc = strip_markdown_excerpt(&inc.body_md, 500);
        xml.push_str(&format!(
            "<description>{}</description>\n",
            xml_escape(&plain_desc)
        ));
        xml.push_str(&format!("<link>{}</link>\n", xml_escape(&inc_url)));
        if !pub_date.is_empty() {
            xml.push_str(&format!("<pubDate>{pub_date}</pubDate>\n"));
        }
        xml.push_str(&format!(
            "<guid isPermaLink=\"false\">incident-{}-{}</guid>\n",
            xml_escape(&inc.id),
            xml_escape(&inc.updated_at)
        ));
        xml.push_str("</item>\n");
    }

    xml.push_str("</channel>\n</rss>\n");

    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")],
        xml,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn serves_valid_rss_feed_with_incidents_and_headers() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let inc_id = id::new("inc");
        sqlx::query(
            "INSERT INTO status_incidents \
             (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'Checkout outage', 'checkout-outage', 'major', 'down', 'Investigating **Checkout** `HTTP 502` errors.', 'fp_rss', 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let res = app.get("/feed.rss").await;
        res.assert_ok();
        res.assert_header("content-type", "application/rss+xml; charset=utf-8");
        let xml = res.text();
        assert!(xml.contains("<rss version=\"2.0\""));
        assert!(xml.contains("Checkout outage: Down"));
        assert!(xml.contains("Investigating Checkout HTTP 502 errors."));
        assert!(!xml.contains("**Checkout**"));
        assert!(!xml.contains("`HTTP 502`"));
        assert!(xml.contains(&format!("/incidents/{inc_id}</link>")));
    }
}
