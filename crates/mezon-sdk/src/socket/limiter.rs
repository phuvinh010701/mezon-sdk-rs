//! Sliding-window rate limiter (ADR-0009: hand-rolled so it follows `tokio::time` and can be tested
//! with paused time; governor has its own clock).

use std::collections::VecDeque;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::{Instant, sleep_until};

/// Allows at most `max` acquisitions per `period`, FIFO among waiters.
#[derive(Debug)]
pub(crate) struct Limiter {
    max: usize,
    period: Duration,
    /// Start times of the acquisitions inside the window. The async mutex keeps waiters FIFO.
    window: Mutex<VecDeque<Instant>>,
}

impl Limiter {
    pub(crate) fn new(max: usize, period: Duration) -> Self {
        Self {
            max: max.max(1),
            period,
            window: Mutex::new(VecDeque::new()),
        }
    }

    /// Wait until an acquisition is allowed. Cancel-safe (an abandoned wait consumes nothing).
    pub(crate) async fn acquire(&self) {
        let mut w = self.window.lock().await;
        loop {
            let now = Instant::now();
            while w
                .front()
                .is_some_and(|t| now.duration_since(*t) >= self.period)
            {
                w.pop_front();
            }
            if w.len() < self.max {
                w.push_back(now);
                return;
            }
            // Full: sleep until the oldest entry leaves the window, then re-check.
            let Some(oldest) = w.front().copied() else {
                continue;
            };
            sleep_until(oldest + self.period).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn burst_then_throttle() {
        let l = Limiter::new(3, Duration::from_secs(1));
        let t0 = Instant::now();
        for _ in 0..3 {
            l.acquire().await;
        }
        assert_eq!(
            t0.elapsed(),
            Duration::ZERO,
            "first max acquisitions are immediate"
        );
        l.acquire().await;
        assert_eq!(t0.elapsed(), Duration::from_secs(1));
        l.acquire().await;
        l.acquire().await;
        assert_eq!(
            t0.elapsed(),
            Duration::from_secs(1),
            "window slid: three more fit"
        );
        l.acquire().await;
        assert_eq!(t0.elapsed(), Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn eighty_per_second() {
        let l = Limiter::new(80, Duration::from_secs(1));
        let t0 = Instant::now();
        for _ in 0..240 {
            l.acquire().await;
        }
        assert_eq!(t0.elapsed(), Duration::from_secs(2));
    }
}
