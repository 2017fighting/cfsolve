//! Admission: a bounded queue, a slot per running solve, and one solve at a time per proxy.
//!
//! The lock order is fixed: the proxy key first, then the slot. The other way round, four
//! requests waiting on one busy proxy would hold all four slots while nothing runs, and the
//! memory those slots stand for would idle.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::{AcquireError, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

/// The queue position at joining, and the measured wait for the slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waited {
    /// Zero when the slot came without waiting.
    pub position: usize,
    pub ms: u64,
}

/// Why a request was not admitted. None of these started a solve.
#[derive(Debug, PartialEq, Eq)]
pub enum Reject {
    /// The queue is full: `429 queue_full`.
    QueueFull,
    /// The wait for a slot exceeded the budget: `503 queue_timeout`.
    QueueTimeout { waited_ms: u64 },
    /// The server is shutting down and admits nothing more: `503 shutting_down`.
    ShuttingDown,
}

/// One lock per serial key. The table holds weak references, so a key's lock lives only while
/// a request holds or waits for it; dead entries are swept when a lookup misses.
#[derive(Default)]
struct Keys {
    locks: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
}

impl Keys {
    fn lock(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().expect("the proxy-key table");
        if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
            return lock;
        }
        // A key whose lock is gone will not come back by itself.
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(key.to_owned(), Arc::downgrade(&lock));
        lock
    }

    #[cfg(test)]
    fn entries(&self) -> usize {
        self.locks.lock().expect("the proxy-key table").len()
    }
}

