#![allow(
    clippy::single_char_add_str,
    reason = "slabs-build 0.13.0 generates push_str(\"/\") between adjacent route params"
)]

use slabs::SlabsApp;
use sqlx::migrate::Migrator;

slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub async fn boot(config: slabs::AppConfig) -> slabs::SlabResult<SlabsApp> {
    let app = SlabsApp::boot(config, &MIGRATOR, collect_slabs(), collect_jobs()).await?;
    Ok(app.with_schedules(collect_schedules()))
}

pub async fn test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot("writebook", &MIGRATOR, collect_slabs(), collect_jobs()).await
}
