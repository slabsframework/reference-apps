pub use crate::discovered_slabs::_organizations::*;

use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout::{icon_arrow_right, org_initial};

pub fn create_organization_form(name: &str, errors: &BTreeMap<String, Vec<String>>) -> Markup {
    let invalid = errors
        .get("name")
        .is_some_and(|messages| !messages.is_empty());
    let described_by = if invalid {
        "organization-name-hint organization-name-errors"
    } else {
        "organization-name-hint"
    };
    maud! {
        form
            id="create-organization-form"
            method="post"
            action=(crate::routes::organizations::create_organization())
            hx-post=(crate::routes::organizations::create_organization())
            hx-target="this"
            hx-swap="outerHTML"
            class="space-y-4"
        {
            @if !errors.is_empty() {
                (error_summary(errors))
            }
            div class="space-y-1.5" {
                label for="organization-name" class="label" { "Organization name" }
                input
                    id="organization-name"
                    name="name"
                    type="text"
                    required
                    minlength="2"
                    maxlength="80"
                    value=(name)
                    placeholder="Acme Operations"
                    aria-invalid=[invalid.then_some("true")]
                    aria-describedby=(described_by)
                    class="input w-full";
                p id="organization-name-hint" class="text-xs text-muted-foreground" {
                    "You can create one organization. You become its admin."
                }
                @if invalid {
                    div id="organization-name-errors" {
                        (field_error(errors, "name"))
                    }
                }
            }
            div class="flex justify-end" {
                button type="submit" class="btn-primary w-full sm:w-auto" { "Create organization" }
            }
        }
    }
}

pub fn render_organizations_body(
    memberships: &[Membership],
    active_org_id: Option<&str>,
    can_create: bool,
    draft_name: &str,
    errors: &BTreeMap<String, Vec<String>>,
) -> Markup {
    maud! {
        div class="mx-auto max-w-xl space-y-6" {
            div class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Your organizations" }
                p class="text-sm text-muted-foreground" {
                    @if memberships.is_empty() {
                        "You do not belong to an organization yet."
                    } @else {
                        "Choose an organization to open."
                    }
                }
            }

            @if !memberships.is_empty() {
                ul class="bc-panel bc-service-list" {
                    @for membership in memberships {
                        @let is_current = active_org_id == Some(membership.organization_id.as_str());
                        li class="bc-service-row flex flex-wrap items-center justify-between gap-4" {
                            div class="flex items-center gap-3 min-w-0 flex-1" {
                                span class="bc-org-mark" aria-hidden="true" {
                                    (org_initial(&membership.name))
                                }
                                div class="space-y-0.5 min-w-0 flex-1" {
                                    p class="font-semibold text-foreground break-words flex flex-wrap items-center gap-2" {
                                        span { (membership.name) }
                                        @if is_current {
                                            span class="badge-outline" { "Current" }
                                        }
                                    }
                                    p class="text-xs text-muted-foreground" {
                                        (role_label(&membership.role))
                                    }
                                }
                            }
                            form method="post" action=(crate::routes::organizations::switch_organization()) {
                                input type="hidden" name="organization_id" value=(membership.organization_id);
                                input type="hidden" name="next" value=(crate::routes::status::show_status());
                                button type="submit" class="btn-outline btn-sm" {
                                    span { "Open" }
                                    (icon_arrow_right("h-3.5 w-3.5"))
                                }
                            }
                        }
                    }
                }
            }

            @if can_create {
                section class="card space-y-4" aria-labelledby="create-org-heading" {
                    header class="space-y-1" {
                        h2 id="create-org-heading" class="text-base font-semibold tracking-[-0.015em]" {
                            "Create an organization"
                        }
                        p class="text-sm text-muted-foreground" {
                            "Start your own organization with its own monitors and members."
                        }
                    }
                    section {
                        (create_organization_form(draft_name, errors))
                    }
                }
            }
        }
    }
}
