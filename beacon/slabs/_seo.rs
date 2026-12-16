use axum::http::HeaderMap;
use serde_json::{json, Value};
use slabs::json_ld;
use slabs::prelude::*;

pub const BEACON_REPO_URL: &str =
    "https://github.com/slabsframework/reference-apps/tree/main/beacon";
pub const SLABS_HOMEPAGE_URL: &str = "https://slabsframework.github.io/slabs/";
pub const SLABS_DOCS_URL: &str = "https://slabsframework.github.io/slabs/docs/";

pub const OG_IMAGE_WIDTH: u32 = 1200;
pub const OG_IMAGE_HEIGHT: u32 = 630;
pub const OG_IMAGE_ALT: &str =
    "Beacon Probes uptime monitor and status page with HTTP, SMTP, and MCP probes and 30-day uptime bars";

#[derive(Debug, Clone)]
pub struct AlternateLink {
    pub media_type: String,
    pub href: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct PageSeo {
    pub full_title: String,
    pub description: String,
    /// Absolute URL for `<link rel="canonical">` and `og:url`. Set it only on pages with
    /// `Robots::Index`: a canonical link asks search engines to index a URL, and a noindex
    /// directive asks them not to.
    pub canonical_url: Option<String>,
    pub robots: Robots,
    pub og_type: &'static str,
    pub og_site_name: String,
    pub og_image_url: Option<String>,
    pub og_image_alt: String,
    pub article_published_time: Option<String>,
    pub article_modified_time: Option<String>,
    pub alternates: Vec<AlternateLink>,
    pub json_ld: Vec<Value>,
}

impl PageSeo {
    #[must_use]
    pub fn private_default(full_title: String, description: String, site_name: String) -> Self {
        Self {
            full_title,
            description,
            canonical_url: None,
            robots: Robots::NoIndexNoFollow,
            og_type: "website",
            og_site_name: site_name,
            og_image_url: None,
            og_image_alt: OG_IMAGE_ALT.to_string(),
            article_published_time: None,
            article_modified_time: None,
            alternates: Vec::new(),
            json_ld: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FaqItem {
    pub question: &'static str,
    pub answer: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct SpecItem {
    pub capability: &'static str,
    pub detail: &'static str,
}

/// Technical specifications referenced in `/llms.txt`.
#[must_use]
pub const fn spec_items() -> &'static [SpecItem] {
    &[
        SpecItem {
            capability: "Probe types and interval",
            detail: "Checks HTTP GET or HEAD, SMTP EHLO handshakes, and remote MCP OAuth discovery every 60 seconds, matching any 2xx HTTP response by default",
        },
        SpecItem {
            capability: "Incident trigger and recovery",
            detail: "Retries once after a short delay to filter blips, opens an incident after two consecutive failures, and waits for 5 consecutive minutes of green checks before auto-resolving",
        },
        SpecItem {
            capability: "Scheduled maintenance",
            detail: "Planned windows advance from scheduled to in progress to completed on their timestamps, suppress alerts 1 minute before start, and can target specific monitors or all services",
        },
        SpecItem {
            capability: "Failure diagnostics",
            detail: "Stores a redacted plain-text response snippet capped at 8 KB on failed checks",
        },
        SpecItem {
            capability: "Cron and job heartbeats",
            detail: "Each monitor provides a private /ping/{token} URL for curl check-ins",
        },
        SpecItem {
            capability: "Public status history and feeds",
            detail: "30-day daily uptime strips with downtime tooltips, per-service history pages at /services/{slug}, a live SSE check log, /feed.rss, and Statuspage v2 JSON at /api/v2/summary.json and /api/v2/status.json",
        },
        SpecItem {
            capability: "Check retention",
            detail: "Rolls up daily uptime, deletes passing checks after 24 hours, and keeps failed checks for 30 days up to 20,000 rows",
        },
        SpecItem {
            capability: "Network safety",
            detail: "Blocks loopback, link-local, and private IP ranges on both HTTP and SMTP targets",
        },
        SpecItem {
            capability: "Secret encryption",
            detail: "Encrypts custom monitor headers and ping tokens with AES-256-GCM",
        },
        SpecItem {
            capability: "Authentication",
            detail: "Passwordless 6-digit email codes with a shareable team invite link",
        },
        SpecItem {
            capability: "Deployment and license",
            detail: "Single self-hosted server binary with SQLite under the MIT license",
        },
    ]
}

/// FAQ entries referenced in `/llms.txt`.
#[must_use]
pub const fn faq_items() -> &'static [FaqItem] {
    &[
        FaqItem {
            question: "What is Beacon Probes?",
            answer: "Beacon Probes is a single-tenant uptime monitor and public status page. It checks HTTP, SMTP, and MCP endpoints every 60 seconds, tracks 30-day daily uptime per service, and publishes live status, RSS, and Statuspage v2 JSON.",
        },
        FaqItem {
            question: "How do outage alerts work?",
            answer: "When a check fails, Beacon Probes retries once after a short delay. Two consecutive failures open an incident and email subscribers and teammates. After 5 consecutive minutes of passing checks, Beacon Probes resolves the incident and sends one recovery email showing total downtime.",
        },
        FaqItem {
            question: "How do teammates sign in?",
            answer: "The first person sets up the instance at /setup and gets a shareable /join link for teammates. Everyone signs in with a 6-digit email code and no passwords.",
        },
        FaqItem {
            question: "Can I monitor cron jobs or scheduled workers?",
            answer: "Yes. Every monitor includes a private /ping/{token} URL. Append a curl call to your cron job and Beacon Probes records each check-in.",
        },
        FaqItem {
            question: "Can I self-host Beacon Probes?",
            answer: "Yes. Beacon Probes uses the MIT license and runs as one binary with SQLite and a local data directory. It ships with Docker Compose, Caddy, Fly.io, and Litestream backup templates.",
        },
    ]
}

/// Build an absolute public URL for a path (preserving root trailing slash `/` cleanly).
#[must_use]
pub fn absolute_url(ctx: &AppCtx, headers: Option<&HeaderMap>, path: &str) -> String {
    ctx.public_url(headers, path)
}

/// Build the absolute URL for the hashed 1200x630 Open Graph PNG asset.
#[must_use]
pub fn og_image_url(ctx: &AppCtx, headers: Option<&HeaderMap>) -> String {
    absolute_url(ctx, headers, &ctx.assets.url("og-image.png"))
}

/// Build the absolute URL for the Beacon Probes SVG brand icon.
#[must_use]
pub fn brand_icon_url(ctx: &AppCtx, headers: Option<&HeaderMap>) -> String {
    absolute_url(ctx, headers, &ctx.assets.url("icon.svg"))
}

/// Standard discovery alternate links included on public pages.
#[must_use]
pub fn public_alternates(
    ctx: &AppCtx,
    headers: Option<&HeaderMap>,
    json_href: Option<&str>,
) -> Vec<AlternateLink> {
    let mut links = vec![AlternateLink {
        media_type: "text/markdown".to_string(),
        href: absolute_url(ctx, headers, "/llms.txt"),
        title: "Beacon Probes LLM overview".to_string(),
    }];
    if let Some(href) = json_href {
        links.push(AlternateLink {
            media_type: "application/json".to_string(),
            href: href.to_string(),
            title: "JSON representation".to_string(),
        });
    }
    links
}

/// Strip common Markdown syntax and collapse whitespace into a clean plain-text excerpt
/// truncated at a word boundary for `<meta name="description">` and JSON-LD `description`.
#[must_use]
pub fn strip_markdown_excerpt(markdown: &str, max_chars: usize) -> String {
    let mut plain = String::with_capacity(markdown.len());
    let mut prev_space = true;

    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let stripped = trimmed
            .trim_start_matches('#')
            .trim_start()
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .trim_start_matches("> ");

        let mut chars = stripped.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '`' | '*' | '_' | '[' => {}
                '<' if chars.peek().is_some_and(|next| {
                    next.is_ascii_alphabetic() || matches!(next, '/' | '!')
                }) =>
                {
                    for inner in chars.by_ref() {
                        if inner == '>' {
                            break;
                        }
                    }
                }
                ']' => {
                    if chars.peek() == Some(&'(') {
                        chars.next();
                        for inner in chars.by_ref() {
                            if inner == ')' {
                                break;
                            }
                        }
                    }
                }
                c if c.is_whitespace() => {
                    if !prev_space {
                        plain.push(' ');
                        prev_space = true;
                    }
                }
                c => {
                    plain.push(c);
                    prev_space = false;
                }
            }
        }
        if !prev_space {
            plain.push(' ');
            prev_space = true;
        }
    }

