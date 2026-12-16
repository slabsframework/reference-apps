//! Shared SSRF-safe probe runners for HTTP, SMTP (`EHLO`), and remote MCP
//! OAuth discovery, with capped plain-text failure diagnostics.

use serde_json::json;
use slabs::prelude::*;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::_helpers::{format_expected_status, parse_monitor_auth_header, status_matches};
pub use crate::discovered_slabs::_limits::ProbeType;

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SNIPPET_BYTES: usize = 8_192;
const MAX_ERROR_CHARS: usize = 256;

#[derive(Debug, Clone)]
pub struct ProbeOutcomeData {
    pub status: &'static str,
    pub status_code: Option<i64>,
    pub error_message: Option<String>,
    pub response_snippet: Option<String>,
    pub latency_ms: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct ProbeSpec<'a> {
    pub probe_type: ProbeType,
    pub target: &'a str,
    pub method: &'a str,
    pub expected_status: i64,
    pub auth_header_raw: Option<&'a str>,
    pub failure_status_on_mismatch: &'static str,
}

/// Sanitize and truncate a failure response snippet for safe plain-text display.
#[must_use]
pub fn sanitize_snippet(raw: &str) -> Option<String> {
    let redacted = redact::redact_text(raw);
    let trimmed = redacted.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut cleaned = String::with_capacity(trimmed.len().min(MAX_SNIPPET_BYTES));
    for ch in trimmed.chars() {
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            if cleaned.len() + ch.len_utf8() > MAX_SNIPPET_BYTES {
                cleaned.push_str("\n\n[truncated at 8 KB]");
                break;
            }
            cleaned.push(ch);
        }
    }
    if cleaned.trim().is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn short_error(raw: &str) -> String {
    redact::redact_text(raw)
        .chars()
        .take(MAX_ERROR_CHARS)
        .collect()
}

pub async fn run_probe(ctx: &AppCtx, spec: ProbeSpec<'_>) -> ProbeOutcomeData {
    match spec.probe_type {
        ProbeType::Http => run_http_probe(ctx, spec).await,
        ProbeType::Smtp => run_smtp_probe(spec.target).await,
        ProbeType::Mcp => run_mcp_probe(ctx, spec.target).await,
    }
}

async fn run_http_probe(ctx: &AppCtx, spec: ProbeSpec<'_>) -> ProbeOutcomeData {
    let client = ctx.http_client();
    let mut req = match spec.method.trim().to_ascii_uppercase().as_str() {
        "HEAD" => client.head(spec.target),
        _ => client.get(spec.target),
    }
    .header("user-agent", "BeaconProbes/1.0")
    .timeout(PROBE_TIMEOUT);

    if let Some(raw_header) = spec.auth_header_raw {
        if let Ok((h_name, h_val)) = parse_monitor_auth_header(raw_header) {
            req = req.header(h_name, h_val);
        }
    }

    let started = Instant::now();
    let response = req.send().await;
    let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);

    match response {
        Ok(resp) => {
            let code = i64::from(resp.status().as_u16());
            if status_matches(code, spec.expected_status) {
                return ProbeOutcomeData {
                    status: "up",
                    status_code: Some(code),
                    error_message: None,
                    response_snippet: None,
                    latency_ms,
                };
            }

            let mut snippet = format!(
                "HTTP {} {}\n",
                code,
                resp.status().canonical_reason().unwrap_or("")
            );
            for header_name in [
                "content-type",
                "server",
                "x-request-id",
                "cf-ray",
                "retry-after",
                "location",
            ] {
                if let Some(val) = resp
                    .headers()
                    .get(header_name)
                    .and_then(|v| v.to_str().ok())
                {
                    snippet.push_str(&format!("{header_name}: {val}\n"));
                }
            }
            if let Ok(Ok(body_bytes)) =
                tokio::time::timeout(Duration::from_secs(2), resp.bytes()).await
            {
                let take = body_bytes.len().min(MAX_SNIPPET_BYTES);
                if take > 0 {
                    snippet.push('\n');
                    let slice = body_bytes.get(..take).unwrap_or_default();
                    snippet.push_str(&String::from_utf8_lossy(slice));
                    if body_bytes.len() > take {
                        snippet.push_str("\n\n[truncated at 8 KB]");
                    }
                }
            }

            ProbeOutcomeData {
                status: spec.failure_status_on_mismatch,
                status_code: Some(code),
                error_message: Some(format!(
                    "Expected HTTP {}, got HTTP {code}",
                    format_expected_status(spec.expected_status)
                )),
                response_snippet: sanitize_snippet(&snippet),
                latency_ms,
            }
        }
        Err(err) => {
            let full = redact::redact_text(&err.to_string());
            ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some(short_error(&full)),
                response_snippet: sanitize_snippet(&format!("Request error:\n{full}")),
                latency_ms,
            }
        }
    }
}

