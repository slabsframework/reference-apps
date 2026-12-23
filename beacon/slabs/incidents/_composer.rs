//! The "Post an incident" and "Schedule maintenance" launchers and their dialogs.

use slabs::prelude::*;
use slabs::time::Duration;
use time::{format_description::well_known::Rfc3339, macros::format_description, OffsetDateTime};

use super::_helpers::next_update_select;
use crate::discovered_slabs::_layout::{icon_close, icon_plus};

/// Picker defaults for a new maintenance window: start now, run 30 minutes.
/// Rendered in UTC; the browser rewrites them in local time.
pub struct WindowDefaults {
    start_value: String,
    end_value: String,
    start_utc: String,
    end_utc: String,
}

pub fn window_defaults(now: OffsetDateTime) -> SlabResult<WindowDefaults> {
    let picker = format_description!("[year]-[month]-[day]T[hour]:[minute]");
    let fail =
        |e: time::error::Format| SlabError::internal(format!("format maintenance default: {e}"));
    let start = now
        .replace_second(0)
        .and_then(|d| d.replace_nanosecond(0))
        .map_err(|e| SlabError::internal(format!("round maintenance default: {e}")))?;
    let end = start + Duration::minutes(30);
    Ok(WindowDefaults {
        start_value: start.format(picker).map_err(fail)?,
        end_value: end.format(picker).map_err(fail)?,
        start_utc: start.format(&Rfc3339).map_err(fail)?,
        end_utc: end.format(&Rfc3339).map_err(fail)?,
    })
}

