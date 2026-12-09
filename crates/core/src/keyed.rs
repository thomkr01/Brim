//! One async lock per key (a server, an appeal): work under the same key goes one at a time, work
//! under other keys never waits for it. The map holds a lock only while someone uses it or until
//! it grows past `KEEP`; then every lock nobody holds goes.
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex},
};
use tokio::sync::Mutex as Gate;

const KEEP: usize = 256;

pub struct Keyed<K>(Mutex<HashMap<K, Arc<Gate<()>>>>);

impl<K: Eq + Hash> Default for Keyed<K> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<K: Eq + Hash> Keyed<K> {
    /// The key's lock; `.lock().await` it.
    pub fn of(&self, key: K) -> Arc<Gate<()>> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if all.len() >= KEEP {
            all.retain(|_, g| Arc::strong_count(g) > 1);
        }
        all.entry(key).or_default().clone()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_key_waits_for_itself_and_not_for_another() {
        let k: Keyed<u64> = Keyed::default();
        let a = k.of(1);
        let _held = a.lock().await;
        assert!(k.of(1).try_lock().is_err(), "same key waits");
        assert!(k.of(2).try_lock().is_ok(), "another key does not");
    }

    #[test]
    fn idle_locks_go_when_the_map_is_full() {
        let k: Keyed<u64> = Keyed::default();
        let held = k.of(0);
        for i in 1..=2 * KEEP as u64 {
            k.of(i);
        }
        assert!(k.len() <= KEEP + 1, "{}", k.len());
        assert!(Arc::ptr_eq(&held, &k.of(0)), "a lock in use stays");
    }
}
