use std::time::Duration;

/// Fixed-step tick scheduler with capped catch-up and an independent snapshot
/// accumulator (snapshots are not derived by integer tick division).
#[derive(Debug, Clone)]
pub struct TickScheduler {
    step: Duration,
    snapshot: Duration,
    max_catch_up: u32,
    tick_acc: Duration,
    snapshot_acc: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Advance {
    /// Fixed steps to run now.
    pub steps: u32,
    /// Whether a snapshot is due after running the steps.
    pub snapshot: bool,
    /// Simulation time discarded because catch-up was capped.
    pub dropped: Duration,
}

impl TickScheduler {
    pub fn new(tick_hz: u32, snapshot_hz: u32, max_catch_up: u32) -> Self {
        assert!(tick_hz > 0 && snapshot_hz > 0 && max_catch_up > 0, "rates must be positive");
        Self {
            step: Duration::from_nanos(1_000_000_000 / u64::from(tick_hz)),
            snapshot: Duration::from_nanos(1_000_000_000 / u64::from(snapshot_hz)),
            max_catch_up,
            tick_acc: Duration::ZERO,
            snapshot_acc: Duration::ZERO,
        }
    }

    pub fn step_duration(&self) -> Duration {
        self.step
    }

    pub fn advance(&mut self, elapsed: Duration) -> Advance {
        let mut out = Advance::default();

        self.tick_acc += elapsed;
        while self.tick_acc >= self.step && out.steps < self.max_catch_up {
            self.tick_acc -= self.step;
            out.steps += 1;
        }
        if self.tick_acc >= self.step {
            // Too far behind: drop whole steps rather than spiralling.
            let whole = self.tick_acc.as_nanos() / self.step.as_nanos();
            out.dropped = self.step * u32::try_from(whole).unwrap_or(u32::MAX);
            self.tick_acc -= out.dropped;
        }

        self.snapshot_acc += elapsed;
        if self.snapshot_acc >= self.snapshot {
            out.snapshot = true;
            self.snapshot_acc -= self.snapshot;
            if self.snapshot_acc >= self.snapshot {
                // Never burst snapshots; keep only the phase.
                let rem = self.snapshot_acc.as_nanos() % self.snapshot.as_nanos();
                self.snapshot_acc = Duration::from_nanos(u64::try_from(rem).unwrap_or(0));
            }
        }
        out
    }

    /// Time until either a step or a snapshot becomes due.
    pub fn until_next(&self) -> Duration {
        let t = self.step.saturating_sub(self.tick_acc);
        let s = self.snapshot.saturating_sub(self.snapshot_acc);
        t.min(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_one_second_yields_rates() {
        let mut s = TickScheduler::new(30, 20, 5);
        let (mut steps, mut snaps) = (0, 0);
        for _ in 0..1000 {
            let a = s.advance(Duration::from_millis(1));
            steps += a.steps;
            snaps += u32::from(a.snapshot);
            assert_eq!(a.dropped, Duration::ZERO);
        }
        assert_eq!(steps, 30);
        assert_eq!(snaps, 20);
    }

    #[test]
    fn irregular_frames_keep_long_run_rates() {
        let mut s = TickScheduler::new(30, 20, 5);
        let (mut steps, mut snaps) = (0u32, 0u32);
        // 10 s of jittery 7/13/41 ms frames.
        let pattern = [7u64, 13, 41];
        let mut t = 0u64;
        let mut i = 0;
        while t < 10_000 {
            let dt = pattern[i % 3];
            i += 1;
            t += dt;
            let a = s.advance(Duration::from_millis(dt));
            steps += a.steps;
            snaps += u32::from(a.snapshot);
        }
        assert!((299..=301).contains(&steps), "steps {steps}");
        assert!((199..=201).contains(&snaps), "snaps {snaps}");
    }

    #[test]
    fn catch_up_is_capped_and_excess_dropped() {
        let mut s = TickScheduler::new(30, 20, 5);
        let a = s.advance(Duration::from_secs(1));
        assert_eq!(a.steps, 5);
        assert!(a.snapshot);
        assert!(a.dropped >= Duration::from_millis(800));
        // Afterwards the scheduler is back to normal cadence.
        let a = s.advance(Duration::from_millis(34));
        assert_eq!(a.steps, 1);
    }

    #[test]
    fn snapshots_are_independent_of_tick_division() {
        // 30 Hz ticks with 20 Hz snapshots: snapshot pattern is not every Nth tick.
        let mut s = TickScheduler::new(30, 20, 5);
        let mut pattern = Vec::new();
        for _ in 0..6 {
            let a = s.advance(Duration::from_nanos(33_333_334));
            pattern.push(a.snapshot);
        }
        assert_eq!(pattern.iter().filter(|b| **b).count(), 4);
    }

    #[test]
    fn until_next_is_bounded_by_step() {
        let mut s = TickScheduler::new(30, 20, 5);
        assert!(s.until_next() <= s.step_duration());
        s.advance(Duration::from_millis(20));
        assert!(s.until_next() <= Duration::from_millis(14));
    }
}