pub fn incident_composer(
    monitors: &[(String, String)],
    title_suggestions: &[String],
    opening_suggestions: &[String],
    window: &WindowDefaults,
) -> Markup {
    maud! {
        div class="grid gap-4 md:grid-cols-2" {
            button
                type="button"
                class="card bc-launcher"
                commandfor="new-incident-dialog"
                command="show-modal"
                aria-haspopup="dialog"
            {
                span class="bc-disclosure-icon" aria-hidden="true" { (icon_plus("h-4 w-4")) }
                span class="space-y-0.5 min-w-0 text-left" {
                    span class="block text-base font-semibold text-foreground" { "Post an incident" }
                    span class="block text-xs text-muted-foreground" { "Tell customers what is affected and what you are doing." }
                }
            }

            button
                type="button"
                class="card bc-launcher"
                commandfor="new-maintenance-dialog"
                command="show-modal"
                aria-haspopup="dialog"
            {
                span class="bc-disclosure-icon" aria-hidden="true" { (icon_plus("h-4 w-4")) }
                span class="space-y-0.5 min-w-0 text-left" {
                    span class="block text-base font-semibold text-foreground" { "Schedule maintenance" }
                    span class="block text-xs text-muted-foreground" { "Announce planned work and pause automated outage alerts while it runs." }
                }
            }
        }

        dialog
            id="new-incident-dialog"
            class="dialog bc-form-dialog"
            aria-labelledby="new-incident-dialog-title"
            aria-describedby="new-incident-dialog-desc"
            data-dismiss-on-backdrop=""
        {
            div {
                header {
                    h2 id="new-incident-dialog-title" { "Post an incident" }
                    p id="new-incident-dialog-desc" { "Tell customers what is affected and what you are doing." }
                }
                section {
                    form
                        method="post"
                        action=(crate::routes::incidents::create_incident())
                        class="space-y-4"
                    {
                        div class="space-y-1.5" {
                            label for="inc-title" class="label" { "Title" }
                            input id="inc-title" name="title" type="text" required placeholder="Slow responses on checkout" class="input w-full";
                            @if !title_suggestions.is_empty() {
                                div class="bc-suggestion-row" aria-label="Suggested titles" {
                                    @for suggestion in title_suggestions {
                                        button
                                            type="button"
                                            class="bc-suggestion-chip"
                                            data-fill-target="inc-title"
                                            data-fill-value=(suggestion)
                                        { (suggestion) }
                                    }
                                }
                            }
                        }
                        div class="space-y-1.5" {
                            label for="inc-status" class="label" { "Status" }
                            select id="inc-status" name="status" class="select w-full" {
                                option value="down" selected { "Down" }
                                option value="degraded" { "Degraded" }
                            }
                        }
                        @if !monitors.is_empty() {
                            fieldset class="space-y-2" {
                                legend class="label" { "Affected services" }
                                div class="flex flex-wrap gap-3 text-xs" {
                                    @for (mid, mname) in monitors {
                                        label class="inline-flex items-center gap-1.5 cursor-pointer text-foreground" {
                                            input type="checkbox" name="monitor_ids" value=(mid);
                                            span { (mname) }
                                        }
                                    }
                                }
                            }
                        }
                        div class="space-y-1.5" {
                            label for="inc-body" class="label" { "Update" }
                            textarea id="inc-body" name="body_md" rows="3" required placeholder="Investigating slow responses on checkout." class="textarea w-full" {}
                            @if !opening_suggestions.is_empty() {
                                div class="bc-suggestion-row" aria-label="Suggested opening updates" {
                                    @for suggestion in opening_suggestions {
                                        button
                                            type="button"
                                            class="bc-suggestion-chip"
                                            data-fill-target="inc-body"
                                            data-fill-value=(suggestion)
                                        { (suggestion) }
                                    }
                                }
                            }
                        }
                        (next_update_select("inc-next"))
                        div class="flex flex-col-reverse gap-2 sm:flex-row sm:justify-end" {
                        button type="button" class="btn-outline" commandfor="new-incident-dialog" command="close" { "Cancel" }
                        button type="submit" class="btn-primary" { "Post incident" }
                    }
                    }
                }
                button type="button" aria-label="Close" commandfor="new-incident-dialog" command="close" { (icon_close("h-4 w-4")) }
            }
        }

        dialog
            id="new-maintenance-dialog"
            class="dialog bc-form-dialog"
            aria-labelledby="new-maintenance-dialog-title"
            aria-describedby="new-maintenance-dialog-desc"
            data-dismiss-on-backdrop=""
        {
            div {
                header {
                    h2 id="new-maintenance-dialog-title" { "Schedule maintenance" }
                    p id="new-maintenance-dialog-desc" { "Announce planned work and pause automated outage alerts while it runs." }
                }
                section {
                    form
                        method="post"
                        action=(crate::routes::maintenance::create_maintenance())
                        class="space-y-4"
                        data-local-times=""
                    {
                        div class="space-y-1.5" {
                            label for="maint-title" class="label" { "Title" }
                            input id="maint-title" name="title" type="text" required placeholder="Database upgrade" class="input w-full";
                        }
                        div class="space-y-1.5" {
                            label for="maint-note" class="label" { "What to expect" }
                            textarea id="maint-note" name="body_md" rows="2" placeholder="Brief read-only pause for about 5 minutes." class="textarea w-full" {}
                        }
                        fieldset class="space-y-1.5" {
                            legend class="sr-only" { "When" }
                            div class="grid gap-4 sm:grid-cols-2" {
                                div class="space-y-1.5" {
                                    label for="maint-starts" class="label" { "Starts" }
                                    input
                                        id="maint-starts"
                                        name="starts_at"
                                        type="datetime-local"
                                        required
                                        value=(window.start_value)
                                        data-utc-default=(window.start_utc)
                                        data-utc-target="starts_at_utc"
                                        class="input w-full";
                                }
                                div class="space-y-1.5" {
                                    label for="maint-ends" class="label" { "Ends" }
                                    input
                                        id="maint-ends"
                                        name="ends_at"
                                        type="datetime-local"
                                        required
                                        value=(window.end_value)
                                        data-utc-default=(window.end_utc)
                                        data-utc-target="ends_at_utc"
                                        class="input w-full";
                                }
                            }
                            input type="hidden" name="starts_at_utc" value="";
                            input type="hidden" name="ends_at_utc" value="";
                            p class="text-xs text-muted-foreground" data-time-zone-label="" {
                                "Times are in UTC. Pick a start of now or earlier to begin the maintenance right away."
                            }
                        }
                        @if !monitors.is_empty() {
                            fieldset class="space-y-1.5" {
                                legend class="label" { "Affected services" }
                                p class="text-xs text-muted-foreground" { "Leave unchecked to apply to all services." }
                                div class="flex flex-wrap gap-3 text-xs pt-1" {
                                    @for (mid, mname) in monitors {
                                        label class="inline-flex items-center gap-1.5 cursor-pointer text-foreground" {
                                            input type="checkbox" name="monitor_ids" value=(mid);
                                            span { (mname) }
                                        }
                                    }
                                }
                            }
                        }
                        div class="flex flex-col-reverse gap-2 sm:flex-row sm:justify-end" {
                        button type="button" class="btn-outline" commandfor="new-maintenance-dialog" command="close" { "Cancel" }
                        button type="submit" class="btn-primary" { "Save maintenance" }
                    }
                    }
                }
                button type="button" aria-label="Close" commandfor="new-maintenance-dialog" command="close" { (icon_close("h-4 w-4")) }
            }
        }
    }
}
