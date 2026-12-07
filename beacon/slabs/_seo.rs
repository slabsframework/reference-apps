use axum::http::{HeaderMap, HeaderValue};
use serde_json::{json, Value};
use slabs::prelude::*;

pub const BEACON_REPO_URL: &str =
    "https://github.com/slabsframework/reference-apps/tree/main/beacon";
pub const SLABS_HOMEPAGE_URL: &str = "https://slabsframework.github.io/slabs/";
pub const SLABS_DOCS_URL: &str = "https://slabsframework.github.io/slabs/docs/";
pub const ROBOTS_INDEX: &str =
    "index, follow, max-image-preview:large, max-snippet:-1, max-video-preview:-1";
pub const ROBOTS_NOINDEX_FOLLOW: &str = "noindex, follow";
pub const ROBOTS_NOINDEX_NOFOLLOW: &str = "noindex, nofollow";

pub const OG_IMAGE_WIDTH: u32 = 1200;
pub const OG_IMAGE_HEIGHT: u32 = 630;
pub const OG_IMAGE_ALT: &str =
    "Beacon Probes uptime monitoring and live status page with 60-second HTTP checks";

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
    /// `ROBOTS_INDEX`: a canonical link asks search engines to index a URL, and a noindex
    /// directive asks them not to.
    pub canonical_url: Option<String>,
    pub robots: &'static str,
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
            robots: ROBOTS_NOINDEX_NOFOLLOW,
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

/// Single source of truth for homepage FAQ cards and `FAQPage` JSON-LD so visible HTML
/// and structured data always match 1:1.
#[must_use]
pub const fn homepage_faq_items() -> &'static [FaqItem] {
    &[
        FaqItem {
            question: "What is Beacon Probes?",
            answer: "Beacon Probes is an open-source uptime monitor and public status page. It checks HTTP endpoints every 60 seconds, tracks the last 60 check results per service, and publishes live status updates and incident reports. Teams can use a hosted instance or self-host a single server.",
        },
        FaqItem {
            question: "How often does Beacon Probes check monitored URLs?",
            answer: "Beacon Probes runs a scheduled HTTP GET or HEAD check against each monitored URL every 60 seconds. Each check records the HTTP status code, response latency in milliseconds, and timestamp. Results stream live to the public status dashboard over Server-Sent Events and are kept for 30 days.",
        },
        FaqItem {
            question: "How do alerts and incident escalations work?",
            answer: "Two consecutive failed checks open an incident automatically. Confirmed email subscribers get an alert when that incident opens, and signed HMAC-SHA256 webhooks fire when incidents open, change, or resolve. Operators can acknowledge an outage in one click, and Beacon Probes escalates unacknowledged incidents after 15 minutes.",
        },
        FaqItem {
            question: "Can I self-host Beacon Probes on my own server?",
            answer: "Yes. Beacon Probes uses the MIT license and runs as a single server binary with a local data directory. It needs no separate database server or message queue, ships with Docker Compose and Caddy templates, and supports continuous automatic backups to S3-compatible object storage.",
        },
        FaqItem {
            question: "Does Beacon Probes provide an API and webhook integrations?",
            answer: "Yes. Monitor, incident, and status endpoints return JSON alongside HTML via content negotiation. Personal Access Tokens automate monitors and incidents, and each token has read or write access to one organization. Teams can also register outgoing signed webhooks for status events and send timestamped HMAC heartbeat check-ins from background jobs.",
        },
        FaqItem {
            question: "How does Beacon Probes protect private networks and secrets?",
            answer: "Outbound HTTP checks block loopback, link-local, and private network IP addresses to prevent server-side request forgery. Saved monitor Authorization headers and incoming heartbeat secrets are encrypted at rest with purpose-bound AES-256-GCM. Changes to monitors, incidents, organizations, settings, and API tokens are recorded in an audit log.",
        },
    ]
}

