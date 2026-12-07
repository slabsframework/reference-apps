use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::DEFAULT_ORGANIZATION_ID;
use crate::discovered_slabs::_seo::{
    absolute_url, discovery_cache_control, homepage_faq_items, homepage_spec_items,
    BEACON_REPO_URL, SLABS_DOCS_URL, SLABS_HOMEPAGE_URL,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/llms.txt", handle)
        .name("seo.llms_txt")
        .summary("Serve the llmstxt.org Markdown overview of Beacon Probes for AI agents and answer engines")
        .public()
}

#[derive(Debug, sqlx::FromRow)]
struct RecentIncidentRow {
    id: String,
    title: String,
    severity: String,
    status: String,
    updated_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorHealthRow {
    status: String,
    last_latency_ms: Option<i64>,
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<impl IntoResponse> {
    let monitors: Vec<MonitorHealthRow> = sqlx::query_as(
        "SELECT status, last_latency_ms \
         FROM monitors \
         WHERE organization_id = ? AND enabled = 1",
    )
    .bind(DEFAULT_ORGANIZATION_ID)
    .fetch_all(ctx.db.reader())
    .await?;

    let recent_incidents: Vec<RecentIncidentRow> = sqlx::query_as(
        "SELECT id, title, severity, status, updated_at \
         FROM status_incidents \
         WHERE organization_id = ? \
         ORDER BY updated_at DESC, id DESC \
         LIMIT 10",
    )
    .bind(DEFAULT_ORGANIZATION_ID)
    .fetch_all(ctx.db.reader())
    .await?;

    let active_incidents: Vec<&RecentIncidentRow> = recent_incidents
        .iter()
        .filter(|inc| inc.status != "resolved")
        .collect();
    let up_count = monitors.iter().filter(|m| m.status == "up").count();
    let total_count = monitors.len();
    let latencies: Vec<i64> = monitors.iter().filter_map(|m| m.last_latency_ms).collect();
    let avg_latency = i64::try_from(latencies.len())
        .ok()
        .filter(|&n| n > 0)
        .map(|n| latencies.iter().copied().sum::<i64>() / n);
    let has_outage = monitors.iter().any(|m| m.status == "down")
        || active_incidents
            .iter()
            .any(|inc| inc.severity == "critical" || inc.severity == "major");
    let has_degraded =
        monitors.iter().any(|m| m.status == "degraded") || !active_incidents.is_empty();
    let overall_label = if has_outage {
        "Major outage"
    } else if has_degraded {
        "Degraded performance"
    } else {
        "All systems operational"
    };
    let generated_at = ctx.clock.now_rfc3339();

    let home_url = absolute_url(&ctx, Some(&headers), crate::routes::status::show_home());
    let dashboard_url = absolute_url(&ctx, Some(&headers), crate::routes::status::show_status());
    let incidents_url = absolute_url(
        &ctx,
        Some(&headers),
        crate::routes::incidents::list_incidents(),
    );
    let sitemap_url = absolute_url(&ctx, Some(&headers), crate::routes::seo::sitemap_xml());
    let sse_url = absolute_url(&ctx, Some(&headers), crate::routes::realtime::status_sse());
    let manifest_url = absolute_url(&ctx, Some(&headers), crate::routes::pwa::manifest());

    let mut md = String::with_capacity(4096);
    md.push_str("# Beacon Probes\n\n");
    md.push_str("> Beacon Probes is an open-source uptime monitor and public status page that checks HTTP endpoints every 60 seconds, opens incidents after two consecutive failures, and sends email or signed webhook alerts.\n\n");
    md.push_str("Teams can use the hosted instance or self-host a single server binary under the MIT license without running a separate database server or message queue.\n\n");

    md.push_str("## Live status summary\n\n");
    md.push_str(&format!("- Overall status: {overall_label}\n"));
    md.push_str(&format!(
        "- Healthy services: {up_count} of {total_count}\n"
    ));
    if let Some(ms) = avg_latency {
        md.push_str(&format!("- Average latency: {ms} ms\n"));
    }
    md.push_str(&format!("- Active incidents: {}\n", active_incidents.len()));
    md.push_str(&format!("- Snapshot generated at: {generated_at}\n\n"));

    md.push_str("## Public pages\n\n");
    md.push_str(&format!(
        "- [Home]({home_url}): Product overview, live health summary, technical specifications, and frequently asked questions.\n"
    ));
    md.push_str(&format!(
        "- [Live status dashboard]({dashboard_url}): Monitored HTTP services, 60-check uptime bars, live probe stream, and incident email subscription.\n"
    ));
    md.push_str(&format!(
        "- [Incident history]({incidents_url}): Searchable open and resolved incident timeline with severity and status filters.\n"
    ));
    md.push_str(&format!(
        "- [XML sitemap]({sitemap_url}): Canonical indexable public URLs and incident timestamps.\n\n"
    ));

    md.push_str("## Machine-readable endpoints\n\n");
    md.push_str(&format!(
        "- [Status snapshot JSON]({dashboard_url}): Send `Accept: application/json` to read monitored services, 60-check histories, and active incidents.\n"
    ));
    md.push_str(&format!(
        "- [Incidents JSON]({incidents_url}): Send `Accept: application/json` for cursor-paginated incident reports.\n"
    ));
    md.push_str(&format!(
        "- [Live probe SSE stream]({sse_url}): Server-Sent Events stream emitting live HTTP check results.\n"
    ));
    md.push_str(&format!(
        "- [Web app manifest]({manifest_url}): Progressive Web App metadata and icons.\n\n"
    ));

    md.push_str("## Technical specifications\n\n");
    for spec in homepage_spec_items() {
        md.push_str(&format!("- {}: {}.\n", spec.capability, spec.detail));
    }
    md.push('\n');

    md.push_str("## Frequently asked questions\n\n");
    for faq in homepage_faq_items() {
        md.push_str(&format!("### {}\n\n{}\n\n", faq.question, faq.answer));
    }

    if !recent_incidents.is_empty() {
        md.push_str("## Recent public incidents\n\n");
        for inc in &recent_incidents {
            let url = absolute_url(
                &ctx,
                Some(&headers),
                &crate::routes::incidents::show_incident(&inc.id),
            );
            md.push_str(&format!(
                "- [{}]({}): Status {}, severity {}, updated {}.\n",
                inc.title, url, inc.status, inc.severity, inc.updated_at
            ));
        }
        md.push('\n');
    }

    md.push_str("## Optional\n\n");
    md.push_str(&format!(
        "- [Source code and self-hosting guide]({BEACON_REPO_URL}): MIT-licensed repository with Dockerfile, Docker Compose, Caddy, and Litestream backup configuration.\n"
    ));
    md.push_str(&format!(
        "- [Slabs framework]({SLABS_HOMEPAGE_URL}): Full-stack Rust web framework used to build Beacon Probes.\n"
    ));
    md.push_str(&format!(
        "- [Slabs documentation]({SLABS_DOCS_URL}): Architecture and deployment guides for Slabs applications.\n"
    ));

    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/markdown; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                discovery_cache_control(&ctx, &headers, "public, max-age=300"),
            ),
        ],
        md,
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use slabs::prelude::*;