/// The slot's share of the gate's `inflight` count, released with the permit.
#[derive(Debug)]
struct Held(Arc<AtomicUsize>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Holds the slot to run and, ahead of it, the lock of the proxy the solve uses. Both last
/// until the solve, with any retry, is over; dropping this releases them.
#[derive(Debug)]
pub struct Admission {
    // Never read, dropped at the end: that is their whole job.
    #[allow(dead_code)]
    proxy: OwnedMutexGuard<()>,
    #[allow(dead_code)]
    slot: OwnedSemaphorePermit,
    #[allow(dead_code)]
    held: Held,
    waited: Waited,
}

impl Admission {
    /// The queue position at joining and the measured wait for the slot.
    #[must_use]
    pub fn waited(&self) -> Waited {
        self.waited
    }
}

/// The queue and the slots. Shared through an `Arc`.
pub struct Gate {
    slots: Arc<Semaphore>,
    max: usize,
    /// Solves holding a slot.
    held: Arc<AtomicUsize>,
    /// Requests that have joined and not yet got a slot. Checked before the semaphore so a
    /// full queue is refused at once.
    queued: AtomicUsize,
    depth: usize,
    pub queue_wait: Duration,
    keys: Keys,
}

impl Gate {
    /// A gate admitting `concurrency` solves at once and up to `depth` waiters, each giving
    /// up after `queue_wait`.
    #[must_use]
    pub fn new(concurrency: usize, depth: usize, queue_wait: Duration) -> Self {
        let max = concurrency.max(1);
        Self {
            slots: Arc::new(Semaphore::new(max)),
            max,
            held: Arc::new(AtomicUsize::new(0)),
            queued: AtomicUsize::new(0),
            depth,
            queue_wait,
            keys: Keys::default(),
        }
    }

    /// Requests waiting for a slot, not counting those solving.
    #[must_use]
    pub fn queue_depth(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    /// Requests holding a slot and solving.
    #[must_use]
    pub fn inflight(&self) -> usize {
        self.held.load(Ordering::SeqCst)
    }

    /// Joins the queue for a slot to solve through `key`. Waits for the key's lock first, then
    /// for a slot, both within `queue_wait`. The returned admission holds both until dropped.
    ///
    /// # Errors
    ///
    /// [`Reject::QueueFull`] when the queue is full, [`Reject::QueueTimeout`] when the wait ran
    /// out, and [`Reject::ShuttingDown`] once the slots are closed.
    pub async fn acquire(&self, key: &str) -> Result<Admission, Reject> {
        if self.queued.fetch_add(1, Ordering::SeqCst) >= self.depth {
            self.queued.fetch_sub(1, Ordering::SeqCst);
            return Err(Reject::QueueFull);
        }
        // Tokio's clock, which the paused tests advance.
        let started = tokio::time::Instant::now();
        // The position is fixed at joining; later arrivals do not move it.
        let position = self.queued.load(Ordering::SeqCst) - 1;
        let admitted = tokio::time::timeout(self.queue_wait, async {
            // (1) The proxy key, so requests for one proxy queue behind each other.
            let proxy = self.keys.lock(key).lock_owned().await;
            // (2) Then the slot, which no waiter for a busy proxy holds meanwhile.
            let slot = Arc::clone(&self.slots)
                .acquire_owned()
                .await
                .map_err(|_: AcquireError| Reject::ShuttingDown)?;
            self.held.fetch_add(1, Ordering::SeqCst);
            Ok((proxy, slot, Held(Arc::clone(&self.held))))
        })
        .await;
        self.queued.fetch_sub(1, Ordering::SeqCst);
        let (proxy, slot, held) = match admitted {
            Ok(Ok(admission)) => admission,
            Ok(Err(reject)) => return Err(reject),
            Err(_) => {
                // The timeout fires when the budget is spent; the semaphore's closed error can
                // land first if both happen at once, and the queue is the caller's concern.
                return Err(Reject::QueueTimeout {
                    waited_ms: started.elapsed().as_millis() as u64,
                });
            }
        };
        Ok(Admission {
            proxy,
            slot,
            held,
            waited: Waited {
                position,
                ms: started.elapsed().as_millis() as u64,
            },
        })
    }

    /// Stops admitting: waits in progress end with [`Reject::ShuttingDown`]. Solves holding a
    /// slot run on.
    pub fn close(&self) {
        self.slots.close();
    }

    /// The most solves that run at once.
    #[must_use]
    pub fn concurrency(&self) -> usize {
        self.max
    }

    #[cfg(test)]
    fn key_entries(&self) -> usize {
        self.keys.entries()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(concurrency: usize, depth: usize) -> Arc<Gate> {
        Arc::new(Gate::new(concurrency, depth, Duration::from_secs(30)))
    }

    /// Lets spawned tasks run until `condition` holds, giving up after many turns.
    async fn settle(mut condition: impl FnMut() -> bool) {
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
            if condition() {
                return;
            }
        }
        panic!("spawned requests did not make progress");
    }

    /// The refusal of an admission, or a panic naming the unexpected success.
    async fn rejection(admission: Result<Admission, Reject>) -> Reject {
        match admission {
            Err(reject) => reject,
            Ok(_) => panic!("the request was admitted"),
        }
    }

    /// Different proxies run at once; the same proxy runs one at a time.
    #[tokio::test]
    async fn same_proxy_solves_one_at_a_time() {
        let gate = gate(3, 32);
        let first = gate.acquire("http://a:1").await.unwrap();
        assert_eq!(first.waited().position, 0);
        // Another proxy is admitted while the first holds its lock.
        let other = gate.acquire("http://b:1").await.unwrap();
        assert_eq!(gate.inflight(), 2);
        // The same proxy waits for the lock, holding no slot meanwhile.
        let waiter = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("http://a:1").await })
        };
        settle(|| gate.queue_depth() == 1).await;
        assert!(
            !waiter.is_finished(),
            "the same proxy must wait for the lock"
        );
        assert_eq!(gate.inflight(), 2, "a waiter holds no slot");
        drop(first);
        let second = waiter.await.unwrap().unwrap();
        assert_eq!(
            gate.inflight(),
            2,
            "the other proxy and the second solve on the first"
        );
        assert_eq!(second.waited().position, 0);
        drop((second, other));
        assert_eq!(gate.inflight(), 0);
    }

    /// The lock comes before the slot: with one slot held by a solve on proxy A, a request
    /// for A waits for A's lock and holds nothing; a request for B that joins later still has
    /// the slot to itself as soon as the solve ends.
    #[tokio::test]
    async fn a_waiter_for_a_busy_proxy_holds_no_slot() {
        let gate = gate(1, 32);
        let running = gate.acquire("socks5://busy:1").await.unwrap();
        let waiting = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("socks5://busy:1").await })
        };
        settle(|| gate.queue_depth() == 1).await;
        assert_eq!(
            gate.inflight(),
            1,
            "the waiter holds no slot while the proxy is busy"
        );
        let other = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("direct").await })
        };
        settle(|| gate.queue_depth() == 2).await;
        assert_eq!(
            gate.inflight(),
            1,
            "one slot, held by the running solve alone"
        );
        drop(running);
        // Whichever request the slot goes to, it is the only one solving until it releases,
        // and the other then holds it in turn: the waiter for the busy proxy never held a slot
        // while it waited for the proxy. Admissions are passed out one at a time through a
        // channel, so each is dropped before the next is awaited.
        let (done, mut finished) = tokio::sync::mpsc::channel(2);
        let also = done.clone();
        let last = done;
        tokio::spawn(async move { also.send(waiting.await).await.unwrap() });
        tokio::spawn(async move { last.send(other.await).await.unwrap() });
        let first = tokio::time::timeout(Duration::from_secs(5), finished.recv())
            .await
            .expect("one of the two is admitted at once")
            .unwrap()
            .unwrap();
        assert_eq!(gate.inflight(), 1, "one slot, one solving request");
        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(5), finished.recv())
            .await
            .expect("the other is admitted once the slot is released")
            .unwrap()
            .unwrap();
        assert_eq!(gate.inflight(), 1);
        drop(second);
        assert_eq!(gate.inflight(), 0);
    }

    /// A full queue refuses at once, and the refused request does not count as queued.
    #[tokio::test]
    async fn a_full_queue_is_refused_at_once() {
        let gate = gate(1, 2);
        let running = gate.acquire("direct").await.unwrap();
        // Spawned, so each joins the queue and waits rather than returning.
        let a = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move { gate.acquire("http://a:1").await }
        });
        let b = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move { gate.acquire("http://b:1").await }
        });
        settle(|| gate.queue_depth() == 2).await;
        assert_eq!(
            rejection(gate.acquire("http://c:1").await).await,
            Reject::QueueFull
        );
        assert_eq!(gate.queue_depth(), 2, "the refused request did not join");
        assert_eq!(gate.inflight(), 1);
        drop(running);
        // Admitted in turn: each task's result holds its admission until awaited and dropped.
        let a = a.await.unwrap().unwrap();
        assert_eq!(gate.inflight(), 1);
        assert_eq!(gate.queue_depth(), 1, "b still waits for a to release");
        drop(a);
        let b = b.await.unwrap().unwrap();
        assert_eq!(gate.inflight(), 1);
        drop(b);
        assert_eq!(gate.inflight(), 0);
    }

    /// Waiting past the budget gives up with the time spent.
    #[tokio::test(start_paused = true)]
    async fn waiting_past_the_budget_gives_up() {
        let gate = Arc::new(Gate::new(1, 32, Duration::from_secs(2)));
        let running = gate.acquire("direct").await.unwrap();
        let started = tokio::time::Instant::now();
        assert_eq!(
            rejection(gate.acquire("direct").await).await,
            Reject::QueueTimeout { waited_ms: 2_000 }
        );
        assert!(started.elapsed() >= Duration::from_secs(2));
        assert_eq!(gate.queue_depth(), 0);
        drop(running);
    }

    /// After the slots close, waiting and new requests end with `shutting_down`; a solve that
    /// holds a slot runs on to the end.
    #[tokio::test]
    async fn closing_ends_waits_without_stopping_solves() {
        let gate = gate(1, 32);
        let running = gate.acquire("direct").await.unwrap();
        let waiting = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("http://a:1").await })
        };
        settle(|| gate.queue_depth() == 1).await;
        gate.close();
        assert_eq!(
            rejection(waiting.await.unwrap()).await,
            Reject::ShuttingDown
        );
        assert_eq!(
            rejection(gate.acquire("http://b:1").await).await,
            Reject::ShuttingDown
        );
        assert_eq!(gate.inflight(), 1, "the running solve keeps its slot");
        drop(running);
        assert_eq!(gate.inflight(), 0);
    }

    /// Key locks do not leak: once no request uses a key, its entry goes at the next lookup.
    #[tokio::test]
    async fn key_locks_do_not_leak() {
        let gate = gate(4, 32);
        let admission = gate.acquire("http://a:1").await.unwrap();
        drop(admission);
        assert_eq!(gate.key_entries(), 1);
        let admission = gate.acquire("http://b:1").await.unwrap();
        // The dead entry for `a` was swept on the miss.
        assert_eq!(gate.key_entries(), 1);
        drop(admission);
    }

    /// The reported wait covers the whole time from joining to the slot, including the wait
    /// for the proxy lock.
    #[tokio::test]
    async fn the_reported_wait_covers_the_proxy_lock() {
        let gate = gate(2, 32);
        let first = gate.acquire("http://a:1").await.unwrap();
        let waiter = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("http://a:1").await })
        };
        settle(|| gate.queue_depth() == 1).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(first);
        let second = waiter.await.unwrap().unwrap();
        assert!(second.waited().ms >= 50, "waited {}", second.waited().ms);
    }
}
