use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use sqlx::PgPool;
use std::{net::IpAddr, num::NonZeroU32, sync::Arc};

use crate::config::Settings;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub settings: Arc<Settings>,
    pub auth_rate_limiter: Arc<DefaultKeyedRateLimiter<IpAddr>>,
}

impl AppState {
    /// Creates shared state, building the per-IP authentication rate limiter from settings.
    pub fn new(pool: PgPool, settings: Settings) -> Self {
        let quota = Quota::per_minute(
            NonZeroU32::new(settings.auth_rate_limit_per_minute)
                .expect("validated rate limit must be greater than zero"),
        );
        Self {
            pool,
            settings: Arc::new(settings),
            auth_rate_limiter: Arc::new(RateLimiter::keyed(quota)),
        }
    }
}
