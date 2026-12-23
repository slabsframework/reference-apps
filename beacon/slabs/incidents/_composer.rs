//! The "Post an incident" and "Schedule maintenance" launchers and their dialogs.

use slabs::prelude::*;

use crate::discovered_slabs::_layout::{icon_close, icon_plus};

pub fn incident_composer(
    monitors: &[(String, String)],
    title_suggestions: &[String],
    opening_suggestions: &[String],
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
                            textarea id="inc-body" name="body_md" rows="3" required placeholder="Investigating slow responses on checkout. Next update in 15 minutes." class="textarea w-full" {}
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
                    {
                        div class="space-y-1.5" {
                            label for="maint-title" class="label" { "Title" }
                            input id="maint-title" name="title" type="text" required placeholder="Database upgrade" class="input w-full";
                        }
                        div class="space-y-1.5" {
                            label for="maint-note" class="label" { "What to expect" }
                            textarea id="maint-note" name="body_md" rows="2" placeholder="Brief read-only pause for about 5 minutes." class="textarea w-full" {}
                        }
                        div class="grid gap-4 sm:grid-cols-2" {
                            div class="space-y-1.5" {
                                label for="maint-when" class="label" { "When" }
                                select id="maint-when" name="start_mode" class="select w-full" {
                                    option value="now" selected { "Start right now" }
                                    option value="in_15m" { "In 15 minutes" }
                                    option value="in_1h" { "In 1 hour" }
                                    option value="in_24h" { "In 24 hours" }
                                }
                            }
                            div class="space-y-1.5" {
                                label for="maint-duration" class="label" { "Expected duration" }
                                select id="maint-duration" name="duration_minutes" class="select w-full" {
                                    option value="15" { "15 minutes" }
                                    option value="30" selected { "30 minutes" }
                                    option value="60" { "1 hour" }
                                    option value="120" { "2 hours" }
                                }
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
