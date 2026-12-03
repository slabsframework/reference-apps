#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    slabs::init_tracing();
    let config = slabs::AppConfig::from_env("fizzy");
    if config.env.is_prod_like()
        && std::env::var("SLABS_RESEND_API_KEY")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_none()
        && std::env::var("SLABS_SMTP_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_none()
    {
        tracing::error!(
            "Fizzy uses passwordless magic links and /_slabs/mail is disabled in production; set SLABS_RESEND_API_KEY or SLABS_SMTP_URL (plus SLABS_MAIL_FROM) so users can sign in"
        );
    }
    let app = fizzy::boot(config).await?;
    app.serve().await?;
    Ok(())
}
