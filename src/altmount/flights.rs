//! One piece of work for everybody who asks for the same thing at once.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};

type Waiting<T> = HashMap<String, (bool, tokio::task::AbortHandle, Shared<BoxFuture<'static, Option<T>>>)>;

pub struct Flights<T: Clone>(Arc<Mutex<Waiting<T>>>);

impl<T: Clone> Default for Flights<T> {
    fn default() -> Self {
        Flights(Default::default())
    }
}

fn lock<T: Clone>(all: &Mutex<Waiting<T>>) -> MutexGuard<'_, Waiting<T>> {
    all.lock().unwrap_or_else(|e| e.into_inner())
}

/// Removes the entry when the work ends, also when it panics.
struct Entry<T: Clone>(Arc<Mutex<Waiting<T>>>, String);

impl<T: Clone> Drop for Entry<T> {
    fn drop(&mut self) {
        let old = lock(&self.0).remove(&self.1);
        drop(old);
    }
}

impl<T: Clone + Send + Sync + 'static> Flights<T> {
    /// Called after the timed-out waiter has dropped its clone. The map must
    /// be the sole owner, and a night job always runs to completion.
    pub fn cancel_unused(&self, key: &str) {
        let all = lock(&self.0);
        if let Some((false, task, result)) = all.get(key)
            && result.strong_count() == Some(1)
        {
            task.abort();
        }
    }

    /// Joins the running work for `key` or starts `work`. It runs to its end
    /// unless explicitly cancelled after a playback timeout. Gives the result (`None`: it panicked)
    /// and whether the work was started in the background.
    pub async fn share(&self, key: &str, background: bool, work: impl Future<Output = T> + Send + 'static) -> (Option<T>, bool) {
        let (was_background, _, result) = {
            let mut all = lock(&self.0);
            all.entry(key.to_string())
                .or_insert_with(|| {
                    let entry = Entry(self.0.clone(), key.to_string());
                    let task = tokio::spawn(async move {
                        let _entry = entry;
                        work.await
                    });
                    (background, task.abort_handle(), task.map(Result::ok).boxed().shared())
                })
                .clone()
        };
        (result.await, was_background)
    }
}
