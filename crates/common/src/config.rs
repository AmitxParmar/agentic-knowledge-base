//! Process configuration.
//!
//! Values come from the environment. `from_map` exists so tests can build a
//! `Settings` without mutating process-global state.

use std::net::SocketAddr;

use thiserror::Error;
use uuid::Uuid;

/// Seeded demo tenant from `apps/hub/migrations/0002_seed.sql`.
///
/// P5 is still single-tenant. The value is deployment configuration, never a
/// request field, and must be set explicitly outside the demo stack.
pub const DEFAULT_TENANT_ID: &str = "0192a000-0000-7000-8000-000000000001";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("{0} must be set")]
    Missing(&'static str),
    #[error("{name} is invalid: {value:?}")]
    Invalid { name: &'static str, value: String },
    #[error("{0} uses a demo value; set a real secret when APP_ENV=production")]
    DemoToken(&'static str),
}

/// Runtime settings shared by the API and the ingest worker.
#[derive(Clone, Debug)]
pub struct Settings {
    /// DeviceHub database. Deliberately *not* `DATABASE_URL`, which the
    /// Knowledge Base API already owns in its own service.
    ///
    /// The runtime role should be a non-`BYPASSRLS` application role. The
    /// migrations can use `migration_database_url` instead when that differs.
    pub database_url: String,
    /// Optional owner URL used only for SQLx migrations. When unset, migrations
    /// run on `database_url`. Keeping this separate lets the hub query as a
    /// restricted role while an owner applies schema changes.
    pub migration_database_url: Option<String>,
    /// Deployment tenant for the single-tenant P5 slice. It is set on every
    /// database connection as `app.tenant_id` and is never accepted from a
    /// request body, MQTT topic or model output.
    pub tenant_id: Uuid,

    /// Bearer token for `/v1/*`. Demo-only; see `SECURITY.md` for the real design.
    /// Presenting it makes the caller an `agent`: read plus action *requests*.
    pub api_token: String,
    /// Optional token that makes the caller an `operator`: the only role that can
    /// approve or reject an action. Unset means nobody can approve (fail closed).
    pub operator_token: Option<String>,
    /// Optional token for `admin`, which may approve across the whole tenant.
    pub admin_token: Option<String>,
    pub bind: SocketAddr,
    pub cors_origins: Vec<String>,
    pub db_max_connections: u32,
    pub mqtt_host: String,
    pub mqtt_port: u16,
    pub mqtt_client_id: String,
    pub mqtt_username: Option<String>,
    pub mqtt_password: Option<String>,
    /// Cloud brokers offer TLS only (usually 8883). Local Mosquitto uses plain TCP.
    pub mqtt_tls: bool,
    /// Contract prefix, `dh/v1`. Topics are `{prefix}/d/{id}/{kind}`.
    pub mqtt_topic_prefix: String,
    /// A device is offline when nothing has been seen for this long.
    pub heartbeat_timeout_secs: i64,
    /// Telemetry history retention. Neon's free tier cannot hold much more.
    pub telemetry_retention_hours: i32,
    /// Delivered outbox rows older than this are pruned by the worker.
    pub outbox_retention_hours: i64,
    /// Warn when the oldest undispatched outbox row is older than this.
    pub outbox_lag_warn_seconds: i64,
    /// Per-token request rate. `0` disables limiting (benchmarks, tests).
    pub rate_limit_rps: u32,
    /// Per-token burst. Clamped to at least one token.
    pub rate_limit_burst: u32,
}

impl Settings {
    /// Read settings from the process environment, loading `.env` if present.
    pub fn from_env() -> Result<Self, ConfigError> {
        // A missing .env is normal in production; ignore the error.
        let _ = dotenvy::dotenv();
        Self::from_map(|key| std::env::var(key).ok())
    }

    /// Build settings from any key/value source.
    pub fn from_map<F>(get: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let database_url = required(&get, "HUB_DATABASE_URL")?;
        let migration_database_url = optional(&get, "HUB_MIGRATION_DATABASE_URL");
        let tenant_id = parse_uuid_or(&get, "HUB_TENANT_ID", DEFAULT_TENANT_ID)?;
        let api_token = required(&get, "HUB_API_TOKEN")?;
        let operator_token = optional(&get, "HUB_OPERATOR_TOKEN");
        let admin_token = optional(&get, "HUB_ADMIN_TOKEN");

        if optional(&get, "APP_ENV").is_some_and(|env| env.eq_ignore_ascii_case("production")) {
            for (name, value) in [
                ("HUB_API_TOKEN", Some(api_token.as_str())),
                ("HUB_OPERATOR_TOKEN", operator_token.as_deref()),
                ("HUB_ADMIN_TOKEN", admin_token.as_deref()),
            ] {
                if value.is_some_and(is_demo_token) {
                    return Err(ConfigError::DemoToken(name));
                }
            }
        }

        let port: u16 = parse_or(&get, "PORT", 8080)?;
        let host = optional(&get, "HUB_BIND_HOST").unwrap_or_else(|| "0.0.0.0".to_string());
        let bind = format!("{host}:{port}")
            .parse::<SocketAddr>()
            .map_err(|_| ConfigError::Invalid {
                name: "HUB_BIND_HOST",
                value: host,
            })?;

        let cors_origins = optional(&get, "CORS_ORIGINS")
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|origin| !origin.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .filter(|origins| !origins.is_empty())
            .unwrap_or_else(|| vec!["http://localhost:3000".to_string()]);

        Ok(Self {
            database_url,
            migration_database_url,
            tenant_id,
            api_token,
            operator_token,
            admin_token,
            bind,
            cors_origins,
            db_max_connections: parse_or(&get, "DB_MAX_CONNECTIONS", 5)?,
            mqtt_host: optional(&get, "MQTT_HOST").unwrap_or_else(|| "localhost".to_string()),
            mqtt_port: parse_or(&get, "MQTT_PORT", 1883)?,
            mqtt_client_id: optional(&get, "MQTT_CLIENT_ID").unwrap_or_else(|| {
                format!("hub-worker-{}", &uuid::Uuid::new_v4().to_string()[..8])
            }),
            mqtt_username: optional(&get, "MQTT_USERNAME"),
            mqtt_password: optional(&get, "MQTT_PASSWORD"),
            mqtt_tls: parse_or(&get, "MQTT_TLS", false)?,
            mqtt_topic_prefix: optional(&get, "MQTT_TOPIC_PREFIX")
                .unwrap_or_else(|| "dh/v1".to_string())
                .trim_end_matches('/')
                .to_string(),
            heartbeat_timeout_secs: parse_or(&get, "HEARTBEAT_TIMEOUT_SECS", 15)?,
            telemetry_retention_hours: parse_or(&get, "TELEMETRY_RETENTION_HOURS", 48)?,
            outbox_retention_hours: parse_or(&get, "OUTBOX_RETENTION_HOURS", 168i64)?
                .clamp(1, 24 * 365),
            outbox_lag_warn_seconds: parse_or(&get, "OUTBOX_LAG_WARN_SECONDS", 60i64)?
                .clamp(5, 3600),
            rate_limit_rps: parse_or(&get, "RATE_LIMIT_RPS", 50u32)?.min(100_000),
            rate_limit_burst: parse_or(&get, "RATE_LIMIT_BURST", 100u32)?.clamp(1, 100_000),
        })
    }
}

/// Demo credentials are only valid for local development (ADR-0021).
fn is_demo_token(value: &str) -> bool {
    value.starts_with("dev-") || value.ends_with("-change-me") || value.ends_with("_change_me")
}

fn required<F>(get: &F, key: &'static str) -> Result<String, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    optional(get, key).ok_or(ConfigError::Missing(key))
}

fn optional<F>(get: &F, key: &str) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    get(key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_or<F, T>(get: &F, key: &'static str, default: T) -> Result<T, ConfigError>
where
    F: Fn(&str) -> Option<String>,
    T: std::str::FromStr,
{
    match optional(get, key) {
        None => Ok(default),
        Some(raw) => raw.parse::<T>().map_err(|_| ConfigError::Invalid {
            name: key,
            value: raw,
        }),
    }
}

fn parse_uuid_or<F>(get: &F, key: &'static str, default: &str) -> Result<Uuid, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    let raw = optional(get, key).unwrap_or_else(|| default.to_string());
    Uuid::parse_str(&raw).map_err(|_| ConfigError::Invalid {
        name: key,
        value: raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn settings(pairs: &[(&str, &str)]) -> Result<Settings, ConfigError> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        Settings::from_map(|key| map.get(key).cloned())
    }

    #[test]
    fn applies_defaults() {
        let s = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
        ])
        .expect("valid settings");

        assert_eq!(s.bind.to_string(), "0.0.0.0:8080");
        assert_eq!(s.mqtt_port, 1883);
        assert!(!s.mqtt_tls);
        assert_eq!(s.db_max_connections, 5);
        assert_eq!(s.heartbeat_timeout_secs, 15);
        assert_eq!(s.telemetry_retention_hours, 48);
        assert_eq!(s.outbox_retention_hours, 168);
        assert_eq!(s.outbox_lag_warn_seconds, 60);
        assert_eq!(s.rate_limit_rps, 50);
        assert_eq!(s.rate_limit_burst, 100);
        assert_eq!(s.cors_origins, vec!["http://localhost:3000"]);
        assert_eq!(s.tenant_id, Uuid::parse_str(DEFAULT_TENANT_ID).unwrap());
        assert!(s.migration_database_url.is_none());
    }

    #[test]
    fn reads_migration_url_and_tenant_override() {
        let s = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            (
                "HUB_MIGRATION_DATABASE_URL",
                "postgres://owner@localhost/dh",
            ),
            ("HUB_API_TOKEN", "token"),
            ("HUB_TENANT_ID", "0192a000-0000-7000-8000-000000000099"),
        ])
        .expect("valid settings");

        assert_eq!(
            s.migration_database_url.as_deref(),
            Some("postgres://owner@localhost/dh")
        );
        assert_eq!(
            s.tenant_id,
            Uuid::parse_str("0192a000-0000-7000-8000-000000000099").unwrap()
        );
    }

    #[test]
    fn rejects_bad_tenant_id() {
        let err = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("HUB_TENANT_ID", "not-a-uuid"),
        ])
        .unwrap_err();
        assert_eq!(
            err,
            ConfigError::Invalid {
                name: "HUB_TENANT_ID",
                value: "not-a-uuid".into()
            }
        );
    }

    #[test]
    fn requires_database_and_token() {
        assert_eq!(
            settings(&[("HUB_API_TOKEN", "t")]).unwrap_err(),
            ConfigError::Missing("HUB_DATABASE_URL")
        );
        assert_eq!(
            settings(&[("HUB_DATABASE_URL", "postgres://x")]).unwrap_err(),
            ConfigError::Missing("HUB_API_TOKEN")
        );
    }

    #[test]
    fn production_rejects_demo_tokens() {
        for (key, value) in [
            ("HUB_API_TOKEN", "dev-hub-agent-token"),
            ("HUB_API_TOKEN", "api-change-me"),
            ("HUB_OPERATOR_TOKEN", "dev-hub-operator-token"),
            ("HUB_ADMIN_TOKEN", "admin_change_me"),
        ] {
            let mut pairs = vec![
                ("APP_ENV", "production"),
                ("HUB_DATABASE_URL", "postgres://localhost/dh"),
                ("HUB_API_TOKEN", "real-api-token"),
            ];
            if key != "HUB_API_TOKEN" {
                pairs.push((key, value));
            } else {
                pairs[2] = (key, value);
            }
            assert_eq!(settings(&pairs).unwrap_err(), ConfigError::DemoToken(key));
        }
    }

    #[test]
    fn production_accepts_real_tokens_and_development_allows_demo() {
        let prod = settings(&[
            ("APP_ENV", "production"),
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "real-api-token"),
            ("HUB_OPERATOR_TOKEN", "real-operator-token"),
        ])
        .expect("real tokens are valid in production");
        assert_eq!(prod.api_token, "real-api-token");

        let dev = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "dev-hub-agent-token"),
        ])
        .expect("demo tokens remain valid in development");
        assert_eq!(dev.api_token, "dev-hub-agent-token");
    }

    #[test]
    fn reads_mqtt_tls_flag() {
        let s = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("MQTT_TLS", "true"),
            ("MQTT_PORT", "8883"),
        ])
        .expect("valid settings");

        assert!(s.mqtt_tls);
        assert_eq!(s.mqtt_port, 8883);
    }

    #[test]
    fn splits_cors_origins() {
        let s = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("CORS_ORIGINS", "https://a.example , ,https://b.example"),
        ])
        .expect("valid settings");

        assert_eq!(
            s.cors_origins,
            vec!["https://a.example", "https://b.example"]
        );
    }

    #[test]
    fn reads_and_bounds_outbox_settings() {
        let s = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("OUTBOX_RETENTION_HOURS", "24"),
            ("OUTBOX_LAG_WARN_SECONDS", "10"),
        ])
        .expect("valid settings");
        assert_eq!(s.outbox_retention_hours, 24);
        assert_eq!(s.outbox_lag_warn_seconds, 10);

        let clamped = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("OUTBOX_RETENTION_HOURS", "0"),
            ("OUTBOX_LAG_WARN_SECONDS", "0"),
        ])
        .expect("valid settings");
        assert_eq!(clamped.outbox_retention_hours, 1);
        assert_eq!(clamped.outbox_lag_warn_seconds, 5);
    }

    #[test]
    fn reads_and_bounds_rate_limit_settings() {
        let s = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("RATE_LIMIT_RPS", "10"),
            ("RATE_LIMIT_BURST", "20"),
        ])
        .expect("valid settings");
        assert_eq!(s.rate_limit_rps, 10);
        assert_eq!(s.rate_limit_burst, 20);

        // Zero rps disables limiting; burst still cannot be zero.
        let disabled = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("RATE_LIMIT_RPS", "0"),
            ("RATE_LIMIT_BURST", "0"),
        ])
        .expect("valid settings");
        assert_eq!(disabled.rate_limit_rps, 0);
        assert_eq!(disabled.rate_limit_burst, 1);

        let clamped = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("RATE_LIMIT_RPS", "999999"),
            ("RATE_LIMIT_BURST", "999999"),
        ])
        .expect("valid settings");
        assert_eq!(clamped.rate_limit_rps, 100_000);
        assert_eq!(clamped.rate_limit_burst, 100_000);
    }

    #[test]
    fn rejects_bad_port() {
        let err = settings(&[
            ("HUB_DATABASE_URL", "postgres://localhost/dh"),
            ("HUB_API_TOKEN", "token"),
            ("PORT", "eighty"),
        ])
        .unwrap_err();
        assert_eq!(
            err,
            ConfigError::Invalid {
                name: "PORT",
                value: "eighty".into()
            }
        );
    }
}
