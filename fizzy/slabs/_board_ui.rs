use serde_json::json;
use slabs::prelude::*;
use time::{
    format_description::{well_known::Rfc3339, FormatItem},
    macros::format_description,
    OffsetDateTime,
};

const SHORT_DATE_FORMAT: &[FormatItem<'static>] = format_description!("[month repr:short] [day]");
const STAMP_DATE_FORMAT: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day], [year]");

use crate::discovered_slabs::_icons as icons;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ColInfo {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CardSummary {
    pub id: String,
    pub column_id: Option<String>,
    pub number: i64,
    pub title: String,
    pub creator_name: Option<String>,
    pub created_at: String,
    pub last_active_at: String,
    pub tags_csv: String,
    pub assignees_csv: String,
    pub is_golden: bool,
    pub is_closed: bool,
    pub closed_at: Option<String>,
    pub closed_by_name: Option<String>,
    pub is_postponed: bool,
    pub postponed_at: Option<String>,
    pub postponed_by_name: Option<String>,
    pub steps_total: i64,
    pub steps_done: i64,
    pub comments_count: i64,
}

/// Map a column's stored hex color to one of Fizzy's 9 official OKLCH card/column color classes.
#[must_use]
pub fn column_color_class(hex: &str) -> &'static str {
    match hex.trim().to_ascii_lowercase().as_str() {
        "#2563eb" | "#3b82f6" | "#7aa2f7" => "fz-color-default",
        "#d97706" | "#f59e0b" | "#e0af68" => "fz-color-3",
        "#7c3aed" | "#8b5cf6" | "#bb9af7" => "fz-color-6",
        "#059669" | "#10b981" | "#9ece6a" => "fz-color-4",
        "#06b6d4" | "#0891b2" | "#14b8a6" => "fz-color-5",
        "#a855f7" | "#9333ea" => "fz-color-7",
        "#e11d48" | "#ef4444" | "#ec4899" | "#f7768e" => "fz-color-8",
        "#78716c" | "#a16207" => "fz-color-2",
        _ => "fz-color-1",
    }
}

#[must_use]
pub fn count_fill_class(count: usize) -> &'static str {
    match count {
        0 => "fz-fill-0",
        1..=2 => "fz-fill-1",
        3..=4 => "fz-fill-2",
        5..=7 => "fz-fill-3",
        8..=11 => "fz-fill-4",
        _ => "fz-fill-5",
    }
}

#[must_use]
pub fn user_initials(name: &str) -> String {
    let out: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .map(|ch| ch.to_ascii_uppercase())
        .collect();
    if out.is_empty() {
        "?".to_string()
    } else {
        out
    }
}

#[must_use]
pub fn short_date(iso: &str) -> String {
    if let Some(formatted) = OffsetDateTime::parse(iso, &Rfc3339)
        .ok()
        .and_then(|dt| dt.format(SHORT_DATE_FORMAT).ok())
    {
        return formatted;
    }
    iso.split('T').next().unwrap_or(iso).to_string()
}

#[must_use]
pub fn stamp_date(iso: &str) -> String {
    if let Some(formatted) = OffsetDateTime::parse(iso, &Rfc3339)
        .ok()
        .and_then(|dt| dt.format(STAMP_DATE_FORMAT).ok())
    {
        return formatted;
    }
    iso.split('T').next().unwrap_or(iso).to_string()
}

pub fn render_stamp(
    is_closed: bool,
    closed_at: Option<&str>,
    closed_by: Option<&str>,
    is_postponed: bool,
    postponed_at: Option<&str>,
    postponed_by: Option<&str>,
) -> Markup {
    maud! {
        @if is_closed {
            div class="fz-stamp-closed" {
                span class="fz-stamp-title" { "Done" }
                @if let Some(at) = closed_at {
                    strong class="fz-stamp-date" { (stamp_date(at)) }
                }
                @if let Some(by) = closed_by {
                    span {
                        "by "
                        span class="fz-stamp-by" { (by) }
                    }
                }
            }
        } @else if is_postponed {
            div class="fz-stamp-closed fz-stamp-not-now" {
                span class="fz-stamp-title" { "Not Now" }
                @if let Some(at) = postponed_at {
                    strong class="fz-stamp-date" { (stamp_date(at)) }
                }
                @if let Some(by) = postponed_by {
                    span {
                        "by "
                        span class="fz-stamp-by" { (by) }
                    }
                }
            }
        }
    }
}