    let cleaned = plain.trim();
    truncate_words(cleaned, max_chars)
}

/// Truncate text cleanly at a word boundary without splitting UTF-8 code points.
#[must_use]
pub fn truncate_words(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let limit = max_chars.saturating_sub(3);
    let mut out = String::new();
    for word in text.split_whitespace() {
        let sep_len = usize::from(!out.is_empty());
        if out.chars().count() + sep_len + word.chars().count() > limit {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        let hard: String = text.chars().take(limit).collect();
        format!("{hard}...")
    } else {
        format!("{out}...")
    }
}

/// Build the `Organization` JSON-LD entity shared across public pages.
#[must_use]
pub fn organization_entity(ctx: &AppCtx, headers: Option<&HeaderMap>, name: &str) -> Value {
    let home = absolute_url(ctx, headers, "/");
    json!({
        "@type": "Organization",
        "@id": format!("{home}#organization"),
        "name": name,
        "url": home,
        "logo": {
            "@type": "ImageObject",
            "url": brand_icon_url(ctx, headers)
        },
        "sameAs": [BEACON_REPO_URL]
    })
}

/// Build the `WebSite` JSON-LD entity anchored to the site root.
#[must_use]
pub fn website_entity(
    ctx: &AppCtx,
    headers: Option<&HeaderMap>,
    name: &str,
    description: &str,
) -> Value {
    let home = absolute_url(ctx, headers, "/");
    json!({
        "@type": "WebSite",
        "@id": format!("{home}#website"),
        "url": home,
        "name": name,
        "description": description,
        "inLanguage": "en-US",
        "publisher": {
            "@id": format!("{home}#organization")
        }
    })
}

/// Build a `BreadcrumbList` JSON-LD object from `(label, absolute_url)` pairs.
#[must_use]
pub fn breadcrumb_entity(id: &str, items: &[(&str, String)]) -> Value {
    let list_items: Vec<Value> = items
        .iter()
        .enumerate()
        .map(|(idx, (name, url))| {
            json!({
                "@type": "ListItem",
                "position": idx + 1,
                "name": name,
                "item": url
            })
        })
        .collect();
    json!({
        "@type": "BreadcrumbList",
        "@id": id,
        "itemListElement": list_items
    })
}

/// Build SEO metadata for the public status page (`/`).
pub struct DashboardSeoInput<'a> {
    pub site_name: &'a str,
    pub tagline: &'a str,
    pub overall_label: &'a str,
    pub generated_at: &'a str,
    pub up_count: usize,
    pub total_count: usize,
    pub services: &'a [(&'a str, &'a str)],
    pub is_authenticated: bool,
}

