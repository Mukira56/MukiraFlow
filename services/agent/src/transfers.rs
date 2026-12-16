use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const KEEP_FINISHED: Duration = Duration::from_secs(60);
const MAX_ITEMS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Out,
    In,
}

#[derive(Debug)]
struct Entry {
    id: u64,
    direction: Direction,
    name: String,
    peer: String,
    size: u64,
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    started: Instant,
    finished: Option<(Instant, Result<String, String>)>,
}

#[derive(Debug, Default)]
pub struct Board {
    inner: Mutex<(u64, Vec<Entry>)>,
}

impl Board {
    pub fn start(
        &self,
        direction: Direction,
        name: &str,
        peer: &str,
        size: u64,
    ) -> (u64, Arc<AtomicU64>) {
        let done = Arc::new(AtomicU64::new(0));
        let Ok(mut g) = self.inner.lock() else {
            return (0, done);
        };
        let (next, items) = &mut *g;
        *next += 1;
        let id = *next;
        let now = Instant::now();
        items.retain(|e| {
            e.finished
                .as_ref()
                .is_none_or(|(t, _)| now.duration_since(*t) < KEEP_FINISHED)
        });
        while items.len() >= MAX_ITEMS {
            match items.iter().position(|e| e.finished.is_some()) {
                Some(i) => {
                    items.remove(i);
                }
                None => break,
            }
        }
        items.push(Entry {
            id,
            direction,
            name: name.to_owned(),
            peer: peer.to_owned(),
            size,
            done: done.clone(),
            cancel: Arc::default(),
            started: now,
            finished: None,
        });
        (id, done)
    }

    pub fn cancel_flag(&self, id: u64) -> Arc<AtomicBool> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.1.iter().find(|e| e.id == id).map(|e| e.cancel.clone()))
            .unwrap_or_default()
    }

    pub fn cancel(&self, id: u64) -> bool {
        let Ok(g) = self.inner.lock() else {
            return false;
        };
        match g.1.iter().find(|e| e.id == id && e.finished.is_none()) {
            Some(e) => {
                e.cancel.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    pub fn finish(&self, id: u64, result: Result<String, String>) {
        if let Ok(mut g) = self.inner.lock()
            && let Some(e) = g.1.iter_mut().find(|e| e.id == id)
        {
            e.finished = Some((Instant::now(), result));
        }
    }

    pub fn snapshot(&self) -> Value {
        let Ok(g) = self.inner.lock() else {
            return json!([]);
        };
        let now = Instant::now();
        let items: Vec<Value> =
            g.1.iter()
                .filter(|e| {
                    e.finished
                        .as_ref()
                        .is_none_or(|(t, _)| now.duration_since(*t) < KEEP_FINISHED)
                })
                .map(|e| {
                    let (state, detail, end) = match &e.finished {
                        None => ("active", None, now),
                        Some((t, Ok(d))) => ("done", Some(d.clone()), *t),
                        Some((t, Err(d))) => ("failed", Some(d.clone()), *t),
                    };
                    json!({
                        "id": e.id,
                        "direction": if e.direction == Direction::Out { "out" } else { "in" },
                        "name": e.name,
                        "peer": e.peer,
                        "size": e.size,
                        "done": e.done.load(Ordering::Relaxed).min(e.size),
                        "state": state,
                        "detail": detail,
                        "secs": end.duration_since(e.started).as_secs_f64(),
                    })
                })
                .collect();
        Value::Array(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_outcome_are_reported() {
        let b = Board::default();
        let (id, done) = b.start(Direction::In, "a.iso", "win", 1000);
        done.store(250, Ordering::Relaxed);
        let s = b.snapshot();
        assert_eq!(s[0]["state"], "active");
        assert_eq!(s[0]["done"], 250);
        assert_eq!(s[0]["direction"], "in");
        b.finish(id, Ok("/tmp/a.iso".into()));
        let s = b.snapshot();
        assert_eq!(s[0]["state"], "done");
        assert_eq!(s[0]["detail"], "/tmp/a.iso");
    }

    #[test]
    fn only_active_transfers_can_be_cancelled() {
        let b = Board::default();
        let (id, _) = b.start(Direction::Out, "a", "p", 10);
        let flag = b.cancel_flag(id);
        assert!(b.cancel(id));
        assert!(flag.load(Ordering::Relaxed));
        b.finish(id, Err("cancelled".into()));
        assert!(!b.cancel(id));
        assert!(!b.cancel(999));
    }

    #[test]
    fn finished_entries_make_room_but_active_ones_stay() {
        let b = Board::default();
        let (first, _) = b.start(Direction::Out, "keep", "p", 1);
        for i in 0..(MAX_ITEMS * 2) {
            let (id, _) = b.start(Direction::Out, &format!("f{i}"), "p", 1);
            b.finish(id, Ok(String::new()));
        }
        let s = b.snapshot();
        let items = s.as_array().map_or(0, Vec::len);
        assert!(items <= MAX_ITEMS, "{items}");
        assert!(
            s.as_array()
                .is_some_and(|a| a.iter().any(|e| e["id"] == first))
        );
    }
}
