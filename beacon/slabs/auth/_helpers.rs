//! Shared constants and responses for passwordless email-code authentication slabs.

use axum::{http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub const LOGIN_EMAIL_COOKIE: &str = "beacon_login_email";

/// Sends browsers back to the sign-in page with a flash message when a rate limit trips.
/// API clients keep the `429` response with its `Retry-After` header.
pub fn rate_limited(
    ctx: &AppCtx,
    headers: &HeaderMap,
    jar: CookieJar,
    err: SlabError,
    what: &str,
) -> SlabResult<Response> {
    match err {
        SlabError::TooManyRequests {
            retry_after_secs, ..
        } if htmx::wants_html(headers) => {
            let minutes = retry_after_secs.div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            Ok(htmx::flash_redirect(
                &ctx.auth,
                headers,
                jar,
                crate::routes::auth::show_login(),
                &Flash::error(format!(
                    "Too many {what}. Wait {minutes} {unit}, then try again."
                )),
            ))
        }
        err => Err(err),
    }
}
