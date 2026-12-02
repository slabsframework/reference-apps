#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    slabs::init_tracing();
    let config = slabs::AppConfig::from_env("fizzy");
    let app = fizzy::boot(config).await?;
    app.serve().await?;
    Ok(())
}
