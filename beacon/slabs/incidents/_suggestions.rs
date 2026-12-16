//! Past-incident title and update suggestions ranked by relevance, frequency,
//! and recency, with automatic service-name substitution (zero AI required).

use slabs::prelude::*;
use std::collections::{HashMap, HashSet};

const MAX_SUGGESTIONS: usize = 5;
const HISTORY_LIMIT: i64 = 150;

fn squish_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_service_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        many => {
            let init = many
                .get(..many.len().saturating_sub(1))
                .unwrap_or_default()
                .join(", ");
            let last = many.last().map(String::as_str).unwrap_or("");
            format!("{init}, and {last}")
        }
    }
}

/// Swap a past incident's single affected service name with the current incident's service names.
#[must_use]
pub fn adapt_suggestion(
    text: &str,
    source_services: &[String],
    target_services: &[String],
) -> String {
    let clean = squish_whitespace(text);
    if source_services.len() == 1
        && !target_services.is_empty()
        && source_services != target_services
    {
        if let Some(src) = source_services.first() {
            if !src.is_empty() {
                let replacement = format_service_list(target_services);
                return clean.replace(src, &replacement);
            }
        }
    }
    clean
}

fn rank_entries(entries: Vec<(String, bool)>, fallbacks: &[&str], limit: usize) -> Vec<String> {
    let mut counts: HashMap<String, (bool, usize, usize)> = HashMap::new();
    for (idx, (text, related)) in entries.into_iter().enumerate() {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.len() > 160 {
            continue;
        }
        let key = trimmed.to_string();
        let entry = counts.entry(key).or_insert((related, 0, idx));
        entry.0 = entry.0 || related;
        entry.1 = entry.1.saturating_add(1);
    }

    let mut ranked: Vec<(String, bool, usize, usize)> = counts
        .into_iter()
        .map(|(text, (related, count, first_idx))| (text, related, count, first_idx))
        .collect();

    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
    });

    let mut out: Vec<String> = ranked.into_iter().map(|(t, _, _, _)| t).collect();
    for fb in fallbacks {
        if out.len() >= limit {
            break;
        }
        if !out.iter().any(|existing| existing == fb) {
            out.push((*fb).to_string());
        }
    }
    out.truncate(limit);
    out
}

pub async fn load_title_suggestions(reader: &sqlx::SqlitePool) -> SlabResult<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT title FROM status_incidents \
         ORDER BY updated_at DESC, id DESC \
         LIMIT ?",
    )
    .bind(HISTORY_LIMIT)
    .fetch_all(reader)
    .await?;

    let entries = rows
        .into_iter()
        .map(|(title,)| (squish_whitespace(&title), false))
        .collect();
    Ok(rank_entries(
        entries,
        &[
            "Elevated API error rate",
            "Slow checkout responses",
            "Partial service disruption",
        ],
        MAX_SUGGESTIONS,
    ))
}

pub async fn load_opening_update_suggestions(reader: &sqlx::SqlitePool) -> SlabResult<Vec<String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT incident_id, body_md \
         FROM incident_updates \
         WHERE created_by IS NOT NULL \
         ORDER BY created_at ASC, id ASC \
         LIMIT ?",
    )
    .bind(HISTORY_LIMIT)
    .fetch_all(reader)
    .await?;

    let mut seen_incidents = HashSet::new();
    let mut entries = Vec::new();
    for (inc_id, body) in rows {
        if seen_incidents.insert(inc_id) {
            entries.push((squish_whitespace(&body), false));
        }
    }

    Ok(rank_entries(
        entries,
        &[
            "Investigating elevated error rates. Next update in 15 minutes.",
            "Identified the cause and preparing a fix.",
            "Monitoring partial degradation while traffic reroutes.",
        ],
        MAX_SUGGESTIONS,
    ))
}

pub async fn load_followup_suggestions(
    reader: &sqlx::SqlitePool,
    current_incident_id: &str,
    target_service_names: &[String],
    current_status: &str,
) -> SlabResult<Vec<String>> {
    let target_set: HashSet<&str> = target_service_names.iter().map(String::as_str).collect();

    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT incident_id, body_md \
         FROM incident_updates \
         WHERE created_by IS NOT NULL AND incident_id != ? \
         ORDER BY created_at DESC, id DESC \
         LIMIT ?",
    )
    .bind(current_incident_id)
    .bind(HISTORY_LIMIT)
    .fetch_all(reader)
    .await?;

    let mut entries = Vec::with_capacity(rows.len());
    let mut service_cache: HashMap<String, Vec<String>> = HashMap::new();
    for (inc_id, body) in rows {
        let source_services = if let Some(cached) = service_cache.get(&inc_id) {
            cached.clone()
        } else {
            let names: Vec<(String,)> = sqlx::query_as(
                "SELECT m.name FROM incident_monitors im \
                 JOIN monitors m ON m.id = im.monitor_id \
                 WHERE im.incident_id = ? \
                 ORDER BY m.name ASC",
            )
            .bind(&inc_id)
            .fetch_all(reader)
            .await?;
            let list: Vec<String> = names.into_iter().map(|(n,)| n).collect();
            service_cache.insert(inc_id, list.clone());
            list
        };
        let related = source_services
            .iter()
            .any(|name| target_set.contains(name.as_str()));
        let adapted = adapt_suggestion(&body, &source_services, target_service_names);
        entries.push((adapted, related));
    }

    let fallbacks: &[&str] = match current_status {
        "resolved" => &[
            "Postmortem published after reviewing logs and metrics.",
            "Added extra alert coverage to catch this earlier next time.",
        ],
        "degraded" => &[
            "A fix is rolling out now. Watching error rates drop.",
            "All services are back to normal.",
            "Still investigating elevated latency. Next update in 15 minutes.",
        ],
        _ => &[
            "Identified the cause and deploying a fix now.",
            "Mitigation is live and error rates are dropping.",
            "All services are back to normal.",
        ],
    };

    Ok(rank_entries(entries, fallbacks, MAX_SUGGESTIONS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitutes_single_source_service_name_for_target_services() {
        let adapted = adapt_suggestion(
            "Core API is seeing elevated 502 errors.",
            &["Core API".to_string()],
            &["Checkout".to_string(), "Billing".to_string()],
        );
        assert_eq!(
            adapted,
            "Checkout and Billing is seeing elevated 502 errors."
        );
    }

    #[test]
    fn ranks_related_and_frequent_entries_first() {
        let ranked = rank_entries(
            vec![
                ("General note".to_string(), false),
                ("General note".to_string(), false),
                ("Service-specific fix".to_string(), true),
            ],
            &["Fallback"],
            4,
        );
        assert_eq!(
            ranked.first().map(String::as_str),
            Some("Service-specific fix")
        );
        assert_eq!(ranked.get(1).map(String::as_str), Some("General note"));
        assert_eq!(ranked.get(2).map(String::as_str), Some("Fallback"));
    }
}
