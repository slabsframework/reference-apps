use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID;
use crate::discovered_slabs::_seo::{
    absolute_url, discovery_cache_control, format_sitemap_lastmod, xml_escape,
};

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

fn push_url_entry(out: &mut String, loc: &str, lastmod: Option<&str>) {
    out.push_str("  <url>\n");
    out.push_str("    <loc>");
    out.push_str(&xml_escape(loc));
    out.push_str("</loc>\n");
    if let Some(ts) = lastmod.and_then(format_sitemap_lastmod) {
        out.push_str("    <lastmod>");
        out.push_str(&xml_escape(&ts));
        out.push_str("</lastmod>\n");
    }
    out.push_str("  </url>\n");
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<impl IntoResponse> {
    let incidents: Vec<SitemapIncidentRow> = sqlx::query_as(
        "SELECT id, updated_at \
         FROM status_incidents \
         WHERE organization_id = ? \
         ORDER BY updated_at DESC, id DESC \
         LIMIT ?",
    )
    .bind(DEFAULT_ORGANIZATION_ID)
    .bind(MAX_SITEMAP_INCIDENTS)
    .fetch_all(ctx.db.reader())
    .await?;

    let latest_check: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT MAX(last_checked_at) \
         FROM monitors \
         WHERE organization_id = ? AND enabled = 1",
    )
    .bind(DEFAULT_ORGANIZATION_ID)
    .fetch_optional(ctx.db.reader())
    .await?;
    let latest_check_at = latest_check.and_then(|(ts,)| ts);
    let latest_incident_at = incidents.first().map(|row| row.updated_at.as_str());

    let dashboard_lastmod = match (latest_check_at.as_deref(), latest_incident_at) {
        (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let home_url = absolute_url(&ctx, Some(&headers), crate::routes::status::show_home());
    let dashboard_url = absolute_url(&ctx, Some(&headers), crate::routes::status::show_status());
    let incidents_url = absolute_url(
        &ctx,
        Some(&headers),
        crate::routes::incidents::list_incidents(),
    );

    let mut xml = String::with_capacity(1024 + incidents.len() * 160);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n");

    push_url_entry(&mut xml, &home_url, dashboard_lastmod);
    push_url_entry(&mut xml, &dashboard_url, dashboard_lastmod);
    push_url_entry(&mut xml, &incidents_url, latest_incident_at);

    for inc in &incidents {
        let loc = absolute_url(
            &ctx,
            Some(&headers),
            &crate::routes::incidents::show_incident(&inc.id),
        );
        push_url_entry(&mut xml, &loc, Some(&inc.updated_at));
    }

    xml.push_str("</urlset>\n");

    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/xml; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                discovery_cache_control(&ctx, &headers, "public, max-age=300"),
            ),
        ],
        xml,
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    #[tokio::test]
    async fn serves_valid_xml_sitemap_scoped_to_public_default_org() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        let now = app.ctx.clock.now_rfc3339();
        let public_inc = id::new("inc");
        let private_inc = id::new("inc");

        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES ('org_private', 'Private Org', 'private-org', ?)",
        )
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents (id, organization_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'org_beacon', 'Public API outage', 'public-api-outage', 'major', 'resolved', 'Resolved.', 'fp_pub', 1, 'usr_admin', ?, ?)",
        )
        .bind(&public_inc)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents (id, organization_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'org_private', 'Private incident', 'private-incident', 'major', 'investigating', 'Hidden.', 'fp_priv', 1, 'usr_admin', ?, ?)",
        )
        .bind(&private_inc)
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
        assert!(xml.contains("<loc>https://beaconprobes.com/dashboard</loc>"));
        assert!(xml.contains("<loc>https://beaconprobes.com/incidents</loc>"));
        assert!(xml.contains(&format!(
            "<loc>https://beaconprobes.com/incidents/{public_inc}</loc>"
        )));
        assert!(!xml.contains(&private_inc));
        assert!(!xml.contains("/login"));
        assert!(!xml.contains("/invitations"));
    }
}