pub fn render_card_preview(
    card: &CardSummary,
    board_name: &str,
    columns: &[ColInfo],
    color_class: &str,
    in_maybe: bool,
    show_column_pill: bool,
    oob_outer_html: bool,
) -> Markup {
    let effective_color = if card.is_closed || card.is_postponed {
        "fz-color-complete"
    } else if in_maybe {
        "fz-color-maybe"
    } else {
        color_class
    };

    let mut article_classes = format!("fz-card {effective_color}");
    if in_maybe && !card.is_closed && !card.is_postponed {
        article_classes.push_str(" fz-card--untriaged");
    }
    if card.is_golden {
        article_classes.push_str(" fz-card-golden border-yellow-500/70");
    }

    let creator = card.creator_name.as_deref().unwrap_or("Member");
    let tags: Vec<&str> = card
        .tags_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let assignees: Vec<&str> = card
        .assignees_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let column_label = card
        .column_id
        .as_deref()
        .and_then(|cid| columns.iter().find(|c| c.id == cid))
        .map(|c| c.name.as_str());

    let inner = maud! {
        header class="fz-card-header" {
            div class="fz-card-board" {
                span class="fz-card-id" { "#" (card.number) }
                span class="fz-card-board-name" { (board_name) }
            }

            @if !tags.is_empty() {
                div class="fz-card-tags" {
                    (icons::tag_outline("opacity-75"))
                    span class="fz-card-tag-list" { (tags.join(", ")) }
                }
            }

            @if card.is_golden {
                span class="fz-gold-badge" title="Golden Ticket" {
                    (icons::golden_ticket(""))
                    span { "Golden" }
                }
            }

            @if card.steps_total > 0 {
                div class="fz-card-steps" title="Checklist progress" {
                    span class="fz-steps-icon" {
                        (icons::check(""))
                    }
                    span { (card.steps_done) "/" (card.steps_total) }
                }
            }

            @if show_column_pill {
                @if let Some(cname) = column_label {
                    span class="fz-card-col-pill" { (cname) }
                } @else if !card.is_closed && !card.is_postponed {
                    span class="fz-card-col-pill" { "Maybe?" }
                }
            }
        }

        div class="fz-card-body" {
            h3 class="fz-card-title" {
                button type="button"
                       class="fz-card-title-btn"
                       hx-get=(crate::routes::web::show_card_dialog(&card.id))
                       hx-target="#card-dialog-body"
                       hx-swap="morph:innerHTML"
                       data-open-dialog="card-dialog" {
                    (card.title)
                }
            }

            (render_stamp(
                card.is_closed,
                card.closed_at.as_deref(),
                card.closed_by_name.as_deref(),
                card.is_postponed,
                card.postponed_at.as_deref(),
                card.postponed_by_name.as_deref(),
            ))
        }

        footer class="fz-card-footer" {
            div class="fz-card-meta" {
                div class="fz-card-meta-avatar" {
                    span class="fz-avatar-sm" aria-hidden="true" { (user_initials(creator)) }
                }
                span class="fz-card-meta-added" { "Added " (short_date(&card.created_at)) }
                span class="fz-card-meta-author" { (creator) }
                span class="fz-card-meta-updated" { "Upd " (short_date(&card.last_active_at)) }
                span class="fz-card-meta-assignees" {
                    @if !assignees.is_empty() {
                        (icons::arrow_right("opacity-75"))
                        " "
                        (assignees.join(" / "))
                    }
                }
            }

            @if card.comments_count > 0 {
                span class="fz-card-comments" title="Comments" {
                    (icons::comment(""))
                    span { (card.comments_count) }
                }
            }
        }

        @if !card.is_closed && !card.is_postponed {
            div class="fz-actions" {
                @for col in columns {
                    @if card.column_id.as_deref() != Some(col.id.as_str()) {
                        button type="button"
                               class="fz-action-pill"
                               hx-post=(crate::routes::web::triage_card_form(&card.id))
                               hx-vals=(json!({ "column_id": col.id }).to_string())
                               hx-swap="none" {
                            (icons::arrow_right(""))
                            span { (col.name) }
                        }
                    }
                }
                button type="button"
                       class=(if card.is_golden {
                           "fz-action-pill fz-action-pill-gold-active"
                       } else {
                           "fz-action-pill fz-action-pill-gold"
                       })
                       title="Toggle Golden Ticket"
                       hx-post=(crate::routes::web::toggle_gold_form(&card.id))
                       hx-swap="none" {
                    (icons::golden_ticket(""))
                }
                button type="button"
                       class="fz-action-pill"
                       title="Move to Not Now"
                       hx-post=(crate::routes::web::postpone_card_form(&card.id))
                       hx-swap="none" {
                    "Not Now"
                }
                button type="button"
                       class="fz-action-pill fz-action-pill-done"
                       title="Mark Done"
                       hx-post=(crate::routes::web::close_card_form(&card.id))
                       hx-swap="none" {
                    (icons::check_circle(""))
                    span { "Done" }
                }
            }
        }
    };

    if oob_outer_html {
        maud! {
            article id=(format!("card-{}", card.id))
                    hx-swap-oob="outerHTML"
                    class=(article_classes) {
                (inner)
            }
        }
    } else {
        maud! {
            article id=(format!("card-{}", card.id))
                    class=(article_classes) {
                (inner)
            }
        }
    }
}

