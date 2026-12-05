#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    slabs::init_tracing();
    let config = slabs::AppConfig::from_env("beacon")
        .with_job_concurrency(4)
        .with_job_retention_days(14)
        .with_slow_request_ms(400);
    let app = beacon::boot(config).await?;
    app.serve().await?;
    Ok(())
}