/// Single source of truth for homepage technical specification rows and `llms.txt`.
#[must_use]
pub const fn homepage_spec_items() -> &'static [SpecItem] {
    &[
        SpecItem {
            capability: "Check interval",
            detail: "Every 60 seconds via HTTP GET or HEAD",
        },
        SpecItem {
            capability: "Incident trigger",
            detail: "Opens automatically after 2 consecutive failed checks",
        },
        SpecItem {
            capability: "Outage escalation",
            detail: "Escalates unacknowledged incidents after 15 minutes",
        },
        SpecItem {
            capability: "Public status history",
            detail: "Last 60 checks per service with a live Server-Sent Events stream",
        },
        SpecItem {
            capability: "Check retention",
            detail: "30 days with automatic daily cleanup",
        },
        SpecItem {
            capability: "Network safety",
            detail: "Blocks loopback, link-local, and private IP ranges",
        },
        SpecItem {
            capability: "Secret encryption",
            detail: "Encrypts custom monitor headers and heartbeat secrets with AES-256-GCM",
        },
        SpecItem {
            capability: "API and webhooks",
            detail: "JSON API with organization-scoped read or write tokens, signed HMAC-SHA256 webhooks, and heartbeat check-ins",
        },
        SpecItem {
            capability: "Deployment and license",
            detail: "Hosted instance or a self-hosted single server under the MIT license",
        },
    ]
}

/// Build an absolute public URL for a path (preserving root trailing slash `/` cleanly).
#[must_use]
pub fn absolute_url(ctx: &AppCtx, headers: Option<&HeaderMap>, path: &str) -> String {
    ctx.public_url(headers, path)
}

/// `Cache-Control` value for crawler files that embed absolute URLs: `robots.txt`,
/// `sitemap.xml`, and `llms.txt`.
///
/// Shared caches may store these files only when their URLs do not depend on the request. Without
/// `SLABS_PUBLIC_URL`, the base URL comes from the `Host` or `X-Forwarded-Host` header, and a
/// cached copy would hand later visitors a host chosen by whoever filled the cache.
#[must_use]
pub fn discovery_cache_control(
    ctx: &AppCtx,
    headers: &HeaderMap,
    cacheable: &'static str,
) -> HeaderValue {
    if ctx.public_base_url(Some(headers)) == ctx.public_base_url(None) {
        HeaderValue::from_static(cacheable)
    } else {
        HeaderValue::from_static("no-store")
    }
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

/// Serialize a JSON-LD object for embedding inside `<script type="application/ld+json">`.
/// Escapes `<`, `>`, `&`, U+2028, and U+2029 the same way `json_script` does, so untrusted
/// incident titles and bodies cannot break out of the script element.
#[must_use]
pub fn safe_json_ld_string(value: &Value) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    let mut safe = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '<' => safe.push_str("\\u003c"),
            '>' => safe.push_str("\\u003e"),
            '&' => safe.push_str("\\u0026"),
            '\u{2028}' => safe.push_str("\\u2028"),
            '\u{2029}' => safe.push_str("\\u2029"),
            _ => safe.push(ch),
        }
    }
    safe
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

/// Build the complete homepage JSON-LD `@graph` (`Organization`, `WebSite`,
/// `SoftwareApplication`, `WebPage`, and `FAQPage`).
#[must_use]
pub fn homepage_json_ld(ctx: &AppCtx, headers: Option<&HeaderMap>, description: &str) -> Value {
    let home = absolute_url(ctx, headers, "/");
    let og_img = og_image_url(ctx, headers);
    let faq_entities: Vec<Value> = homepage_faq_items()
        .iter()
        .map(|item| {
            json!({
                "@type": "Question",
                "name": item.question,
                "acceptedAnswer": {
                    "@type": "Answer",
                    "text": item.answer
                }
            })
        })
        .collect();

    json!({
        "@context": "https://schema.org",
        "@graph": [
            organization_entity(ctx, headers, "Beacon Probes"),
            website_entity(ctx, headers, "Beacon Probes", description),
            {
                "@type": "SoftwareApplication",
                "@id": format!("{home}#software"),
                "name": "Beacon Probes",
                "description": description,
                "url": home,
                "image": og_img,
                "applicationCategory": "DeveloperApplication",
                "applicationSubCategory": "Uptime Monitoring and Status Page",
                "operatingSystem": "Web browser; self-hosted on Linux or Docker",
                "softwareVersion": env!("CARGO_PKG_VERSION"),
                "license": "https://opensource.org/licenses/MIT",
                "isAccessibleForFree": true,
                "codeRepository": BEACON_REPO_URL,
                "offers": {
                    "@type": "Offer",
                    "price": "0",
                    "priceCurrency": "USD"
                },
                "featureList": [
                    "Scheduled 60-second HTTP GET and HEAD endpoint checks",
                    "Public status page with 60-check uptime history and live Server-Sent Events stream",
                    "Automatic incident creation after two consecutive failed checks",
                    "Double opt-in subscriber email alerts when incidents open and signed HMAC-SHA256 webhooks",
                    "Unacknowledged outage escalation after 15 minutes",
                    "SSRF protection blocking private network ranges and AES-256-GCM secret encryption",
                    "JSON API with organization-scoped read or write Personal Access Tokens and incoming heartbeat check-ins",
                    "Self-hostable single server binary under the MIT license"
                ],
                "publisher": {
                    "@id": format!("{home}#organization")
                }
            },
            {
                "@type": "WebPage",
                "@id": format!("{home}#webpage"),
                "url": home,
                "name": "Beacon Probes · Uptime monitor and live status page",
                "description": description,
                "inLanguage": "en-US",
                "isPartOf": {
                    "@id": format!("{home}#website")
                },
                "about": {
                    "@id": format!("{home}#software")
                },
                "primaryImageOfPage": {
                    "@type": "ImageObject",
                    "url": og_img,
                    "width": OG_IMAGE_WIDTH,
                    "height": OG_IMAGE_HEIGHT
                }
            },
            {
                "@type": "FAQPage",
                "@id": format!("{home}#faq"),
                "url": home,
                "mainEntity": faq_entities
            }
        ]
    })
}

