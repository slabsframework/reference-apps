use axum::{extract::State, http::HeaderMap, response::Response};
use slabs::prelude::*;
use slabs::{Sitemap, SitemapUrl};

const MAX_SITEMAP_INCIDENTS: i64 = 5000;

pub fn slab() -> SlabDef {
    SlabDef::get("/sitemap.xml", handle)
        .name("seo.sitemap_xml")
        .summary("Serve the dynamic XML sitemap for canonical public pages and incidents")
        .public()
}

#[derive(Debug, sqlx::FromRow)]
struct SitemapIncidentRow {
    id: String,
    updated_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct SitemapServiceRow {
    slug: String,
    updated_at: String,
}

fn lastmod(raw: &str) -> Option<slabs::time::OffsetDateTime> {
    slabs::time::OffsetDateTime::parse(raw, &slabs::time::format_description::well_known::Rfc3339)
        .ok()
        .map(|parsed| parsed.to_offset(slabs::time::UtcOffset::UTC))
}

fn entry(path: impl Into<String>, modified_at: Option<&str>) -> SitemapUrl {
    let url = SitemapUrl::new(path);
    match modified_at.and_then(lastmod) {
        Some(at) => url.lastmod(at),
        None => url,
    }
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<Response> {
    let incidents: Vec<SitemapIncidentRow> = sqlx::query_as(
        "SELECT id, updated_at
         FROM status_incidents
         ORDER BY updated_at DESC, id DESC
         LIMIT ?",
    )
    .bind(MAX_SITEMAP_INCIDENTS)
    .fetch_all(ctx.db.reader())
    .await?;

    let latest_check: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT MAX(last_checked_at)
         FROM monitors
         WHERE enabled = 1",
    )
    .fetch_optional(ctx.db.reader())
    .await?;
    let latest_check_at = latest_check.and_then(|(ts,)| ts);
    let latest_incident_at = incidents.first().map(|row| row.updated_at.as_str());

    let status_lastmod = match (latest_check_at.as_deref(), latest_incident_at) {
        (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let services: Vec<SitemapServiceRow> = sqlx::query_as(
        "SELECT slug, updated_at \
         FROM monitors \
         WHERE enabled = 1 \
         ORDER BY position ASC, id ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let mut sitemap = Sitemap::new()
        .url(entry(crate::routes::status::show_status(), status_lastmod))
        .url(entry(
            crate::routes::incidents::list_incidents(),
            latest_incident_at,
        ));
    for svc in &services {
        sitemap.push(entry(
            crate::routes::status::show_service(&svc.slug),
            Some(&svc.updated_at),
        ));
    }
    for inc in &incidents {
        sitemap.push(entry(
            crate::routes::incidents::show_incident(&inc.id),
            Some(&inc.updated_at),
        ));
    }

    sitemap.respond(&ctx, &headers)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    #[tokio::test]
    async fn serves_valid_xml_sitemap_with_status_and_incidents() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        let now = app.ctx.clock.now_rfc3339();
        let public_inc = id::new("inc");

        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at)
             VALUES (?, 'Public API outage', 'public-api-outage', 'major', 'resolved', 'Resolved.', 'fp_pub', 1, 'usr_admin', ?, ?)",
        )
        .bind(&public_inc)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let res = app.get("/sitemap.xml").await;
        assert_eq!(res.status, StatusCode::OK);
        res.assert_header("content-type", "application/xml; charset=utf-8");

        let xml = res.text();
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(xml.contains("<loc>https://beaconprobes.com/</loc>"));
        assert!(xml.contains("<loc>https://beaconprobes.com/incidents</loc>"));
        assert!(xml.contains(&format!(
            "<loc>https://beaconprobes.com/incidents/{public_inc}</loc>"
        )));
        assert!(xml.contains("<lastmod>20"));
        assert!(!xml.contains("/login"));
        assert!(!xml.contains("/setup"));
    }
}
