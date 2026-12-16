use axum::response::Redirect;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/dashboard", handle)
        .name("status.redirect_dashboard")
        .summary("Redirect legacy /dashboard URL to the root status page")
        .public()
}

async fn handle() -> Redirect {
    Redirect::permanent(crate::routes::status::show_status())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn redirects_legacy_dashboard_path_to_root() {
        let app = crate::test_app().await;
        let res = app.get("/dashboard").await;
        res.assert_status(StatusCode::PERMANENT_REDIRECT);
        assert_eq!(res.headers.get("location").unwrap(), "/");
    }
}