/// Reject loopback, private, link-local, unspecified, documentation, and multicast IPs.
#[must_use]
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
            let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19);
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || is_cgnat
                || is_benchmark
                || o[0] == 0)
        }
        IpAddr::V6(v6) => {
            let seg0 = v6.segments()[0];
            let is_ula = (seg0 & 0xfe00) == 0xfc00;
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(mapped));
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ula
                || is_link_local)
        }
    }
}

/// Parse an SMTP target (`mail.example.com`, `mail.example.com:587`, or `smtp://mail.example.com:25`)
/// into `(host, port)`.
pub fn parse_smtp_target(raw: &str) -> Result<(String, u16), &'static str> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("smtp://")
        .or_else(|| trimmed.strip_prefix("SMTP://"))
        .unwrap_or(trimmed);
    let stripped = stripped.split('/').next().unwrap_or(stripped).trim();
    if stripped.is_empty() || stripped.contains('@') || stripped.chars().any(char::is_whitespace) {
        return Err(
            "Enter a valid mail server hostname, such as mail.example.com or mail.example.com:587.",
        );
    }
    let (host, port) = if let Some((h, p)) = stripped.rsplit_once(':') {
        let parsed_port = p
            .parse::<u16>()
            .ok()
            .filter(|&port| port > 0)
            .ok_or("SMTP port must be between 1 and 65535.")?;
        (h, parsed_port)
    } else {
        (stripped, 25)
    };
    if host.is_empty()
        || host.starts_with('-')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err("Enter a valid mail server hostname.");
    }
    Ok((host.to_ascii_lowercase(), port))
}

async fn read_smtp_reply<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    transcript: &mut String,
) -> Result<u16, String> {
    let mut code: Option<u16> = None;
    for _ in 0..32 {
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("SMTP read error: {e}"))?;
        if bytes == 0 {
            return Err("SMTP server closed connection unexpectedly".to_string());
        }
        transcript.push_str("< ");
        transcript.push_str(&line);
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.len() >= 3 {
            if let Ok(parsed) = trimmed[..3].parse::<u16>() {
                code = Some(parsed);
            }
        }
        let continuation = trimmed.as_bytes().get(3) == Some(&b'-');
        if !continuation {
            break;
        }
    }
    code.ok_or_else(|| "SMTP server sent an unreadable reply".to_string())
}

async fn run_smtp_probe(target: &str) -> ProbeOutcomeData {
    let started = Instant::now();
    let (host, port) = match parse_smtp_target(target) {
        Ok(pair) => pair,
        Err(msg) => {
            return ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some(msg.to_string()),
                response_snippet: sanitize_snippet(msg),
                latency_ms: 0,
            };
        }
    };

    let mut transcript = format!("Target: {host}:{port}\n");
    let resolved = match tokio::time::timeout(
        PROBE_TIMEOUT,
        tokio::net::lookup_host((host.as_str(), port)),
    )
    .await
    {
        Ok(Ok(addrs)) => addrs.collect::<Vec<SocketAddr>>(),
        Ok(Err(err)) => {
            let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            let msg = format!("DNS lookup failed: {err}");
            transcript.push_str(&msg);
            return ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some(short_error(&msg)),
                response_snippet: sanitize_snippet(&transcript),
                latency_ms,
            };
        }
        Err(_) => {
            let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            return ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some("DNS lookup timed out".to_string()),
                response_snippet: sanitize_snippet(&format!("{transcript}DNS lookup timed out")),
                latency_ms,
            };
        }
    };

    let public_addr = resolved.into_iter().find(|addr| is_public_ip(addr.ip()));
    let Some(addr) = public_addr else {
        let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let msg = "Blocked private or loopback address";
        return ProbeOutcomeData {
            status: "down",
            status_code: None,
            error_message: Some(msg.to_string()),
            response_snippet: sanitize_snippet(&format!("{transcript}{msg}")),
            latency_ms,
        };
    };

    let handshake = tokio::time::timeout(PROBE_TIMEOUT, async {
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|e| format!("TCP connect failed: {e}"))?;
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        let banner = read_smtp_reply(&mut reader, &mut transcript).await?;
        if banner != 220 {
            return Err(format!("Expected SMTP 220 banner, got {banner}"));
        }

        let ehlo = "EHLO beaconprobes.local\r\n";
        transcript.push_str("> EHLO beaconprobes.local\n");
        write_half
            .write_all(ehlo.as_bytes())
            .await
            .map_err(|e| format!("EHLO write failed: {e}"))?;

        let ehlo_code = read_smtp_reply(&mut reader, &mut transcript).await?;
        if !(200..=299).contains(&ehlo_code) {
            return Err(format!("Expected SMTP 250 EHLO reply, got {ehlo_code}"));
        }

        if let Err(err) = write_half.write_all(b"QUIT\r\n").await {
            tracing::debug!(error = %err, "SMTP QUIT write ignored after successful EHLO");
        }
        Ok(i64::from(ehlo_code))
    })
    .await;

    let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    match handshake {
        Ok(Ok(code)) => ProbeOutcomeData {
            status: "up",
            status_code: Some(code),
            error_message: None,
            response_snippet: None,
            latency_ms,
        },
        Ok(Err(msg)) => {
            transcript.push_str(&format!("\nError: {msg}"));
            ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some(short_error(&msg)),
                response_snippet: sanitize_snippet(&transcript),
                latency_ms,
            }
        }
        Err(_) => {
            transcript.push_str("\nError: SMTP handshake timed out");
            ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some("SMTP handshake timed out".to_string()),
                response_snippet: sanitize_snippet(&transcript),
                latency_ms,
            }
        }
    }
}

