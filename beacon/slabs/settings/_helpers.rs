use slabs::prelude::*;

use crate::discovered_slabs::_layout::{icon_alert_triangle, icon_close};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountOrganizationStatus {
    pub organization_id: String,
    pub name: String,
    pub member_count: i64,
}

#[derive(Debug, Clone)]
pub struct DeleteAccountImpact {
    pub sole_member_orgs: Vec<AccountOrganizationStatus>,
    pub shared_org_count: usize,
}

impl DeleteAccountImpact {
    pub fn from_organizations(orgs: Vec<AccountOrganizationStatus>) -> Self {
        let mut sole_member_orgs = Vec::new();
        let mut shared_org_count = 0;
        for org in orgs {
            if org.member_count <= 1 {
                sole_member_orgs.push(org);
            } else {
                shared_org_count += 1;
            }
        }
        Self {
            sole_member_orgs,
            shared_org_count,
        }
    }

    pub fn modal_title(&self) -> &'static str {
        match self.sole_member_orgs.len() {
            0 => "Delete your account?",
            1 => "Delete your account and organization?",
            _ => "Delete your account and organizations?",
        }
    }

    pub fn confirm_button_label(&self) -> &'static str {
        match self.sole_member_orgs.len() {
            0 => "Delete account permanently",
            1 => "Delete account and organization",
            _ => "Delete account and organizations",
        }
    }
}

pub async fn load_account_organizations<'e, E>(
    executor: E,
    user_id: &str,
) -> SlabResult<Vec<AccountOrganizationStatus>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let rows = sqlx::query_as(
        "SELECT m.organization_id, o.name, \
                (SELECT COUNT(*) FROM organization_members m2 WHERE m2.organization_id = m.organization_id) AS member_count \
         FROM organization_members m \
         JOIN organizations o ON o.id = m.organization_id \
         WHERE m.user_id = ? \
         ORDER BY m.created_at ASC, m.organization_id ASC",
    )
    .bind(user_id)
    .fetch_all(executor)
    .await?;
    Ok(rows)
}

pub fn render_delete_account_warning(impact: &DeleteAccountImpact) -> Markup {
    maud! {
        div class="space-y-3 text-sm leading-relaxed text-muted-foreground" {
            p class="text-foreground font-medium" {
                "This action is permanent and cannot be undone. You cannot recover your account after deletion."
            }
            p {
                "Beacon Probes deletes your user account, active sessions, and personal access tokens immediately."
            }

            @match impact.sole_member_orgs.as_slice() {
                [] => {}
                [sole_org] => {
                    div class="bc-danger-callout space-y-1.5" role="note" {
                        p class="font-semibold text-foreground" {
                            "Your organization will also be deleted."
                        }
                        p {
                            "You are the only member left in "
                            strong class="text-foreground" { (sole_org.name) }
                            ". Deleting your account also permanently deletes "
                            strong class="text-foreground" { (sole_org.name) }
                            ", its monitors, its check history, and its pending invitations."
                        }
                    }
                }
                sole_orgs => {
                    div class="bc-danger-callout space-y-2" role="note" {
                        p class="font-semibold text-foreground" {
                            "These organizations will also be deleted."
                        }
                        p {
                            "You are the only member left in the organizations below. Deleting your account also permanently deletes them, their monitors, their check history, and their pending invitations:"
                        }
                        ul class="list-disc pl-5 space-y-1 text-foreground font-medium" {
                            @for org in sole_orgs {
                                li { (org.name) }
                            }
                        }
                    }
                }
            }

            @if impact.shared_org_count > 0 {
                p {
                    @if impact.sole_member_orgs.is_empty() {
                        "Your organization memberships are removed. Organizations with other members remain active."
                    } @else {
                        "Other organizations you belong to remain active for their remaining members."
                    }
                }
            }
        }
    }
}

pub fn render_delete_account_dialog(impact: &DeleteAccountImpact, csrf_token: &str) -> Markup {
    maud! {
        dialog
            id="delete-account-dialog"
            aria-labelledby="delete-account-dialog-title"
            aria-describedby="delete-account-dialog-desc"
            class="bc-confirm-dialog"
        {
            header class="bc-confirm-dialog-header" {
                div class="flex items-start gap-3 min-w-0" {
                    span class="bc-danger-emblem" aria-hidden="true" {
                        (icon_alert_triangle("h-4 w-4"))
                    }
                    h2
                        id="delete-account-dialog-title"
                        class="text-base font-semibold tracking-[-0.015em] text-foreground pt-0.5"
                    {
                        (impact.modal_title())
                    }
                }
                form method="dialog" class="m-0 shrink-0" {
                    button
                        type="submit"
                        class="bc-confirm-dialog-close"
                        aria-label="Cancel account deletion"
                    {
                        (icon_close("h-4 w-4"))
                    }
                }
            }
            div id="delete-account-dialog-desc" class="bc-confirm-dialog-body" {
                (render_delete_account_warning(impact))
            }
            footer class="bc-confirm-dialog-footer" {
                form method="dialog" class="m-0" {
                    button type="submit" class="btn-outline w-full sm:w-auto" autofocus {
                        "Cancel"
                    }
                }
                form
                    method="post"
                    action=(crate::routes::settings::delete_account())
                    class="m-0"
                {
                    input type="hidden" name="csrf_token" value=(csrf_token);
                    button type="submit" class="btn-destructive w-full sm:w-auto" {
                        (impact.confirm_button_label())
                    }
                }
            }
        }
    }
}
