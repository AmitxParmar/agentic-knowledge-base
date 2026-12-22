//! In-house token-bucket rate limiting for the HTTP API.
//!
//! One bucket per presented bearer token. No new dependency: the limiter is a
//! `Mutex<HashMap<..>>` with a monotonic `Instant` clock, so it is cheap enough
//! for the single-process deployment in ADR-0014 and does not need Redis.
//!
//! `RATE_LIMIT_RPS=0` disables limiting (useful for benchmarks and tests).
//! Buckets are pruned lazily once the map crosses [`PRUNE_THRESHOLD`]; a token
//! that stops calling does not pin memory forever.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Prune once this many buckets are tracked.
const PRUNE_THRESHOLD: usize = 1024;
/// A bucket idle for longer than this is dropped during a prune.
const BUCKET_IDLE_TTL: Duration = Duration::from_secs(10 * 60);
/// Upper bound on configured rates so a typo cannot allocate unbounded work.
const MAX_RATE: u32 = 100_000;

/// Result of one `check` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub allowed: bool,
    /// How long the caller should wait before retrying. `ZERO` when allowed.
    pub retry_after: Duration,
}

impl Decision {
    const ALLOWED: Self = Self {
        allowed: true,
        retry_after: Duration::ZERO,
    };
}

/// Per-token token bucket.
pub struct RateLimiter {
    /// Tokens added per second. `0` disables limiting.
    rps: f64,
    /// Maximum tokens a bucket can hold (the burst).
    burst: f64,
    buckets: Mutex<HashMap<u64, Bucket>>,
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

impl RateLimiter {
    /// `rps == 0` disables limiting. `burst` is clamped to at least one token.
    pub fn new(rps: u32, burst: u32) -> Self {
        let rps = rps.min(MAX_RATE);
        let burst = burst.clamp(1, MAX_RATE);
        Self {
            rps: f64::from(rps),
            burst: f64::from(burst),
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Consume one token for `key`, or report how long to wait.
    pub fn check(&self, key: &str) -> Decision {
        self.check_at(key, Instant::now())
    }

    fn check_at(&self, key: &str, now: Instant) -> Decision {
        if self.rps == 0.0 {
            return Decision::ALLOWED;
        }

        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if buckets.len() >= PRUNE_THRESHOLD {
            buckets.retain(|_, bucket| now.duration_since(bucket.updated) < BUCKET_IDLE_TTL);
        }

        let hashed = hash_key(key);
        let bucket = buckets.entry(hashed).or_insert(Bucket {
            tokens: self.burst,
            updated: now,
        });

        let elapsed = now.saturating_duration_since(bucket.updated).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.rps).min(self.burst);
        bucket.updated = now;

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Decision::ALLOWED
        } else {
            let seconds = ((1.0 - bucket.tokens) / self.rps).ceil().max(1.0) as u64;
            Decision {
                allowed: false,
                retry_after: Duration::from_secs(seconds),
            }
        }
    }
}

/// FNV-1a over the token bytes.
///
/// The hash is only a map key; collisions make two callers share a bucket, they
/// do not let a caller escape one. Tokens are never stored, only their hashes.
fn hash_key(key: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_the_burst_then_denies() {
        let limiter = RateLimiter::new(1, 3);
        let now = Instant::now();

        for _ in 0..3 {
            assert!(limiter.check_at("token-a", now).allowed);
        }

        let denied = limiter.check_at("token-a", now);
        assert!(!denied.allowed);
        assert_eq!(denied.retry_after, Duration::from_secs(1));
    }

    #[test]
    fn refills_over_time() {
        let limiter = RateLimiter::new(2, 1);
        let start = Instant::now();

        assert!(limiter.check_at("token-a", start).allowed);
        assert!(!limiter.check_at("token-a", start).allowed);

        // Half a second at 2 rps adds exactly one token.
        let later = start + Duration::from_millis(500);
        assert!(limiter.check_at("token-a", later).allowed);
    }

    #[test]
    fn separate_keys_have_separate_buckets() {
        let limiter = RateLimiter::new(1, 1);
        let now = Instant::now();

        assert!(limiter.check_at("token-a", now).allowed);
        assert!(!limiter.check_at("token-a", now).allowed);
        assert!(limiter.check_at("token-b", now).allowed);
    }

    #[test]
    fn disabled_limiter_allows_everything() {
        let limiter = RateLimiter::new(0, 1);
        let now = Instant::now();

        for _ in 0..10 {
            assert!(limiter.check_at("token-a", now).allowed);
        }
    }

    #[test]
    fn prunes_idle_buckets_at_the_threshold() {
        let limiter = RateLimiter::new(1, 1);
        let start = Instant::now();

        // Cross the threshold with buckets that will all be idle.
        for index in 0..PRUNE_THRESHOLD {
            assert!(limiter.check_at(&format!("old-{index}"), start).allowed);
        }

        let later = start + BUCKET_IDLE_TTL + Duration::from_secs(1);
        assert!(limiter.check_at("new", later).allowed);

        let buckets = limiter.buckets.lock().expect("lock");
        assert_eq!(buckets.len(), 1, "only the fresh bucket remains");
    }

    #[test]
    fn burst_is_at_least_one() {
        let limiter = RateLimiter::new(1, 0);
        let now = Instant::now();
        assert!(limiter.check_at("token-a", now).allowed);
        assert!(!limiter.check_at("token-a", now).allowed);
    }
}
