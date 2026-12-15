//! Event distribution and bounded buffering primitives.
//!
//! High-frequency streams (audio levels, perception frames) must never grow
//! without bound. This crate provides a bounded broadcast bus for UI/runtime
//! events plus drop-oldest queues and latest-value cells for coalescing streams.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use companion_protocol::{now_unix_ms, CompanionEvent, EventEnvelope};
use tokio::sync::{broadcast, watch};

/// Fan-out event bus backed by a bounded broadcast channel.
///
/// Publishing never blocks. Slow subscribers observe a `Lagged` error and can
/// resynchronise from persistent storage instead of stalling the runtime.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<EventEnvelope>,
    seq: Arc<AtomicU64>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(16));
        Self {
            tx,
            seq: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn publish(&self, event: CompanionEvent) -> EventEnvelope {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let envelope = EventEnvelope {
            seq,
            timestamp_unix_ms: now_unix_ms(),
            event,
        };
        let _ = self.tx.send(envelope.clone());
        envelope
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }

    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}

/// Bounded queue that drops the oldest item when full.
///
/// Used for perception frames, audio chunks and action results where freshness
/// matters more than completeness.
#[derive(Debug)]
pub struct DropOldestQueue<T> {
    inner: Mutex<QueueInner<T>>,
    capacity: usize,
    dropped: AtomicU64,
    pushed: AtomicU64,
}

#[derive(Debug)]
struct QueueInner<T> {
    items: VecDeque<T>,
}

impl<T> DropOldestQueue<T> {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            inner: Mutex::new(QueueInner {
                items: VecDeque::with_capacity(capacity),
            }),
            capacity,
            dropped: AtomicU64::new(0),
            pushed: AtomicU64::new(0),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Push an item. Returns `true` if the oldest item had to be dropped.
    pub fn push(&self, item: T) -> bool {
        self.pushed.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut dropped = false;
        while guard.items.len() >= self.capacity {
            guard.items.pop_front();
            self.dropped.fetch_add(1, Ordering::Relaxed);
            dropped = true;
        }
        guard.items.push_back(item);
        dropped
    }

    /// Replace the queue with a single latest item, dropping everything else.
    pub fn replace_with_latest(&self, item: T) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let removed = guard.items.len();
        guard.items.clear();
        if removed > 0 {
            self.dropped.fetch_add(removed as u64, Ordering::Relaxed);
        }
        guard.items.push_back(item);
        self.pushed.fetch_add(1, Ordering::Relaxed);
    }

    pub fn pop(&self) -> Option<T> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.items.pop_front()
    }

    pub fn pop_latest(&self) -> Option<T> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let last = guard.items.pop_back();
        let removed = guard.items.len();
        guard.items.clear();
        if removed > 0 {
            self.dropped.fetch_add(removed as u64, Ordering::Relaxed);
        }
        last
    }

    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn dropped_total(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn pushed_total(&self) -> u64 {
        self.pushed.load(Ordering::Relaxed)
    }
}

/// Single-slot latest-value cell (coalescing), built on `tokio::sync::watch`.
#[derive(Clone)]
pub struct LatestValue<T: Clone + Send + Sync + 'static> {
    tx: Arc<watch::Sender<Option<T>>>,
}

impl<T: Clone + Send + Sync + 'static> LatestValue<T> {
    pub fn new() -> Self {
        let (tx, _) = watch::channel(None);
        Self { tx: Arc::new(tx) }
    }

    pub fn set(&self, value: T) {
        self.tx.send_replace(Some(value));
    }

    pub fn get(&self) -> Option<T> {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<T>> {
        self.tx.subscribe()
    }
}

impl<T: Clone + Send + Sync + 'static> Default for LatestValue<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::CompanionEvent;

    #[test]
    fn event_bus_publishes_in_order_with_increasing_sequence() {
        let bus = EventBus::new(32);
        let mut rx = bus.subscribe();
        let a = bus.publish(CompanionEvent::Notice {
            level: "info".into(),
            message: "a".into(),
        });
        let b = bus.publish(CompanionEvent::Notice {
            level: "info".into(),
            message: "b".into(),
        });
        assert_eq!(a.seq, 1);
        assert_eq!(b.seq, 2);
        assert_eq!(rx.try_recv().unwrap().seq, 1);
        assert_eq!(rx.try_recv().unwrap().seq, 2);
    }

    #[test]
    fn event_bus_publish_without_subscribers_does_not_fail() {
        let bus = EventBus::new(16);
        let env = bus.publish(CompanionEvent::Notice {
            level: "info".into(),
            message: "x".into(),
        });
        assert_eq!(env.seq, 1);
        assert_eq!(bus.subscriber_count(), 0);
    }

    #[test]
    fn slow_subscriber_lags_instead_of_blocking() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe();
        for i in 0..64 {
            bus.publish(CompanionEvent::Notice {
                level: "info".into(),
                message: format!("{i}"),
            });
        }
        match rx.try_recv() {
            Err(broadcast::error::TryRecvError::Lagged(n)) => assert!(n > 0),
            other => panic!("expected lagged, got {other:?}"),
        }
    }

    #[test]
    fn drop_oldest_queue_keeps_latest_items() {
        let q = DropOldestQueue::new(3);
        for i in 0..5 {
            q.push(i);
        }
        assert_eq!(q.len(), 3);
        assert_eq!(q.dropped_total(), 2);
        assert_eq!(q.pop(), Some(2));
        assert_eq!(q.pop(), Some(3));
        assert_eq!(q.pop(), Some(4));
        assert!(q.is_empty());
    }

    #[test]
    fn push_reports_when_an_item_was_evicted() {
        let q = DropOldestQueue::new(1);
        assert!(!q.push("a"));
        assert!(q.push("b"));
        assert_eq!(q.pop_latest(), Some("b"));
    }

    #[test]
    fn replace_with_latest_discards_backlog() {
        let q = DropOldestQueue::new(8);
        for i in 0..6 {
            q.push(i);
        }
        q.replace_with_latest(99);
        assert_eq!(q.len(), 1);
        assert_eq!(q.dropped_total(), 6);
        assert_eq!(q.pop(), Some(99));
    }

    #[test]
    fn latest_value_returns_most_recent() {
        let latest = LatestValue::new();
        assert_eq!(latest.get(), None);
        latest.set(1);
        latest.set(2);
        assert_eq!(latest.get(), Some(2));
        let rx = latest.subscribe();
        assert_eq!(*rx.borrow(), Some(2));
    }
}
