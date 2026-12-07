/// Beacon is free and public, so outbound email stays capped even when the
/// `SLABS_MAIL_MAX_*` variables are unset. Set them to raise the caps.
const DEFAULT_MAIL_MAX_PER_HOUR: i64 = 200;
const DEFAULT_MAIL_MAX_PER_DAY: i64 = 1_000;
const DEFAULT_MAIL_MAX_PER_ORG_DAY: u64 = 50;

/// Workers reserved for the `alerts` and `webhooks` queues when `SLABS_JOB_QUEUE_WORKERS`
/// is unset. Slow customer webhook endpoints then queue behind each other instead of
/// holding every worker, and alert emails never wait behind a monitor sweep.
const DEFAULT_QUEUE_WORKERS: &[(&str, usize)] = &[("alerts", 1), ("webhooks", 2)];

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    slabs::init_tracing();
    let config = slabs::AppConfig::from_env("beacon")
        .with_job_concurrency(6)
        .with_job_retention_days(3)
        .with_slow_request_ms(400);
    let mail_max_per_hour = config.mail_max_per_hour.or(Some(DEFAULT_MAIL_MAX_PER_HOUR));
    let mail_max_per_day = config.mail_max_per_day.or(Some(DEFAULT_MAIL_MAX_PER_DAY));
    let mail_max_per_org_day = config
        .mail_max_per_scope_day
        .or(Some(DEFAULT_MAIL_MAX_PER_ORG_DAY));
    let config = config
        .with_mail_max_per_hour(mail_max_per_hour)
        .with_mail_max_per_day(mail_max_per_day)
        .with_mail_max_per_scope_day(mail_max_per_org_day);
    let config = if config.job_queue_workers.is_empty() {
        DEFAULT_QUEUE_WORKERS
            .iter()
            .fold(config, |config, &(queue, workers)| {
                config.with_job_queue_workers(queue, workers)
            })
    } else {
        config
    };
    let app = beacon::boot(config).await?;
    app.serve().await?;
    Ok(())
}
