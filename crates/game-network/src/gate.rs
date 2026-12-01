use std::time::{Duration, Instant};

use game_protocol::{Input, InputError};

/// Token bucket allowing `rate` messages per second with a burst of `rate`.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    capacity: f64,
    tokens: f64,
    per_sec: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(rate: u32, now: Instant) -> Self {
        let r = f64::from(rate.max(1));
        Self { capacity: r, tokens: r, per_sec: r, last: now }
    }

    pub fn try_take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * self.per_sec).min(self.capacity);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Accept,
    /// Duplicate or out-of-order sequence; silently ignored.
    Stale,
    RateLimited,
    Invalid(InputError),
}

/// Per-session input admission: value validation, monotonic sequence and
/// rate limiting. Stale inputs do not consume rate tokens.
#[derive(Debug, Clone)]
pub struct InputGate {
    last_seq: u32,
    bucket: TokenBucket,
}

impl InputGate {
    pub fn new(max_rate: u32, now: Instant) -> Self {
        Self { last_seq: 0, bucket: TokenBucket::new(max_rate, now) }
    }

    pub fn admit(&mut self, input: &Input, now: Instant) -> Admission {
        if let Err(e) = input.validate() {
            return Admission::Invalid(e);
        }
        if input.seq <= self.last_seq {
            return Admission::Stale;
        }
        if !self.bucket.try_take(now) {
            return Admission::RateLimited;
        }
        self.last_seq = input.seq;
        Admission::Accept
    }
}

/// Simple per-interval limiter for outgoing error notices.
#[derive(Debug, Clone)]
pub struct Throttle {
    every: Duration,
    next: Option<Instant>,
}

impl Throttle {
    pub fn new(every: Duration) -> Self {
        Self { every, next: None }
    }

    pub fn ready(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|n| now < n) {
            return false;
        }
        self.next = Some(now + self.every);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(seq: u32) -> Input {
        Input { seq, move_x: 0.0, move_z: 1.0, yaw: 0.0, jump: false, sprint: false, interact: false, talk: false }
    }

    #[test]
    fn ignores_duplicate_and_out_of_order() {
        let t = Instant::now();
        let mut g = InputGate::new(60, t);
        assert_eq!(g.admit(&input(1), t), Admission::Accept);
        assert_eq!(g.admit(&input(1), t), Admission::Stale);
        assert_eq!(g.admit(&input(5), t), Admission::Accept);
        assert_eq!(g.admit(&input(3), t), Admission::Stale);
        assert_eq!(g.admit(&input(6), t), Admission::Accept);
    }

    #[test]
    fn rejects_invalid_values_without_advancing_seq() {
        let t = Instant::now();
        let mut g = InputGate::new(60, t);
        let bad = Input { move_x: f32::NAN, ..input(1) };
        assert!(matches!(g.admit(&bad, t), Admission::Invalid(_)));
        assert_eq!(g.admit(&input(1), t), Admission::Accept);
    }

    #[test]
    fn rate_limit_allows_burst_then_refills() {
        let t = Instant::now();
        let mut g = InputGate::new(60, t);
        let mut accepted = 0;
        for seq in 1..=100 {
            if g.admit(&input(seq), t) == Admission::Accept {
                accepted += 1;
            }
        }
        assert_eq!(accepted, 60);
        assert_eq!(g.admit(&input(101), t), Admission::RateLimited);
        // Half a second later, 30 more tokens.
        let later = t + Duration::from_millis(500);
        let mut more = 0;
        for seq in 200..300 {
            if g.admit(&input(seq), later) == Admission::Accept {
                more += 1;
            }
        }
        assert_eq!(more, 30);
    }

    #[test]
    fn sustained_rate_at_limit_is_accepted() {
        let t0 = Instant::now();
        let mut g = InputGate::new(60, t0);
        for i in 0..600u32 {
            let now = t0 + Duration::from_micros(u64::from(i) * 16_667);
            assert_eq!(g.admit(&input(i + 1), now), Admission::Accept, "input {i}");
        }
    }

    #[test]
    fn throttle_spaces_events() {
        let t = Instant::now();
        let mut th = Throttle::new(Duration::from_secs(1));
        assert!(th.ready(t));
        assert!(!th.ready(t + Duration::from_millis(500)));
        assert!(th.ready(t + Duration::from_millis(1000)));
    }
}
