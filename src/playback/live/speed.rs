//! How fast a playback is read, over the last seconds.
use std::collections::VecDeque;

const WINDOW: i64 = 45_000;

/// Cumulative bytes about once a second.
#[derive(Default)]
pub(super) struct Speed {
    pub samples: VecDeque<(i64, u64)>,
    /// When the present run of requests started.
    pub burst: (i64, u64),
}

impl Speed {
    pub fn request(&mut self, now: i64, bytes: u64) {
        if self.samples.back().is_none_or(|last| now - last.0 > WINDOW) {
            self.burst = (now, bytes);
        }
    }

    /// True about once a second.
    pub fn add(&mut self, now: i64, bytes: u64) -> bool {
        let count = self.samples.len();
        let new = count < 2 || now - self.samples[count - 2].0 >= 1000;
        if !new {
            self.samples.pop_back();
        }
        self.samples.push_back((now, bytes));
        while self.samples.len() > 1 && now - self.samples[0].0 > WINDOW {
            self.samples.pop_front();
        }
        new
    }

    /// An open transfer shows its real speed. A closed one is a buffer being
    /// played, so the same bytes are spread over the time until now.
    pub fn bits_per_second(&self, open: bool, now: i64) -> u64 {
        let (Some(&first), Some(&last)) = (self.samples.front(), self.samples.back()) else { return 0 };
        let per_second = |bytes: u64, ms: i64| (bytes as f64 * 8000.0 / ms as f64) as u64;
        if open && last.0 > first.0 && last.1 > first.1 {
            return per_second(last.1 - first.1, last.0 - first.0);
        }
        let from = if !open && first.1 < last.1 && first.0 < self.burst.0 { first } else { self.burst };
        per_second(last.1.saturating_sub(from.1), (now - from.0).max(1000))
    }
}
