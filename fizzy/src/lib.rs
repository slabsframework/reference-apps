use serde_json::json;
use slabs::{ScheduleDef, SlabsApp};
use sqlx::migrate::Migrator;
use std::time::Duration;

slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub fn schedules() -> Vec<ScheduleDef> {
    vec![
        // Fizzy's entropy sweep: automatically postpone stale cards to "Not Now"
        ScheduleDef::every(
            Duration::from_secs(3600),
            "auto_postpone_stale_cards",
            json!({}),
        ),
    ]
}

pub async fn boot(config: slabs::AppConfig) -> slabs::SlabResult<SlabsApp> {
    let app = SlabsApp::boot(config, &MIGRATOR, collect_slabs(), collect_jobs()).await?;
    Ok(app.with_schedules(schedules()))
}

pub async fn test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot("fizzy", &MIGRATOR, collect_slabs(), collect_jobs()).await
}
