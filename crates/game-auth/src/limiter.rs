use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Keyed token buckets (e.g. per client IP, per username) for auth endpoints.
pub struct RateLimiter {
    capacity: f64,
    per_sec: f64,
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

impl RateLimiter {
    /// Allow `burst` requests at once, refilling `per_minute` per minute.
    pub fn new(burst: u32, per_minute: u32) -> Self {
        Self {
            capacity: f64::from(burst.max(1)),
            per_sec: f64::from(per_minute.max(1)) / 60.0,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn check(&self, key: &str, now: Instant) -> bool {
        let mut b = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        // Bound memory: forget buckets idle long enough to be full again.
        if b.len() > 10_000 {
            let full_after = Duration::from_secs_f64(self.capacity / self.per_sec);
            b.retain(|_, (_, t)| now.saturating_duration_since(*t) < full_after);
        }
        let (tokens, last) = b.entry(key.to_string()).or_insert((self.capacity, now));
        *tokens = (*tokens + now.saturating_duration_since(*last).as_secs_f64() * self.per_sec).min(self.capacity);
        *last = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_refill_per_key() {
        let l = RateLimiter::new(5, 60);
        let t = Instant::now();
        assert_eq!((0..10).filter(|_| l.check("ip-a", t)).count(), 5);
        assert!(l.check("ip-b", t), "keys are independent");
        assert!(!l.check("ip-a", t + Duration::from_millis(500)));
        assert!(l.check("ip-a", t + Duration::from_secs(2)));
    }
}
