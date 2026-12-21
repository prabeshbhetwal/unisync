//! Serialize desktop side effects without borrowing shared state during I/O.
//! Dropping a turn (including on error or unwind) starts the next operation.

use std::sync::{mpsc, Mutex};
use tokio::sync::{mpsc as async_mpsc, oneshot};

/// Preference transactions and watcher transitions run on blocking workers.
/// Only exchanging the predecessor's completion receiver needs a mutex.
#[derive(Default)]
pub(crate) struct WriteQueue {
    tail: Mutex<Option<mpsc::Receiver<()>>>,
}

impl WriteQueue {
    #[must_use = "keep the turn until the transaction finishes"]
    pub(crate) fn enter(&self) -> mpsc::Sender<()> {
        let (turn, finished) = mpsc::channel();
        let predecessor = crate::lock_unpoisoned(&self.tail).replace(finished);
        if let Some(previous) = predecessor {
            let _ = previous.recv();
        }
        turn
    }
}

type PasteTurn = oneshot::Sender<()>;
type Request = oneshot::Sender<PasteTurn>;

/// A clipboard transaction includes validation, the OS write, synthetic paste,
/// and registration of the cleanup deadline. A cancelled waiter must never
/// let the next operation overtake an in-flight transaction.
pub(crate) struct PasteQueue(async_mpsc::UnboundedSender<Request>);

impl PasteQueue {
    pub(crate) fn new() -> Self {
        let (requests, mut queue) = async_mpsc::unbounded_channel::<Request>();
        tauri::async_runtime::spawn(async move {
            while let Some(request) = queue.recv().await {
                let (turn, finished) = oneshot::channel();
                if request.send(turn).is_ok() {
                    let _ = finished.await;
                }
            }
        });
        Self(requests)
    }

    #[must_use = "keep the turn until the clipboard operation finishes"]
    pub(crate) async fn enter(&self) -> PasteTurn {
        let (request, granted) = oneshot::channel();
        self.0.send(request).expect("clipboard queue running");
        granted.await.expect("clipboard queue running")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelled_waiter_cannot_release_another_paste() {
        let queue = PasteQueue::new();
        let active = queue.enter().await;
        let (cancelled, receiver) = oneshot::channel();
        queue.0.send(cancelled).unwrap();
        drop(receiver);
        let (next, mut ready) = oneshot::channel();
        queue.0.send(next).unwrap();
        assert!(matches!(
            ready.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        drop(active);
        let _turn = tokio::time::timeout(std::time::Duration::from_secs(5), ready)
            .await
            .expect("queue stalled")
            .expect("next turn granted");
    }
}