/// Build SEO metadata for the public status dashboard (`/dashboard`).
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
    let page_title = format!("Live status dashboard · {}", input.site_name);
    let description = if input.total_count > 0 {
        format!(
            "{}. {} of {} monitored services are healthy on {}, with 60-check uptime history, live response times, and incident updates.",
            input.overall_label, input.up_count, input.total_count, input.site_name
        )
    } else {
        format!(
            "Live service health dashboard for {}. View 60-check uptime history, live HTTP probe results, and active incidents.",
            input.site_name
        )
    };

    if input.is_authenticated {
        return PageSeo::private_default(page_title, description, input.site_name.to_string());
    }

    let home_url = absolute_url(ctx, Some(headers), crate::routes::status::show_home());
    let canonical = absolute_url(ctx, Some(headers), crate::routes::status::show_status());
    let breadcrumb_id = format!("{canonical}#breadcrumb");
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
                "isPartOf": { "@id": format!("{home_url}#website") },
                "breadcrumb": { "@id": breadcrumb_id }
            },
            breadcrumb_entity(
                &breadcrumb_id,
                &[("Home", home_url), ("Status dashboard", canonical.clone())],
            ),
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
        robots: ROBOTS_INDEX,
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

/// Build SEO metadata for the public incident history list (`/incidents`).
pub struct IncidentsListSeoInput<'a> {
    pub site_name: &'a str,
    pub tagline: &'a str,
    pub ongoing_only: bool,
    pub has_search: bool,
    pub has_cursor: bool,
    pub ongoing_count: i64,
    pub items: &'a [(&'a str, &'a str)],
    pub is_authenticated: bool,
}

