use rand::{RngExt, SeedableRng};
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::Mutex;

/// A thread-safe random number generator. The generator is seeded with a constant value and should
/// NOT be used for cryptographic algorithms. This is only intended for the backoff jitter where such
/// security is of no concern.
static RNG: LazyLock<Mutex<rand::rngs::SmallRng>> =
    LazyLock::new(|| Mutex::new(rand::rngs::SmallRng::seed_from_u64(0)));

/// Configuration for exponential back-off with optional jitter.
///
/// Each successive attempt waits `initial_secs × factor^attempt` seconds, capped at `max_secs`.
/// A random value in `[0, jitter)` is added to avoid synchronised retries. After `max_attempts`
/// the strategy signals that retrying should stop.
#[derive(Debug, Copy, Clone, Deserialize)]
#[cfg_attr(feature = "config-schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct ExponentialBackoff {
    /// Wait time in seconds for the first retry.
    pub initial_secs: u64,

    /// Maximum wait time in seconds between retries.
    pub max_secs: u64,

    /// Maximum number of attempts before giving up.
    pub max_attempts: u64,

    /// Multiplicative factor applied to the wait time after each attempt.
    pub factor: f64,

    /// Upper bound of random jitter added to each wait time (seconds).
    pub jitter: f64,
}

impl Default for ExponentialBackoff {
    fn default() -> Self {
        Self {
            initial_secs: 2,
            max_secs: 60,
            max_attempts: 10,
            factor: 2.0,
            jitter: 0.1,
        }
    }
}

impl ExponentialBackoff {
    /// Creates a back-off strategy that permits exactly one attempt with no waiting.
    pub fn once() -> Self {
        Self {
            initial_secs: 0,
            max_secs: 0,
            max_attempts: 1,
            factor: 0.0,
            jitter: 0.0,
        }
    }

    /// Returns how long to wait before the next attempt, or `None` if `attempt` has reached or
    /// exceeded `max_attempts`.
    pub async fn delay_after(&self, attempt: u64) -> Option<Duration> {
        if attempt >= self.max_attempts {
            return None;
        }
        let exponent = i32::try_from(attempt).unwrap_or(i32::MAX);
        let secs = self.initial_secs as f64 * self.factor.powi(exponent);
        // `max` and `min` also swallow the NaN of `0 * inf`.
        let secs = secs.max(0.0).min(self.max_secs as f64);
        let jitter = if self.jitter > 0.0 && self.jitter.is_finite() {
            RNG.lock().await.random_range(0.0..self.jitter)
        } else {
            0.0
        };
        Some(Duration::try_from_secs_f64(secs + jitter).unwrap_or(Duration::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_delay_grows_by_the_factor_up_to_the_maximum() {
        let backoff = ExponentialBackoff {
            initial_secs: 1,
            max_secs: 3,
            max_attempts: 5,
            factor: 1.5,
            jitter: 0.0,
        };
        let mut delays = Vec::new();
        for attempt in 1..=5 {
            delays.push(backoff.delay_after(attempt).await);
        }
        assert_eq!(
            delays,
            [Some(1.5), Some(2.25), Some(3.0), Some(3.0), None]
                .map(|secs| secs.map(Duration::from_secs_f64)),
        );
    }

    #[tokio::test]
    async fn jitter_is_added_even_if_it_is_less_than_a_second() {
        let backoff = ExponentialBackoff {
            initial_secs: 0,
            jitter: 0.5,
            ..ExponentialBackoff::default()
        };
        let delay = backoff.delay_after(1).await.expect("an attempt is left");
        assert!(delay > Duration::ZERO && delay < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn odd_values_do_not_panic() {
        for (factor, jitter) in [(0.0, 0.0), (-2.0, -1.0), (f64::MAX, f64::NAN), (2.0, 0.0)] {
            let backoff = ExponentialBackoff {
                initial_secs: 0,
                max_attempts: u64::MAX,
                factor,
                jitter,
                ..ExponentialBackoff::default()
            };
            let delay = backoff.delay_after(u64::MAX - 1).await;
            assert!(delay.is_some_and(|delay| delay <= Duration::from_secs(60)));
        }
    }
}
