use std::sync::Arc;

use devicehub_common::Settings;
use devicehub_hub::state::Stats;
use devicehub_hub::{db, telemetry, worker};
use tokio::sync::broadcast;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    telemetry::init("devicehub_hub::worker");

    let settings = Settings::from_env()?;
    db::migrate_for(&settings).await?;
    let pool = db::connect(&settings).await?;

    let (events, _) = broadcast::channel(1024);
    let (domain_events, _) = broadcast::channel(1024);
    worker::run(
        settings,
        pool,
        events,
        domain_events,
        Arc::new(Stats::default()),
    )
    .await
}
