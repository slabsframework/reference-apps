use slabs::SlabsApp;
use sqlx::migrate::Migrator;

slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub async fn boot(config: slabs::AppConfig) -> slabs::SlabResult<SlabsApp> {
    SlabsApp::boot(config, &MIGRATOR, collect_slabs(), collect_jobs()).await
}

pub async fn test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot("writebook", &MIGRATOR, collect_slabs(), collect_jobs()).await
}
