//! Runs slow checks on their own threads, so the Card never waits for them.

use std::{
    sync::{
        Arc, Mutex,
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

/// One repeating check. Dropping it ends the check without waiting for it.
pub struct Background<T> {
    latest: Arc<Mutex<Option<(Instant, T)>>>,
    _stop: Sender<()>,
    /// After this long without news, the last result no longer counts.
    stale: Duration,
}

impl<T: Clone + Send + 'static> Background<T> {
    /// `prepare` runs once on the new thread and returns the check, which then runs every `interval`.
    pub fn every<F>(interval: Duration, prepare: impl FnOnce() -> F + Send + 'static) -> Self
    where
        F: FnMut() -> Option<T>,
    {
        let latest = Arc::new(Mutex::new(None));
        let (stop, stopped) = channel::<()>();
        let results = latest.clone();
        // Without a thread there are no results, which already means Unavailable.
        let _ = std::thread::Builder::new().name("check".into()).stack_size(512 * 1024).spawn(move || {
            let mut check = prepare();
            loop {
                let result = check();
                *results.lock().unwrap() = result.map(|r| (Instant::now(), r));
                if stopped.recv_timeout(interval) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { latest, _stop: stop, stale: interval * 3 + Duration::from_secs(30) }
    }

    pub fn latest(&self) -> Option<T> {
        let latest = self.latest.lock().unwrap();
        latest.as_ref().filter(|(at, _)| at.elapsed() < self.stale).map(|(_, r)| r.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_until_dropped_and_never_makes_the_caller_wait() {
        let runs = Arc::new(Mutex::new(0));
        let counter = runs.clone();
        let started = Instant::now();
        let b = Background::every(Duration::from_millis(10), move || {
            std::thread::sleep(Duration::from_millis(100));
            move || {
                *counter.lock().unwrap() += 1;
                Some(*counter.lock().unwrap())
            }
        });
        assert_eq!(b.latest(), None);
        assert!(started.elapsed() < Duration::from_millis(80));
        std::thread::sleep(Duration::from_millis(400));
        assert!(b.latest().unwrap() > 1);
        drop(b);
        std::thread::sleep(Duration::from_millis(50));
        let after = *runs.lock().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(*runs.lock().unwrap(), after);
    }

    #[test]
    fn a_failed_check_is_unavailable() {
        let b = Background::<u8>::every(Duration::from_secs(9), || || None);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(b.latest(), None);
    }
}
