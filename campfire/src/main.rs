#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    slabs::init_tracing();
    let config = slabs::AppConfig::from_env("campfire");
    let app = campfire::boot(config).await?;
    app.serve().await?;
    Ok(())
}
