#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    slabs::init_tracing();
    let mut config = slabs::AppConfig::from_env("writebook");
    if std::env::var_os("SLABS_BIND").is_none() {
        if let Ok(port) = std::env::var("PORT") {
            let port = port.trim();
            if !port.is_empty() {
                let host = if config.env.is_prod_like() {
                    "0.0.0.0"
                } else {
                    "127.0.0.1"
                };
                config.bind_addr = format!("{host}:{port}");
            }
        }
    }
    let app = writebook::boot(config).await?;
    app.serve().await?;
    Ok(())
}
