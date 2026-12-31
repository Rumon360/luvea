//! Speed limits. Every connection asks before it takes bytes, so they share
//! a limit in turns.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, futures::Notified},
    time::{Instant, sleep},
};

/// Slow enough per connection that a server may give up on it.
const SLOW: u64 = 64 * 1024;
/// Unused time carries over this long, which makes up for late timers.
const CREDIT: f64 = 0.1;

#[derive(Debug)]
pub struct Limiter {
    /// Bytes per second. Zero is no limit.
    rate: AtomicU64,
    /// Bytes handed out beyond the limit so far, and when that was true.
    debt: Mutex<(f64, Instant)>,
    changed: Notify,
}

impl Limiter {
    pub fn new(rate: Option<u64>) -> Self {
        Self {
            rate: AtomicU64::new(rate.unwrap_or(0)),
            debt: Mutex::new((0., Instant::now())),
            changed: Notify::new(),
        }
    }

    pub fn set(&self, rate: Option<u64>) {
        self.rate.store(rate.unwrap_or(0), Relaxed);
        *self.debt.lock().unwrap() = (0., Instant::now());
        self.changed.notify_waiters();
    }

    fn rate(&self) -> Option<u64> {
        Some(self.rate.load(Relaxed)).filter(|r| *r > 0)
    }

    /// Waits for this many bytes' turn. A new limit ends the wait.
    async fn take(&self, bytes: usize) {
        // Listens before reading the rate, so no change is missed.
        let changed = self.changed.notified();
        let Some(rate) = self.rate() else { return };
        let wait = {
            let (debt, at) = &mut *self.debt.lock().unwrap();
            let rate = rate as f64;
            let now = Instant::now();
            *debt = (*debt - now.duration_since(*at).as_secs_f64() * rate).max(-CREDIT * rate);
            *at = now;
            let wait = debt.max(0.) / rate;
            *debt += bytes as f64;
            wait
        };
        if wait > 0. {
            tokio::select! {
                () = sleep(Duration::from_secs_f64(wait)) => {}
                () = changed => {}
            }
        }
    }
}

/// The limits that apply to one download: its own and everyone's.
#[derive(Debug, Clone)]
pub struct Limits(pub [Arc<Limiter>; 2]);

impl Limits {
    fn lowest(&self) -> Option<u64> {
        self.0.iter().filter_map(|l| l.rate()).min()
    }

    /// How much of `len` to take at once. Small under a low limit, so the
    /// speed is steady.
    pub fn portion(&self, len: usize) -> usize {
        self.lowest().map_or(len, |rate| {
            len.min((rate / 20).clamp(1024, 64 * 1024) as usize)
        })
    }

    pub async fn take(&self, bytes: usize) {
        for l in &self.0 {
            l.take(bytes).await;
        }
    }

    /// These resolve when a limit changes, from the moment of this call.
    pub fn changes(&self) -> [Notified<'_>; 2] {
        self.0.each_ref().map(|l| l.changed.notified())
    }

    /// The most connections worth having.
    pub fn connections(&self) -> usize {
        self.lowest()
            .map_or(usize::MAX, |rate| rate.div_ceil(SLOW) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn shares_the_limit_between_connections() {
        let limit = Arc::new(Limiter::new(Some(100_000)));
        let start = Instant::now();
        let tasks: Vec<_> = (0..4)
            .map(|_| {
                let limit = limit.clone();
                tokio::spawn(async move {
                    for _ in 0..50 {
                        limit.take(5_000).await;
                    }
                    Instant::now()
                })
            })
            .collect();
        for t in tasks {
            let took = t.await.unwrap().duration_since(start).as_secs_f64();
            assert!((9.0..=10.1).contains(&took), "{took}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn lifting_the_limit_ends_the_wait() {
        let limit = Arc::new(Limiter::new(Some(10)));
        limit.take(1_000_000).await;
        let waiting = {
            let limit = limit.clone();
            tokio::spawn(async move { limit.take(1).await })
        };
        sleep(Duration::from_secs(1)).await;
        assert!(!waiting.is_finished());
        let now = Instant::now();
        limit.set(None);
        waiting.await.unwrap();
        assert!(now.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_lowest_limit_decides() {
        let none = Arc::new(Limiter::new(None));
        let slow = Arc::new(Limiter::new(Some(100 * 1024)));
        let both = |a: &Arc<Limiter>, b: &Arc<Limiter>| Limits([a.clone(), b.clone()]);
        assert_eq!(both(&none, &none).portion(1 << 20), 1 << 20);
        assert_eq!(both(&none, &slow).portion(1 << 20), 5 * 1024);
        assert_eq!(both(&slow, &none).connections(), 2);
    }
}