#[must_use]
pub fn build_dashboard_seo(
    ctx: &AppCtx,
    headers: &HeaderMap,
    input: &DashboardSeoInput<'_>,
) -> PageSeo {
    let page_title = format!("Status · {}", input.site_name);
    let description = if input.total_count > 0 {
        format!(
            "{}. {} of {} monitored services are operational on {}. View 30-day uptime history, live response times, and incident updates.",
            input.overall_label, input.up_count, input.total_count, input.site_name
        )
    } else {
        format!(
            "Live service status for {}. View 30-day uptime history, live checks, and incident updates.",
            input.site_name
        )
    };

    if input.is_authenticated {
        return PageSeo::private_default(page_title, description, input.site_name.to_string());
    }

    let canonical = absolute_url(ctx, Some(headers), crate::routes::status::show_status());
    let service_items: Vec<Value> = input
        .services
        .iter()
        .enumerate()
        .map(|(idx, (name, url))| {
            json!({
                "@type": "ListItem",
                "position": idx + 1,
                "name": name,
                "url": url
            })
        })
        .collect();
    let json_ld = json!({
        "@context": "https://schema.org",
        "@graph": [
            organization_entity(ctx, Some(headers), input.site_name),
            website_entity(ctx, Some(headers), input.site_name, input.tagline),
            {
                "@type": "WebPage",
                "@id": format!("{canonical}#webpage"),
                "url": canonical,
                "name": page_title,
                "description": description,
                "inLanguage": "en-US",
                "dateModified": input.generated_at,
                "isPartOf": { "@id": format!("{canonical}#website") }
            },
            {
                "@type": "ItemList",
                "@id": format!("{canonical}#services"),
                "name": "Monitored services",
                "numberOfItems": service_items.len(),
                "itemListElement": service_items
            }
        ]
    });

    PageSeo {
        full_title: page_title,
        description,
        canonical_url: Some(canonical.clone()),
        robots: Robots::Index,
        og_type: "website",
        og_site_name: input.site_name.to_string(),
        og_image_url: Some(og_image_url(ctx, Some(headers))),
        og_image_alt: OG_IMAGE_ALT.to_string(),
        article_published_time: None,
        article_modified_time: None,
        alternates: public_alternates(ctx, Some(headers), Some(&canonical)),
        json_ld: vec![json_ld],
    }
}

