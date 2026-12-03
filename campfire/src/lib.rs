use slabs::SlabsApp;
use sqlx::migrate::Migrator;

// Compile-time auto-discovery: every .rs file in slabs/<feature>/ and jobs/
// is compiled and wired automatically with zero shared routes.rs or mod.rs files.
slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub async fn boot(config: slabs::AppConfig) -> slabs::SlabResult<SlabsApp> {
    let app = SlabsApp::boot(config, &MIGRATOR, collect_slabs(), collect_jobs()).await?;
    Ok(app.with_schedules(collect_schedules()))
}

/// Helper for co-located parallel slab tests.
pub async fn test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot("campfire", &MIGRATOR, collect_slabs(), collect_jobs()).await
}
