#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    slabs::init_tracing();
    let config = slabs::AppConfig::from_env("writebook");
    let app = writebook::boot(config).await?;
    app.serve().await?;
    Ok(())
}
