use std::collections::HashSet;
use std::time::Duration;

use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

use crate::discovered_slabs::_layout::load_brand;
use crate::discovered_slabs::_seo::{
    absolute_url, faq_items, spec_items, BEACON_REPO_URL, SLABS_DOCS_URL, SLABS_HOMEPAGE_URL,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/llms.txt", handle)
        .name("seo.llms_txt")
        .summary("Serve the llmstxt.org Markdown overview of this Beacon Probes status page")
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
    id: String,
    status: String,
    last_latency_ms: Option<i64>,
}

async fn handle(State(ctx): State<AppCtx>, headers: HeaderMap) -> SlabResult<impl IntoResponse> {
    let brand = load_brand(&ctx).await;

    let monitors: Vec<MonitorHealthRow> = sqlx::query_as(
        "SELECT id, status, last_latency_ms
         FROM monitors
         WHERE enabled = 1",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let active_maint_ids: Vec<(String,)> = sqlx::query_as(
        "SELECT id
         FROM maintenances
         WHERE status = 'in_progress'
         ORDER BY starts_at ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let mut maint_monitor_ids: HashSet<String> = HashSet::new();
    let mut maint_affects_all = false;
    for (maint_id,) in &active_maint_ids {
        let linked: Vec<(String,)> =
            sqlx::query_as("SELECT monitor_id FROM maintenance_monitors WHERE maintenance_id = ?")
                .bind(maint_id)
                .fetch_all(ctx.db.reader())
                .await?;
        if linked.is_empty() {
            maint_affects_all = true;
        } else {
            for (mon_id,) in linked {
                maint_monitor_ids.insert(mon_id);
            }
        }
    }

    let recent_incidents: Vec<RecentIncidentRow> = sqlx::query_as(
        "SELECT id, title, severity, status, updated_at
         FROM status_incidents
         ORDER BY updated_at DESC, id DESC
         LIMIT 10",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let active_incidents: Vec<&RecentIncidentRow> = recent_incidents
        .iter()
        .filter(|inc| inc.status != "resolved")
        .collect();
    let under_maint = |id: &str| maint_affects_all || maint_monitor_ids.contains(id);
    let up_count = monitors.iter().filter(|m| m.status == "up").count();
    let total_count = monitors.len();
    let latencies: Vec<i64> = monitors.iter().filter_map(|m| m.last_latency_ms).collect();
    let avg_latency = i64::try_from(latencies.len())
        .ok()
        .filter(|&n| n > 0)
        .map(|n| latencies.iter().copied().sum::<i64>() / n);
    let has_outage = monitors
        .iter()
        .any(|m| !under_maint(&m.id) && m.status == "down")
        || active_incidents.iter().any(|inc| inc.status == "down");
    let has_degraded = monitors
        .iter()
        .any(|m| !under_maint(&m.id) && m.status == "degraded")
        || !active_incidents.is_empty();
    let has_active_maintenance = !active_maint_ids.is_empty();
    let overall_label = if has_outage {
        "Service outage"
    } else if has_active_maintenance {
        "Maintenance in progress"
    } else if has_degraded {
        "Degraded performance"
    } else {
        "All systems operational"
    };
    let generated_at = ctx.clock.now_rfc3339();

    let status_url = absolute_url(&ctx, Some(&headers), crate::routes::status::show_status());
    let incidents_url = absolute_url(
        &ctx,
        Some(&headers),
        crate::routes::incidents::list_incidents(),
    );
    let feed_url = absolute_url(&ctx, Some(&headers), crate::routes::status::feed_rss());
    let api_summary_url = absolute_url(&ctx, Some(&headers), crate::routes::status::api_summary());
    let api_status_url = absolute_url(&ctx, Some(&headers), crate::routes::status::api_status());
    let sitemap_url = absolute_url(&ctx, Some(&headers), crate::routes::seo::sitemap_xml());
    let sse_url = absolute_url(&ctx, Some(&headers), crate::routes::realtime::status_sse());
    let manifest_url = absolute_url(&ctx, Some(&headers), crate::routes::pwa::manifest());

    let mut md = String::with_capacity(4096);
    md.push_str(&format!("# {}\n\n", brand.site_name));
    md.push_str(&format!("> {}\n\n", brand.tagline));
    md.push_str("Beacon Probes is a single-tenant uptime monitor and public status page. It checks HTTP, SMTP, and MCP endpoints every 60 seconds, retries once to filter transient blips, waits 5 minutes of green checks before resolving outages, and sends outage and recovery emails.\n\n");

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
        "- [Live status page]({status_url}): Monitored services, 30-day uptime bars, ongoing incidents, scheduled maintenance, and email alert subscription.\n"
    ));
    md.push_str(&format!(
        "- [Incidents]({incidents_url}): Open and resolved incident reports with append-only update timelines.\n"
    ));
    md.push_str(&format!(
        "- [RSS feed]({feed_url}): RSS 2.0 feed of outages, incidents, and maintenance windows.\n"
    ));
    md.push_str(&format!(
        "- [XML sitemap]({sitemap_url}): Canonical public URLs, service history pages, and incident timestamps.\n\n"
    ));

    md.push_str("## Machine-readable endpoints\n\n");
    md.push_str(&format!(
        "- [Statuspage v2 summary JSON]({api_summary_url}): Components, active incidents, scheduled maintenances, and overall status indicator.\n"
    ));
    md.push_str(&format!(
        "- [Statuspage v2 status JSON]({api_status_url}): Overall status indicator and description.\n"
    ));
    md.push_str(&format!(
        "- [Status snapshot JSON]({status_url}): Send `Accept: application/json` to read monitored services, 30-day daily uptime rollups, maintenance windows, and active incidents.\n"
    ));
    md.push_str(&format!(
        "- [Incidents JSON]({incidents_url}): Send `Accept: application/json` for recent incident reports.\n"
    ));
    md.push_str(&format!(
        "- [Live check SSE stream]({sse_url}): Server-Sent Events stream emitting live check results.\n"
    ));
    md.push_str(&format!(
        "- [Web app manifest]({manifest_url}): Progressive Web App metadata and icons.\n\n"
    ));

    md.push_str("## Technical specifications\n\n");
    for spec in spec_items() {
        md.push_str(&format!("- {}: {}.\n", spec.capability, spec.detail));
    }
    md.push('\n');

    md.push_str("## Frequently asked questions\n\n");
    for faq in faq_items() {
        md.push_str(&format!("### {}\n\n{}\n\n", faq.question, faq.answer));
    }

    if !recent_incidents.is_empty() {
        md.push_str("## Recent incidents\n\n");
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
                ctx.cache_control_for_public_urls(Duration::from_mins(5)),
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
            "INSERT INTO monitors (id, name, slug, url, position, status, last_status_code, last_latency_ms, last_checked_at, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com/health', 100.0, 'up', 200, 38, ?, 1, 'usr_admin', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents (id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at)
             VALUES (?, 'Edge TLS hiccup', 'edge-tls-hiccup', 'minor', 'resolved', 'Resolved.', 'fp_llms', 1, 'usr_admin', ?, ?)",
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
        assert!(body.contains("[Live status page](https://beaconprobes.com/)"));
        assert!(body.contains("[Incidents](https://beaconprobes.com/incidents)"));
        assert!(body.contains(&format!(
            "[Edge TLS hiccup](https://beaconprobes.com/incidents/{inc_id})"
        )));
        assert!(body.contains("## Frequently asked questions"));
        assert!(body.contains("## Optional"));
    }

    #[tokio::test]
    async fn aligns_overall_label_for_active_maintenance_and_outage() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        let now_dt = app.ctx.clock.now();
        let now = format_rfc3339(now_dt);
        let ends = format_rfc3339(now_dt + slabs::time::Duration::minutes(30));
        let mon_id = id::new("mon");
        let maint_id = id::new("mnt");

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, last_status_code, last_latency_ms, last_checked_at, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com/health', 100.0, 'down', 503, 12, ?, 1, 'usr_admin', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let outage_body = app.get("/llms.txt").await.assert_ok().text();
        assert!(outage_body.contains("- Overall status: Service outage"));

        sqlx::query(
            "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at)
             VALUES (?, 'Core upgrade', 'Restarting workers.', ?, ?, 'in_progress', 'usr_admin', ?, ?)",
        )
        .bind(&maint_id)
        .bind(&now)
        .bind(&ends)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query("INSERT INTO maintenance_monitors (maintenance_id, monitor_id) VALUES (?, ?)")
            .bind(&maint_id)
            .bind(&mon_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let maint_body = app.get("/llms.txt").await.assert_ok().text();
        assert!(maint_body.contains("- Overall status: Maintenance in progress"));
    }
}