/// Extract `resource_metadata="..."` from an HTTP `WWW-Authenticate` header.
#[must_use]
pub fn extract_resource_metadata_url(header_val: &str) -> Option<String> {
    let lower = header_val.to_ascii_lowercase();
    let idx = lower.find("resource_metadata=")?;
    let rest = header_val.get(idx + "resource_metadata=".len()..)?;
    if let Some(after_quote) = rest.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return after_quote.get(..end).map(str::to_string);
    }
    let token = rest
        .split([',', ' ', ';'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(token.to_string())
}

fn extract_host(url: &str) -> Option<String> {
    let after = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = after.split('/').next()?;
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

/// Check the public unauthenticated OAuth discovery flow for a remote MCP server:
/// 1. POST `initialize` returns 401 with same-host HTTPS `resource_metadata` in `WWW-Authenticate`.
/// 2. Protected resource metadata lists `resource` and at least one `authorization_servers` entry.
/// 3. Authorization server metadata exposes `authorization_endpoint`, `token_endpoint`, and `S256`.
async fn run_mcp_probe(ctx: &AppCtx, target_url: &str) -> ProbeOutcomeData {
    let started = Instant::now();
    let client = ctx.http_client();
    let mut log = format!("MCP discovery check for {target_url}\n");

    let init_payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "BeaconProbes", "version": "1.0" }
        }
    });

    let init_resp = match client
        .post(target_url)
        .header("user-agent", "BeaconProbes/1.0")
        .header("accept", "application/json, text/event-stream")
        .json(&init_payload)
        .timeout(PROBE_TIMEOUT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            let msg = format!("Step 1 initialize request failed: {err}");
            log.push_str(&msg);
            return ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some(short_error(&msg)),
                response_snippet: sanitize_snippet(&log),
                latency_ms,
            };
        }
    };

    let init_code = i64::from(init_resp.status().as_u16());
    log.push_str(&format!("Step 1 POST initialize -> HTTP {init_code}\n"));
    if init_code != 401 {
        let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let msg =
            format!("Expected HTTP 401 from unauthenticated initialize, got HTTP {init_code}");
        log.push_str(&msg);
        return ProbeOutcomeData {
            status: "down",
            status_code: Some(init_code),
            error_message: Some(msg),
            response_snippet: sanitize_snippet(&log),
            latency_ms,
        };
    }

    let www_auth = init_resp
        .headers()
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(metadata_url) = extract_resource_metadata_url(www_auth) else {
        let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let msg = "WWW-Authenticate header missing resource_metadata URL";
        log.push_str(&format!("WWW-Authenticate: {www_auth}\n{msg}"));
        return ProbeOutcomeData {
            status: "down",
            status_code: Some(init_code),
            error_message: Some(msg.to_string()),
            response_snippet: sanitize_snippet(&log),
            latency_ms,
        };
    };

    if !metadata_url.starts_with("https://")
        || extract_host(&metadata_url) != extract_host(target_url)
    {
        let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let msg = "resource_metadata URL must use https on the same host";
        log.push_str(&format!("resource_metadata: {metadata_url}\n{msg}"));
        return ProbeOutcomeData {
            status: "down",
            status_code: Some(init_code),
            error_message: Some(msg.to_string()),
            response_snippet: sanitize_snippet(&log),
            latency_ms,
        };
    }

    log.push_str(&format!("Step 2 GET {metadata_url}\n"));
    let meta_resp = match client
        .get(&metadata_url)
        .header("user-agent", "BeaconProbes/1.0")
        .timeout(PROBE_TIMEOUT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            let msg = format!("Step 2 resource metadata request failed: {err}");
            log.push_str(&msg);
            return ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some(short_error(&msg)),
                response_snippet: sanitize_snippet(&log),
                latency_ms,
            };
        }
    };
    let meta_code = i64::from(meta_resp.status().as_u16());
    let meta_json: serde_json::Value = match meta_resp.json().await {
        Ok(v) if (200..=299).contains(&meta_code) => v,
        _ => {
            let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            let msg = format!("Resource metadata returned invalid JSON or HTTP {meta_code}");
            log.push_str(&msg);
            return ProbeOutcomeData {
                status: "down",
                status_code: Some(meta_code),
                error_message: Some(msg),
                response_snippet: sanitize_snippet(&log),
                latency_ms,
            };
        }
    };

    let auth_server = meta_json
        .get("authorization_servers")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.starts_with("https://"));

    let Some(auth_server) = auth_server else {
        let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let msg = "Resource metadata missing an HTTPS authorization_servers entry";
        log.push_str(&format!("{msg}\n"));
        return ProbeOutcomeData {
            status: "down",
            status_code: Some(meta_code),
            error_message: Some(msg.to_string()),
            response_snippet: sanitize_snippet(&log),
            latency_ms,
        };
    };

    let well_known_url = format!(
        "{}/.well-known/oauth-authorization-server",
        auth_server.trim_end_matches('/')
    );
    log.push_str(&format!("Step 3 GET {well_known_url}\n"));
    let oauth_resp = match client
        .get(&well_known_url)
        .header("user-agent", "BeaconProbes/1.0")
        .timeout(PROBE_TIMEOUT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            let msg = format!("Step 3 OAuth metadata request failed: {err}");
            log.push_str(&msg);
            return ProbeOutcomeData {
                status: "down",
                status_code: None,
                error_message: Some(short_error(&msg)),
                response_snippet: sanitize_snippet(&log),
                latency_ms,
            };
        }
    };

    let oauth_code = i64::from(oauth_resp.status().as_u16());
    let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let oauth_json: serde_json::Value = match oauth_resp.json().await {
        Ok(v) if (200..=299).contains(&oauth_code) => v,
        _ => {
            let msg = format!("OAuth server metadata returned invalid JSON or HTTP {oauth_code}");
            log.push_str(&msg);
            return ProbeOutcomeData {
                status: "down",
                status_code: Some(oauth_code),
                error_message: Some(msg),
                response_snippet: sanitize_snippet(&log),
                latency_ms,
            };
        }
    };

    let has_auth = oauth_json
        .get("authorization_endpoint")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty());
    let has_token = oauth_json
        .get("token_endpoint")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty());
    let has_s256 = oauth_json
        .get("code_challenge_methods_supported")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("S256")));

    if has_auth && has_token && has_s256 {
        ProbeOutcomeData {
            status: "up",
            status_code: Some(oauth_code),
            error_message: None,
            response_snippet: None,
            latency_ms,
        }
    } else {
        let msg = "OAuth metadata missing authorization_endpoint, token_endpoint, or S256 support";
        log.push_str(msg);
        ProbeOutcomeData {
            status: "down",
            status_code: Some(oauth_code),
            error_message: Some(msg.to_string()),
            response_snippet: sanitize_snippet(&log),
            latency_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn parses_smtp_targets_and_blocks_invalid_hosts() {
        assert_eq!(
            parse_smtp_target("mail.example.com").unwrap(),
            ("mail.example.com".to_string(), 25)
        );
        assert_eq!(
            parse_smtp_target("smtp://mail.example.com:587").unwrap(),
            ("mail.example.com".to_string(), 587)
        );
        assert!(parse_smtp_target("-evil.example.com").is_err());
        assert!(parse_smtp_target("user@mail.example.com").is_err());
        assert!(parse_smtp_target("mail.example.com:0").is_err());
    }

    #[test]
    fn rejects_private_and_loopback_ips_for_smtp_ssrf() {
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
        assert!(!is_public_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
    }

    #[test]
    fn extracts_mcp_resource_metadata_header() {
        let header = r#"Bearer realm="mcp", resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource""#;
        assert_eq!(
            extract_resource_metadata_url(header).as_deref(),
            Some("https://mcp.example.com/.well-known/oauth-protected-resource")
        );
        assert!(extract_resource_metadata_url("Bearer realm=\"api\"").is_none());
    }

    #[test]
    fn truncates_and_sanitizes_large_failure_snippets() {
        let big = "A".repeat(MAX_SNIPPET_BYTES + 200);
        let snippet = sanitize_snippet(&big).unwrap();
        assert!(snippet.ends_with("[truncated at 8 KB]"));
        assert!(snippet.len() < MAX_SNIPPET_BYTES + 64);
    }
}