/// Render Fizzy's signature 3-zone Kanban stage:
/// Left: collapsible Not Now vertical pill | Center: Maybe? triage + quick-add | Right: colored columns + collapsible Done pill.
pub fn render_board_columns_stage(
    board_id: &str,
    board_name: &str,
    columns: &[ColInfo],
    open_cards: &[CardSummary],
    not_now_cards: &[CardSummary],
    closed_cards: &[CardSummary],
) -> Markup {
    let triage_cards: Vec<&CardSummary> = open_cards
        .iter()
        .filter(|c| c.column_id.is_none())
        .collect();
    let triage_count = triage_cards.len();
    let not_now_count = not_now_cards.len();
    let closed_count = closed_cards.len();

    maud! {
        div class="fz-card-columns" {
            // Left zone: Not Now collapsible column
            div class="fz-card-columns__left" {
                section class=(format!("fz-column fz-column--not-now is-collapsed {}", count_fill_class(not_now_count)))
                        x-data="{ expanded: false }"
                        ":class"="{ 'is-expanded': expanded, 'is-collapsed': !expanded }" {
                    header class="fz-col-header" {
                        button type="button"
                               class="fz-col-expander"
                               "@click"="expanded = !expanded"
                               ":aria-expanded"="expanded.toString()" {
                            span id="col-not-now-count" class="fz-col-expander-count" { (not_now_count) }
                            span class="fz-col-expander-title" {
                                span { "Not Now" }
                                (icons::collapse("fz-col-collapse-icon"))
                            }
                        }
                    }
                    div id="col-not-now-cards" class="fz-col-body" {
                        @for c in not_now_cards {
                            (render_card_preview(c, board_name, columns, "fz-color-complete", false, false, false))
                        }
                        div class="fz-col-empty" { "Nothing parked in Not Now." }
                    }
                }
            }

            // Center zone: Maybe? (Untriaged stream + quick-add tool card)
            section class=(format!("fz-column fz-column--maybe is-expanded {}", count_fill_class(triage_count)))
                    x-data="{ expanded: true }"
                    ":class"="{ 'is-expanded': expanded, 'is-collapsed': !expanded }" {
                header class="fz-col-header" {
                    button type="button"
                           class="fz-col-expander"
                           "@click"="expanded = !expanded"
                           ":aria-expanded"="expanded.toString()" {
                        span id="col-triage-count" class="fz-col-expander-count" { (triage_count) }
                        span class="fz-col-expander-title" {
                            span class="fz-col-dot" aria-hidden="true" {}
                            span { "Maybe?" }
                            (icons::collapse("fz-col-collapse-icon"))
                        }
                    }
                }
                div class="fz-board-tools" {
                    form class="fz-board-tools-form"
                         method="post"
                         action=(crate::routes::web::create_card_form(board_id))
                         hx-post=(crate::routes::web::create_card_form(board_id))
                         hx-swap="none"
                         "hx-on::after-request"="if (event.detail.successful) this.reset()" {
                        input class="fz-board-tools-input"
                              name="title"
                              placeholder="Add a card to Maybe?…"
                              required;
                        button class="fz-btn fz-btn-link text-xs py-1 px-2.5" type="submit" {
                            (icons::add(""))
                            span { "Add" }
                        }
                    }
                }
                div id="col-triage-cards" class="fz-col-body" {
                    @for c in &triage_cards {
                        (render_card_preview(c, board_name, columns, "fz-color-maybe", true, false, false))
                    }
                    div class="fz-col-empty" { "Ideas land here first." }
                }
            }

            // Right zone: Custom colored columns + collapsible Done column
            div class="fz-card-columns__right" {
                @for col in columns {
                    @let color_cls = column_color_class(&col.color);
                    @let col_cards: Vec<&CardSummary> = open_cards
                        .iter()
                        .filter(|c| c.column_id.as_deref() == Some(col.id.as_str()))
                        .collect();
                    @let col_count = col_cards.len();
                    section class=(format!("fz-column {color_cls} is-expanded {}", count_fill_class(col_count)))
                            x-data="{ expanded: true }"
                            ":class"="{ 'is-expanded': expanded, 'is-collapsed': !expanded }" {
                        header class="fz-col-header" {
                            button type="button"
                                   class="fz-col-expander"
                                   "@click"="expanded = !expanded"
                                   ":aria-expanded"="expanded.toString()" {
                                span id=(format!("col-{}-count", col.id)) class="fz-col-expander-count" { (col_count) }
                                span class="fz-col-expander-title" {
                                    span class="fz-col-dot" aria-hidden="true" {}
                                    span { (col.name) }
                                    (icons::collapse("fz-col-collapse-icon"))
                                }
                            }
                        }
                        div id=(format!("col-{}-cards", col.id)) class="fz-col-body" {
                            @for c in &col_cards {
                                (render_card_preview(c, board_name, columns, color_cls, false, false, false))
                            }
                            div class="fz-col-empty" { "No cards in " (col.name) "." }
                        }
                    }
                }

                // Done collapsible vertical pill
                section class=(format!("fz-column fz-column--done is-collapsed {}", count_fill_class(closed_count)))
                        x-data="{ expanded: false }"
                        ":class"="{ 'is-expanded': expanded, 'is-collapsed': !expanded }" {
                    header class="fz-col-header" {
                        button type="button"
                               class="fz-col-expander"
                               "@click"="expanded = !expanded"
                               ":aria-expanded"="expanded.toString()" {
                            span id="col-done-count" class="fz-col-expander-count" { (closed_count) }
                            span class="fz-col-expander-title" {
                                span { "Done" }
                                (icons::collapse("fz-col-collapse-icon"))
                            }
                        }
                    }
                    div id="col-done-cards" class="fz-col-body" {
                        @for c in closed_cards {
                            (render_card_preview(c, board_name, columns, "fz-color-complete", false, false, false))
                        }
                        div class="fz-col-empty" { "Completed cards gather here." }
                    }
                }
            }
        }
    }
}

