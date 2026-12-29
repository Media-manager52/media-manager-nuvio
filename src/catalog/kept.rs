//! What was made from a file, made again when the file changed.
use std::sync::{Arc, Mutex, PoisonError, RwLock, TryLockError};

/// `S` says which files it was made from; the default is "never read".
#[derive(Default)]
pub struct Kept<S, T> {
    held: RwLock<(S, Arc<T>)>,
    /// Held while the files are read.
    reading: Mutex<()>,
}

impl<S: Clone + Default + PartialEq, T> Kept<S, T> {
    /// `read` gets the old stamp, the old value and the new stamp. A large file
    /// takes a while: one request reads it, and the others get the old value
    /// meanwhile. Only the very first time does everybody wait.
    pub fn get(&self, stamp: impl Fn() -> S, read: impl FnOnce(&S, &Arc<T>, &S) -> Arc<T>) -> Arc<T> {
        let held = || self.held.read().unwrap_or_else(PoisonError::into_inner).clone();
        let (was, value) = held();
        if was == stamp() {
            return value;
        }
        let _reading = match self.reading.try_lock() {
            Ok(turn) => turn,
            Err(TryLockError::WouldBlock) if was != S::default() => return value,
            Err(_) => self.reading.lock().unwrap_or_else(PoisonError::into_inner),
        };
        let (was, value) = held();
        let now = stamp();
        if was == now {
            return value;
        }
        let value = aside(|| read(&was, &value, &now));
        *self.held.write().unwrap_or_else(PoisonError::into_inner) = (now, value.clone());
        value
    }
}

/// Other requests given to this thread go on elsewhere meanwhile.
fn aside<R>(work: impl FnOnce() -> R) -> R {
    use tokio::runtime::{Handle, RuntimeFlavor::MultiThread};
    if Handle::try_current().is_ok_and(|here| here.runtime_flavor() == MultiThread) { tokio::task::block_in_place(work) } else { work() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_waits_for_a_file_that_changed() {
        let kept = Kept::<u32, u32>::default();
        assert_eq!(*kept.get(|| 1, |_, _, now| Arc::new(*now)), 1);
        let new = kept.get(
            || 2,
            |was, old, now| {
                assert_eq!((*was, **old), (1, 1));
                // Somebody else asks while this one is reading.
                std::thread::scope(|s| {
                    let other = s.spawn(|| *kept.get(|| 2, |_, _, _| panic!("read twice"))).join();
                    assert_eq!(other.unwrap(), 1);
                });
                Arc::new(*now)
            },
        );
        assert_eq!(*new, 2);
        assert_eq!(*kept.get(|| 2, |_, _, _| panic!("read again")), 2);
    }

    #[test]
    fn the_first_time_everybody_waits() {
        let kept = Kept::<u32, u32>::default();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let slow = |_: &u32, _: &Arc<u32>, now: &u32| {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        Arc::new(*now)
                    };
                    assert_eq!(*kept.get(|| 1, slow), 1);
                });
            }
        });
    }
}