/// Build SEO metadata for the incident history list (`/incidents`).
#[must_use]
pub fn build_incidents_seo(
    ctx: &AppCtx,
    headers: &HeaderMap,
    site_name: &str,
    ongoing_only: bool,
) -> PageSeo {
    let page_title = if ongoing_only {
        format!("Ongoing incidents · {site_name}")
    } else {
        format!("Incidents · {site_name}")
    };
    let description = format!(
        "Open and resolved incident reports for {site_name}, with timestamped updates and recovery notes."
    );
    let home_url = absolute_url(ctx, Some(headers), crate::routes::status::show_status());
    let canonical = absolute_url(
        ctx,
        Some(headers),
        crate::routes::incidents::list_incidents(),
    );
    let breadcrumb_id = format!("{canonical}#breadcrumb");
    let json_ld = if ongoing_only {
        Vec::new()
    } else {
        vec![json!({
            "@context": "https://schema.org",
            "@graph": [
                organization_entity(ctx, Some(headers), site_name),
                website_entity(ctx, Some(headers), site_name, &description),
                {
                    "@type": "CollectionPage",
                    "@id": format!("{canonical}#webpage"),
                    "url": canonical,
                    "name": page_title,
                    "description": description,
                    "inLanguage": "en-US",
                    "isPartOf": { "@id": format!("{home_url}#website") },
                    "breadcrumb": { "@id": breadcrumb_id }
                },
                breadcrumb_entity(
                    &breadcrumb_id,
                    &[("Status", home_url), ("Incidents", canonical.clone())],
                )
            ]
        })]
    };

    PageSeo {
        full_title: page_title,
        description,
        canonical_url: (!ongoing_only).then(|| canonical.clone()),
        robots: if ongoing_only {
            Robots::NoIndex
        } else {
            Robots::Index
        },
        og_type: "website",
        og_site_name: site_name.to_string(),
        og_image_url: Some(og_image_url(ctx, Some(headers))),
        og_image_alt: OG_IMAGE_ALT.to_string(),
        article_published_time: None,
        article_modified_time: None,
        alternates: public_alternates(ctx, Some(headers), Some(&canonical)),
        json_ld,
    }
}