/// Render responsive card grid for filtered views (search, tag, Not Now, Done, Maybe?).
pub fn render_filtered_grid(
    board_name: &str,
    columns: &[ColInfo],
    cards: &[CardSummary],
    heading: &str,
    container_id: &str,
) -> Markup {
    maud! {
        div class="fz-filter-banner" {
            span { (heading) }
            span { (cards.len()) (if cards.len() == 1 { " card" } else { " cards" }) }
        }
        div id=(container_id) class="fz-cards-grid" {
            @if cards.is_empty() {
                div class="fz-col-empty col-span-full" {
                    "No matching cards found."
                }
            } @else {
                @for c in cards {
                    @let color_cls = c.column_id
                        .as_deref()
                        .and_then(|cid| columns.iter().find(|col| col.id == cid))
                        .map_or("fz-color-maybe", |col| column_color_class(&col.color));
                    @let in_maybe = c.column_id.is_none() && !c.is_closed && !c.is_postponed;
                    (render_card_preview(c, board_name, columns, color_cls, in_maybe, true, false))
                }
            }
        }
    }
}

#[derive(sqlx::FromRow)]
struct CardDetailRow {
    id: String,
    board_id: String,
    board_name: String,
    column_id: Option<String>,
    column_color: Option<String>,
    number: i64,
    title: String,
    description: String,
    creator_name: Option<String>,
    created_at: String,
    last_active_at: String,
    tags_csv: String,
    assignees_csv: String,
    is_golden: bool,
    is_closed: bool,
    closed_at: Option<String>,
    closed_by_name: Option<String>,
    is_postponed: bool,
    postponed_at: Option<String>,
    postponed_by_name: Option<String>,
}