    #[tokio::test]
    async fn serves_llmstxt_markdown_with_live_status_and_public_links() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        let now = app.ctx.clock.now_rfc3339();
        let mon_id = id::new("mon");
        let inc_id = id::new("inc");

        sqlx::query(
            "INSERT INTO monitors (id, organization_id, name, slug, url, position, status, last_status_code, last_latency_ms, last_checked_at, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'org_beacon', 'Core API', 'core-api', 'https://api.example.com/health', 100.0, 'up', 200, 38, ?, 1, 'usr_admin', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents (id, organization_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, 'org_beacon', 'Edge TLS hiccup', 'edge-tls-hiccup', 'minor', 'resolved', 'Resolved.', 'fp_llms', 1, 'usr_admin', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let res = app.get("/llms.txt").await;
        assert_eq!(res.status, StatusCode::OK);
        res.assert_header("content-type", "text/markdown; charset=utf-8");

        let body = res.text();
        assert!(body.starts_with("# Beacon Probes\n\n> "));
        assert!(body.contains("Healthy services: 1 of 1"));
        assert!(body.contains("Average latency: 38 ms"));
        assert!(body.contains("[Home](https://beaconprobes.com/)"));
        assert!(body.contains("[Live status dashboard](https://beaconprobes.com/dashboard)"));
        assert!(body.contains("[Incident history](https://beaconprobes.com/incidents)"));
        assert!(body.contains(&format!(
            "[Edge TLS hiccup](https://beaconprobes.com/incidents/{inc_id})"
        )));
        assert!(body.contains("## Frequently asked questions"));
        assert!(body.contains("## Optional"));
    }
}