/// Input metadata for an incident detail page (`/incidents/{id}`).
pub struct IncidentDetailSeoInput<'a> {
    pub site_name: &'a str,
    pub incident_id: &'a str,
    pub title: &'a str,
    pub body_md: &'a str,
    pub created_at: &'a str,
    pub updated_at: &'a str,
}

/// Build SEO metadata for a public incident detail page (`/incidents/{id}`).
#[must_use]
pub fn build_incident_detail_seo(
    ctx: &AppCtx,
    headers: &HeaderMap,
    input: &IncidentDetailSeoInput<'_>,
) -> PageSeo {
    let site_name = input.site_name;
    let incident_id = input.incident_id;
    let title = input.title;
    let body_md = input.body_md;
    let created_at = input.created_at;
    let updated_at = input.updated_at;
    let page_title = format!("{title} · {site_name}");
    let excerpt = strip_markdown_excerpt(body_md, 160);
    let description = if excerpt.is_empty() {
        format!("Incident report and status timeline on {site_name}.")
    } else {
        excerpt
    };

    let home_url = absolute_url(ctx, Some(headers), crate::routes::status::show_status());
    let incidents_url = absolute_url(
        ctx,
        Some(headers),
        crate::routes::incidents::list_incidents(),
    );
    let canonical = absolute_url(
        ctx,
        Some(headers),
        &crate::routes::incidents::show_incident(incident_id),
    );
    let breadcrumb_id = format!("{canonical}#breadcrumb");
    let json_ld = json!({
        "@context": "https://schema.org",
        "@graph": [
            organization_entity(ctx, Some(headers), site_name),
            {
                "@type": "Article",
                "@id": format!("{canonical}#article"),
                "url": canonical,
                "headline": title,
                "description": description,
                "datePublished": created_at,
                "dateModified": updated_at,
                "publisher": { "@id": format!("{home_url}#organization") }
            },
            breadcrumb_entity(
                &breadcrumb_id,
                &[
                    ("Status", home_url),
                    ("Incidents", incidents_url),
                    (title, canonical.clone()),
                ],
            )
        ]
    });

    PageSeo {
        full_title: page_title,
        description,
        canonical_url: Some(canonical.clone()),
        robots: Robots::Index,
        og_type: "article",
        og_site_name: site_name.to_string(),
        og_image_url: Some(og_image_url(ctx, Some(headers))),
        og_image_alt: OG_IMAGE_ALT.to_string(),
        article_published_time: Some(created_at.to_string()),
        article_modified_time: Some(updated_at.to_string()),
        alternates: public_alternates(ctx, Some(headers), Some(&canonical)),
        json_ld: vec![json_ld],
    }
}

/// Build SEO metadata for the sign-in page (`/login`).
#[must_use]
pub fn build_login_seo(ctx: &AppCtx, headers: &HeaderMap, site_name: &str) -> PageSeo {
    PageSeo {
        full_title: format!("Sign in · {site_name}"),
        description: format!(
            "Sign in to {site_name} with a 6-digit email code to manage monitors, incidents, and maintenance."
        ),
        canonical_url: None,
        robots: Robots::NoIndex,
        og_type: "website",
        og_site_name: site_name.to_string(),
        og_image_url: Some(og_image_url(ctx, Some(headers))),
        og_image_alt: OG_IMAGE_ALT.to_string(),
        article_published_time: None,
        article_modified_time: None,
        alternates: Vec::new(),
        json_ld: Vec::new(),
    }
}

