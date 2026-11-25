//! Run the 200-slot parking simulator against a database.
//!
//! ```bash
//! HUB_DATABASE_URL=postgres://... cargo run --bin simulator
//! SIM_SLOTS=200 SIM_TICKS=40 SIM_INTERVAL_MS=500 cargo run --bin simulator
//! ```
//!
//! Applies migrations first, so it is safe on a fresh database.

use std::time::Duration;

use devicehub_hub::{db, simulator};
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = std::env::var("HUB_DATABASE_URL")?;
    let slots = env_number("SIM_SLOTS", simulator::DEFAULT_SLOTS);
    let ticks = env_number("SIM_TICKS", simulator::DEFAULT_TICKS as usize) as u32;
    let interval = env_number(
        "SIM_INTERVAL_MS",
        simulator::DEFAULT_FRAME_INTERVAL_MS as usize,
    );

    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await?;
    db::migrate(&pool).await?;

    let mut fleet = simulator::seed(&pool, slots).await?;
    tracing::info!(slots, ticks, "driving synthetic fleet");

    let report = fleet
        .run(&pool, ticks, Duration::from_millis(interval as u64))
        .await?;

    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn env_number(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}