#[must_use]
pub fn build_incidents_list_seo(
    ctx: &AppCtx,
    headers: &HeaderMap,
    input: &IncidentsListSeoInput<'_>,
) -> PageSeo {
    let is_filtered_view = input.ongoing_only || input.has_search || input.has_cursor;
    let page_title = if input.has_search {
        format!("Incident search · {}", input.site_name)
    } else if input.ongoing_only {
        format!("Ongoing incidents · {}", input.site_name)
    } else {
        format!("Incident history · {}", input.site_name)
    };
    let description = format!(
        "Open and resolved incident reports for {}, each with a severity level and status timeline. {}",
        input.site_name,
        if input.ongoing_count == 1 {
            "1 incident is ongoing.".to_string()
        } else {
            format!("{} incidents are ongoing.", input.ongoing_count)
        }
    );

    if input.is_authenticated {
        return PageSeo::private_default(page_title, description, input.site_name.to_string());
    }

    let home_url = absolute_url(ctx, Some(headers), crate::routes::status::show_home());
    let canonical = absolute_url(
        ctx,
        Some(headers),
        crate::routes::incidents::list_incidents(),
    );
    let breadcrumb_id = format!("{canonical}#breadcrumb");
    let incident_items: Vec<Value> = input
        .items
        .iter()
        .enumerate()
        .map(|(idx, (id, title))| {
            json!({
                "@type": "ListItem",
                "position": idx + 1,
                "name": title,
                "url": absolute_url(
                    ctx,
                    Some(headers),
                    &crate::routes::incidents::show_incident(id),
                )
            })
        })
        .collect();
    let json_ld = if is_filtered_view {
        Vec::new()
    } else {
        vec![json!({
            "@context": "https://schema.org",
            "@graph": [
                organization_entity(ctx, Some(headers), input.site_name),
                website_entity(ctx, Some(headers), input.site_name, input.tagline),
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
                    &[("Home", home_url), ("Incidents", canonical.clone())],
                ),
                {
                    "@type": "ItemList",
                    "@id": format!("{canonical}#incidents"),
                    "name": "Incident history",
                    "numberOfItems": incident_items.len(),
                    "itemListElement": incident_items
                }
            ]
        })]
    };

    PageSeo {
        full_title: page_title,
        description,
        canonical_url: (!is_filtered_view).then(|| canonical.clone()),
        robots: if is_filtered_view {
            ROBOTS_NOINDEX_FOLLOW
        } else {
            ROBOTS_INDEX
        },
        og_type: "website",
        og_site_name: input.site_name.to_string(),
        og_image_url: Some(og_image_url(ctx, Some(headers))),
        og_image_alt: OG_IMAGE_ALT.to_string(),
        article_published_time: None,
        article_modified_time: None,
        alternates: public_alternates(ctx, Some(headers), Some(&canonical)),
        json_ld,
    }
}

/// Build SEO metadata for the login and signup page (`/login`).
#[must_use]
pub fn build_login_seo(ctx: &AppCtx, headers: &HeaderMap, site_name: &str) -> PageSeo {
    PageSeo {
        full_title: format!("Sign in · {site_name}"),
        description: "Sign in or create a Beacon Probes account to monitor HTTP endpoints, publish a live status page, and send incident alerts.".to_string(),
        canonical_url: None,
        robots: ROBOTS_NOINDEX_FOLLOW,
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

/// Render all SEO, Open Graph, Twitter Card, discovery, and JSON-LD tags to inject into `<head>`.
#[must_use]
pub fn render_seo_head_tags(ctx: &AppCtx, seo: &PageSeo) -> String {
    let mut tags = maud! {
        meta name="robots" content=(seo.robots);
        link rel="sitemap" type="application/xml" href=(crate::routes::seo::sitemap_xml()) title="Sitemap";
        @if let Some(ref canonical) = seo.canonical_url {
            link rel="canonical" href=(canonical);
        }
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
        link rel="icon" href=(crate::routes::pwa::favicon()) sizes="32x32";
        link rel="icon" type="image/svg+xml" href=(ctx.assets.url("icon.svg"));
        link rel="apple-touch-icon" sizes="180x180" href=(ctx.assets.url("apple-touch-icon.png"));
    }
    .into_string();

    for schema in &seo.json_ld {
        tags.push_str("<script type=\"application/ld+json\">");
        tags.push_str(&safe_json_ld_string(schema));
        tags.push_str("</script>");
    }

    tags
}

/// Escape text safely for XML elements (`<loc>`, `<lastmod>`).
#[must_use]
pub fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Normalize an RFC3339 database timestamp to W3C Datetime (`YYYY-MM-DDTHH:MM:SSZ`) for sitemaps.
#[must_use]
pub fn format_sitemap_lastmod(raw: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(raw).ok().map(|dt| {
        dt.with_timezone(&chrono::Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    })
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
    fn json_ld_escapes_script_breakout_characters() {
        let value = json!({ "headline": "</script><img src=x>&\u{2028}" });
        let out = safe_json_ld_string(&value);
        assert!(!out.contains('<'));
        assert!(!out.contains('>'));
        assert!(!out.contains('&'));
        assert!(out.contains("\\u003c/script\\u003e\\u003cimg src=x\\u003e\\u0026\\u2028"));
        let round_trip: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(round_trip, value);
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

    #[test]
    fn sitemap_lastmod_normalizes_to_utc_seconds() {
        assert_eq!(
            format_sitemap_lastmod("2026-12-07T10:15:30.123456-05:00").as_deref(),
            Some("2026-12-07T15:15:30Z")
        );
        assert_eq!(format_sitemap_lastmod("not a date"), None);
    }
}