#[derive(sqlx::FromRow)]
struct StepRow {
    id: String,
    content: String,
    completed: bool,
}

#[derive(sqlx::FromRow)]
struct CommentRow {
    id: String,
    author_name: Option<String>,
    body: String,
    created_at: String,
}

/// Render OOB innerHTML updates for every column count badge on a board.
pub async fn render_column_counts_oob(
    ctx: &AppCtx,
    board_id: &str,
    account_id: &str,
    columns: &[ColInfo],
) -> SlabResult<Markup> {
    let rows: Vec<(Option<String>, bool, bool)> = sqlx::query_as(
        "SELECT c.column_id,
                (cl.id IS NOT NULL) AS is_closed,
                (nn.id IS NOT NULL) AS is_postponed
         FROM cards c
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         WHERE c.board_id = ? AND c.account_id = ? AND c.status = 'published'",
    )
    .bind(board_id)
    .bind(account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let mut triage_count: usize = 0;
    let mut not_now_count: usize = 0;
    let mut done_count: usize = 0;
    let mut col_counts: Vec<(&str, usize)> = columns.iter().map(|c| (c.id.as_str(), 0)).collect();

    for (column_id, is_closed, is_postponed) in &rows {
        if *is_closed {
            done_count += 1;
        } else if *is_postponed {
            not_now_count += 1;
        } else if let Some(cid) = column_id.as_deref() {
            if let Some((_, count)) = col_counts.iter_mut().find(|(id, _)| *id == cid) {
                *count += 1;
            }
        } else {
            triage_count += 1;
        }
    }

    Ok(maud! {
        span id="col-not-now-count" hx-swap-oob="innerHTML" { (not_now_count) }
        span id="col-triage-count" hx-swap-oob="innerHTML" { (triage_count) }
        @for (cid, count) in &col_counts {
            span id=(format!("col-{cid}-count")) hx-swap-oob="innerHTML" { (count) }
        }
        span id="col-done-count" hx-swap-oob="innerHTML" { (done_count) }
    })
}

/// Fetch and render a single card summary by ID (for OOB card fragments after mutations).
pub async fn fetch_card_summary(
    ctx: &AppCtx,
    card_id: &str,
) -> SlabResult<(CardSummary, String, Option<String>)> {
    #[derive(sqlx::FromRow)]
    struct Row {
        board_name: String,
        column_color: Option<String>,
        id: String,
        column_id: Option<String>,
        number: i64,
        title: String,
        creator_name: Option<String>,
        created_at: String,
        last_active_at: String,
        tags_csv: String,
        assignees_csv: String,
        is_golden: bool,
        is_closed: bool,
        closed_at: Option<String>,
        closed_by_name: Option<String>,
        is_postponed: bool,
        postponed_at: Option<String>,
        postponed_by_name: Option<String>,
        steps_total: i64,
        steps_done: i64,
        comments_count: i64,
    }

    let r: Row = sqlx::query_as(
        "SELECT b.name AS board_name,
                col.color AS column_color,
                c.id, c.column_id, c.number, c.title,
                cu.name AS creator_name,
                c.created_at, c.last_active_at,
                COALESCE((SELECT GROUP_CONCAT(t.title, ', ') FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE tg.card_id = c.id), '') AS tags_csv,
                COALESCE((SELECT GROUP_CONCAT(au.name, ', ') FROM assignments asg JOIN users au ON au.id = asg.assignee_id WHERE asg.card_id = c.id), '') AS assignees_csv,
                (g.id IS NOT NULL) AS is_golden,
                (cl.id IS NOT NULL) AS is_closed,
                cl.created_at AS closed_at,
                clu.name AS closed_by_name,
                (nn.id IS NOT NULL) AS is_postponed,
                nn.created_at AS postponed_at,
                nnu.name AS postponed_by_name,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
                (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         LEFT JOIN columns col ON col.id = c.column_id
         LEFT JOIN users cu ON cu.id = c.creator_id
         LEFT JOIN card_goldnesses g ON g.card_id = c.id
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN users clu ON clu.id = cl.user_id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         LEFT JOIN users nnu ON nnu.id = nn.user_id
         WHERE c.id = ?",
    )
    .bind(card_id)
    .fetch_one(ctx.db.reader())
    .await?;

    let summary = CardSummary {
        id: r.id,
        column_id: r.column_id,
        number: r.number,
        title: r.title,
        creator_name: r.creator_name,
        created_at: r.created_at,
        last_active_at: r.last_active_at,
        tags_csv: r.tags_csv,
        assignees_csv: r.assignees_csv,
        is_golden: r.is_golden,
        is_closed: r.is_closed,
        closed_at: r.closed_at,
        closed_by_name: r.closed_by_name,
        is_postponed: r.is_postponed,
        postponed_at: r.postponed_at,
        postponed_by_name: r.postponed_by_name,
        steps_total: r.steps_total,
        steps_done: r.steps_done,
        comments_count: r.comments_count,
    };
    Ok((summary, r.board_name, r.column_color))
}

/// Render Fizzy's authentic `card-perma` detail view inside `#card-dialog-body`.
pub async fn render_card_dialog(ctx: &AppCtx, card_id: &str) -> SlabResult<Markup> {
    let card: CardDetailRow = sqlx::query_as(
        "SELECT c.id, c.board_id, b.name AS board_name,
                c.column_id, col.color AS column_color,
                c.number, c.title, c.description,
                cu.name AS creator_name,
                c.created_at, c.last_active_at,
                COALESCE((SELECT GROUP_CONCAT(t.title, ', ') FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE tg.card_id = c.id), '') AS tags_csv,
                COALESCE((SELECT GROUP_CONCAT(au.name, ', ') FROM assignments asg JOIN users au ON au.id = asg.assignee_id WHERE asg.card_id = c.id), '') AS assignees_csv,
                (g.id IS NOT NULL) AS is_golden,
                (cl.id IS NOT NULL) AS is_closed,
                cl.created_at AS closed_at,
                clu.name AS closed_by_name,
                (nn.id IS NOT NULL) AS is_postponed,
                nn.created_at AS postponed_at,
                nnu.name AS postponed_by_name
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         LEFT JOIN columns col ON col.id = c.column_id
         LEFT JOIN users cu ON cu.id = c.creator_id
         LEFT JOIN card_goldnesses g ON g.card_id = c.id
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN users clu ON clu.id = cl.user_id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         LEFT JOIN users nnu ON nnu.id = nn.user_id
         WHERE c.id = ?",
    )
    .bind(card_id)
    .fetch_one(ctx.db.reader())
    .await?;

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card.board_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let steps: Vec<StepRow> = sqlx::query_as(
        "SELECT id, content, completed FROM steps WHERE card_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(card_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let comments: Vec<CommentRow> = sqlx::query_as(
        "SELECT cm.id, u.name AS author_name, cm.body, cm.created_at
         FROM comments cm
         LEFT JOIN users u ON u.id = cm.creator_id
         WHERE cm.card_id = ? AND cm.is_system = 0
         ORDER BY cm.created_at ASC",
    )
    .bind(card_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let color_cls = if card.is_closed || card.is_postponed {
        "fz-color-complete"
    } else if let Some(ref hex) = card.column_color {
        column_color_class(hex)
    } else {
        "fz-color-maybe"
    };

    let steps_done = steps.iter().filter(|s| s.completed).count();
    let creator = card.creator_name.as_deref().unwrap_or("Member");
    let tags: Vec<&str> = card
        .tags_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let assignees: Vec<&str> = card
        .assignees_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let active_col_json = json!(card.column_id.as_deref().unwrap_or("")).to_string();
    let alpine_state = format!(
        "{{ golden: {}, activeCol: {} }}",
        if card.is_golden { "true" } else { "false" },
        active_col_json
    );

    Ok(maud! {
        div class=(format!("fz-perma {color_cls}"))
            x-data=(alpine_state) {
            // Action rail over tinted card-perma frame
            div class="fz-perma-toolbar" {
                div class="fz-perma-actions" {
                    @if !card.is_closed && !card.is_postponed {
                        button type="button"
                               class=(if card.is_golden {
                                   "fz-btn text-xs fz-action-pill-gold-active"
                               } else {
                                   "fz-btn text-xs"
                               })
                               ":class"="{ 'fz-action-pill-gold-active': golden }"
                               hx-post=(crate::routes::web::toggle_gold_form(&card.id))
                               hx-swap="none"
                               "hx-on::after-request"="if (event.detail.successful) golden = !golden" {
                            (icons::golden_ticket(""))
                            span x-text="golden ? 'Golden Ticket' : 'Make Golden'" {
                                (if card.is_golden { "Golden Ticket" } else { "Make Golden" })
                            }
                        }
                        button type="button"
                               class="fz-btn text-xs"
                               hx-post=(crate::routes::web::postpone_card_form(&card.id))
                               hx-swap="none"
                               "hx-on::after-request"="if (event.detail.successful) document.getElementById('card-dialog')?.close()" {
                            (icons::history(""))
                            span { "Not Now" }
                        }
                        button type="button"
                               class="fz-btn fz-btn-positive text-xs"
                               hx-post=(crate::routes::web::close_card_form(&card.id))
                               hx-swap="none"
                               "hx-on::after-request"="if (event.detail.successful) document.getElementById('card-dialog')?.close()" {
                            (icons::check_circle(""))
                            span { "Done" }
                        }
                    } @else {
                        button type="button"
                               class="fz-btn fz-btn-link text-xs"
                               hx-post=(crate::routes::web::reopen_card_form(&card.id))
                               hx-target="#card-dialog-body"
                               hx-swap="morph:innerHTML" {
                            (icons::history(""))
                            span { "Reopen Card" }
                        }
                    }
                }
                form method="dialog" {
                    button type="submit"
                           class="fz-btn fz-btn-circle"
                           data-close-dialog="card-dialog"
                           aria-label="Close dialog" {
                        (icons::close(""))
                    }
                }
            }

            // Tinted card-perma backdrop framing the crisp physical index card
            div class="fz-perma-bg" {
                article class=(if card.is_golden {
                    format!("fz-card fz-perma-card fz-card-golden border-yellow-500/70 {color_cls}")
                } else {
                    format!("fz-card fz-perma-card {color_cls}")
                })
                        ":class"="{ 'fz-card-golden': golden, 'border-yellow-500/70': golden }" {
                    header class="fz-card-header" {
                        div class="fz-card-board" {
                            span class="fz-card-id" { "No. " (card.number) }
                            span class="fz-card-board-name" { (card.board_name) }
                        }
                        @if !tags.is_empty() {
                            div class="fz-card-tags" {
                                (icons::tag_outline("opacity-75"))
                                span class="fz-card-tag-list" { (tags.join(", ")) }
                            }
                        }
                        @if !steps.is_empty() {
                            div class="fz-card-steps" {
                                span class="fz-steps-icon" {
                                    (icons::check(""))
                                }
                                span { (steps_done) "/" (steps.len()) }
                            }
                        }
                    }

                    div class="fz-perma-body" {
                        div class="fz-perma-content" {
                            h2 class="fz-perma-title" { (card.title) }

                            @if !card.description.is_empty() {
                                div class="fz-perma-description" {
                                    (card.description)
                                }
                            }

                            // Checklist steps
                            section class="space-y-1.5 pt-1" {
                                div class="flex items-center justify-between gap-2" {
                                    h3 class="fz-stage-label m-0" { "Steps" }
                                    @if !steps.is_empty() {
                                        span class="text-xs font-mono opacity-75" {
                                            (steps_done) "/" (steps.len())
                                        }
                                    }
                                }
                                @if steps.is_empty() {
                                    p class="text-xs opacity-65" { "No steps yet." }
                                } @else {
                                    ul class="fz-steps" {
                                        @for s in &steps {
                                            li id=(format!("step-{}", s.id)) class="fz-step" {
                                                button type="button"
                                                       class=(if s.completed {
                                                           "fz-step-check fz-step-check-done"
                                                       } else {
                                                           "fz-step-check"
                                                       })
                                                       aria-pressed=(if s.completed { "true" } else { "false" })
                                                       hx-post=(crate::routes::web::toggle_step_form(&card.id, &s.id))
                                                       hx-target="#card-dialog-body"
                                                       hx-swap="morph:innerHTML" {
                                                    @if s.completed {
                                                        (icons::check(""))
                                                    }
                                                    span class="sr-only" { (if s.completed { "✅" } else { "⬜" }) }
                                                }
                                                span class=(if s.completed {
                                                    "fz-step-text fz-step-text-done line-through"
                                                } else {
                                                    "fz-step-text"
                                                }) {
                                                    (s.content)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Right-hand column stage selector pills (active cards only)
                        @if !card.is_closed && !card.is_postponed && !columns.is_empty() {
                            aside class="fz-card-stages" aria-label="Column stage" {
                                span class="fz-stage-label" { "Stage" }
                                button type="button"
                                       class=(if card.column_id.is_none() {
                                           "fz-stage-pill fz-stage-pill-current"
                                       } else {
                                           "fz-stage-pill"
                                       })
                                       ":class"="{ 'fz-stage-pill-current': activeCol === '' }"
                                       hx-post=(crate::routes::web::triage_card_form(&card.id))
                                       hx-vals=(json!({ "column_id": "" }).to_string())
                                       hx-swap="none"
                                       "hx-on::after-request"="if (event.detail.successful) activeCol = ''" {
                                    span { "Maybe?" }
                                }
                                @for col in &columns {
                                    @let is_current = card.column_id.as_deref() == Some(col.id.as_str());
                                    @let col_id_js = json!(col.id).to_string();
                                    button type="button"
                                           class=(if is_current {
                                               "fz-stage-pill fz-stage-pill-current"
                                           } else {
                                               "fz-stage-pill"
                                           })
                                           ":class"=(format!("{{ 'fz-stage-pill-current': activeCol === {col_id_js} }}"))
                                           hx-post=(crate::routes::web::triage_card_form(&card.id))
                                           hx-vals=(json!({ "column_id": col.id }).to_string())
                                           hx-swap="none"
                                           "hx-on::after-request"=(format!("if (event.detail.successful) activeCol = {col_id_js}")) {
                                        span { (col.name) }
                                    }
                                }
                            }
                        }

                        (render_stamp(
                            card.is_closed,
                            card.closed_at.as_deref(),
                            card.closed_by_name.as_deref(),
                            card.is_postponed,
                            card.postponed_at.as_deref(),
                            card.postponed_by_name.as_deref(),
                        ))
                    }

                    footer class="fz-card-footer" {
                        div class="fz-card-meta" {
                            div class="fz-card-meta-avatar" {
                                span class="fz-avatar-sm" aria-hidden="true" { (user_initials(creator)) }
                            }
                            span class="fz-card-meta-added" { "Added " (short_date(&card.created_at)) }
                            span class="fz-card-meta-author" { (creator) }
                            span class="fz-card-meta-updated" { "Updated " (short_date(&card.last_active_at)) }
                            span class="fz-card-meta-assignees" {
                                @if !assignees.is_empty() {
                                    (icons::arrow_right("opacity-75"))
                                    " "
                                    (assignees.join(" / "))
                                } @else {
                                    "Unassigned"
                                }
                            }
                        }
                    }
                }
            }

            // Comments stream below card-perma on crisp --color-canvas
            section class="fz-comments" {
                div class="fz-divider fz-divider-fade" {
                    span class="text-xs font-bold uppercase tracking-wider opacity-70" {
                        "Comments (" (comments.len()) ")"
                    }
                }

                div id=(format!("card-comments-{}", card.id)) class="fz-comments-list" {
                    @if comments.is_empty() {
                        p class="text-center text-xs opacity-65 py-2" {
                            "No comments yet. Start the thread below."
                        }
                    } @else {
                        @for cm in &comments {
                            @let author = cm.author_name.as_deref().unwrap_or("Unknown");
                            div id=(format!("comment-{}", cm.id)) class="fz-comment" {
                                div class="fz-comment-avatar" {
                                    span class="fz-avatar" aria-hidden="true" { (user_initials(author)) }
                                }
                                div class="fz-comment-bubble" {
                                    div class="fz-comment-header" {
                                        strong class="fz-comment-author" { (author) }
                                        span class="fz-comment-date" { (short_date(&cm.created_at)) }
                                    }
                                    p class="fz-comment-body" { (cm.body) }
                                }
                            }
                        }
                    }
                }

                form class="flex items-center gap-2 pt-1"
                     method="post"
                     action=(crate::routes::web::create_comment_form(&card.id))
                     hx-post=(crate::routes::web::create_comment_form(&card.id))
                     hx-target="#card-dialog-body"
                     hx-swap="morph:innerHTML"
                     "hx-on::after-request"="if (event.detail.successful) this.reset()" {
                    input class="fz-pill-input flex-1"
                          name="body"
                          placeholder="Write a comment…"
                          required;
                    button class="fz-btn fz-btn-link" type="submit" { "Post" }
                }
                div id="comment-form-error" class="text-xs font-semibold text-destructive empty:hidden" role="alert" {}
            }
        }
    })
}