/// Render the Open Graph, Twitter Card, discovery, and JSON-LD tags for `Page::head`.
#[must_use]
pub fn seo_head_tags(seo: &PageSeo) -> Markup {
    maud! {
        link rel="sitemap" type="application/xml" href=(crate::routes::seo::sitemap_xml()) title="Sitemap";
        @for alt in &seo.alternates {
            link rel="alternate" type=(alt.media_type) href=(alt.href) title=(alt.title);
        }
        meta property="og:site_name" content=(seo.og_site_name);
        meta property="og:locale" content="en_US";
        meta property="og:type" content=(seo.og_type);
        meta property="og:title" content=(seo.full_title);
        meta property="og:description" content=(seo.description);
        @if let Some(ref canonical) = seo.canonical_url {
            meta property="og:url" content=(canonical);
        }
        @if let Some(ref img) = seo.og_image_url {
            meta property="og:image" content=(img);
            meta property="og:image:type" content="image/png";
            meta property="og:image:width" content=(OG_IMAGE_WIDTH);
            meta property="og:image:height" content=(OG_IMAGE_HEIGHT);
            meta property="og:image:alt" content=(seo.og_image_alt);
        }
        @if let Some(ref published) = seo.article_published_time {
            meta property="article:published_time" content=(published);
        }
        @if let Some(ref modified) = seo.article_modified_time {
            meta property="article:modified_time" content=(modified);
        }
        meta name="twitter:card" content=(if seo.og_image_url.is_some() { "summary_large_image" } else { "summary" });
        meta name="twitter:title" content=(seo.full_title);
        meta name="twitter:description" content=(seo.description);
        @if let Some(ref img) = seo.og_image_url {
            meta name="twitter:image" content=(img);
            meta name="twitter:image:alt" content=(seo.og_image_alt);
        }
        @for schema in &seo.json_ld {
            @match json_ld(schema) {
                Ok(tag) => { (tag) }
                Err(err) => { (log_json_ld_error(&err)) }
            }
        }
    }
}

fn log_json_ld_error(err: &SlabError) -> Markup {
    tracing::warn!(error = %err, "skipped a JSON-LD block that failed to serialize");
    maud! {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, Method, Request};

    fn request_with_host(path: &str, host: &str) -> Request<Body> {
        Request::builder()
            .method(Method::GET)
            .uri(path)
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn discovery_files_skip_shared_caches_when_urls_come_from_the_host_header() {
        let unpinned = crate::test_app().await;
        for path in ["/robots.txt", "/sitemap.xml", "/llms.txt"] {
            let res = unpinned
                .request(request_with_host(path, "attacker.example"))
                .await;
            res.assert_ok().assert_header("cache-control", "no-store");
            assert!(res.text().contains("attacker.example"), "{path}");
        }

        let pinned =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        for (path, cache_control) in [
            ("/robots.txt", "public, max-age=3600"),
            ("/sitemap.xml", "public, max-age=300"),
            ("/llms.txt", "public, max-age=300"),
        ] {
            let res = pinned
                .request(request_with_host(path, "attacker.example"))
                .await;
            res.assert_ok()
                .assert_header("cache-control", cache_control);
            assert!(!res.text().contains("attacker.example"), "{path}");
        }
    }

    #[test]
    fn head_tags_escape_script_breakout_in_json_ld() {
        let mut seo = PageSeo::private_default("T".into(), "D".into(), "S".into());
        seo.json_ld
            .push(json!({ "headline": "</script><img src=x>&\u{2028}" }));
        let out = seo_head_tags(&seo).into_string();
        assert!(out.contains("\\u003c/script\\u003e\\u003cimg src=x\\u003e\\u0026\\u2028"));
        assert!(!out.contains("</script><img"));
    }

    #[test]
    fn markdown_excerpt_drops_syntax_links_and_html_tags() {
        let md = "## Root cause\n\n**Edge** cache stalled. See [docs](https://example.com).\n\n<script>alert(1)</script> a < b";
        let out = strip_markdown_excerpt(md, 200);
        assert_eq!(
            out,
            "Root cause Edge cache stalled. See docs. alert(1) a < b"
        );
    }

    #[test]
    fn truncate_words_respects_limit_and_word_boundaries() {
        assert_eq!(truncate_words("short text", 50), "short text");
        let out = truncate_words("one two three four five six", 15);
        assert_eq!(out, "one two...");
        assert!(out.chars().count() <= 15);
    }
}
