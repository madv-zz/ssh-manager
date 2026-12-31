//! What waits to be written to a session is bounded. A server that asks the
//! terminal question after question and reads no answers cannot fill the
//! memory with them.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::mpsc;

/// The most bytes kept waiting. What comes on top of it is dropped: nothing of
/// it could be delivered before what is already waiting.
const MAX: usize = 4 * 1024 * 1024;

/// The input of a session, held back to at most [`MAX`] bytes; one larger
/// piece, such as a long paste, passes when nothing else waits.
pub(crate) struct Backlog {
    pieces: mpsc::UnboundedReceiver<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
}

impl Backlog {
    pub(crate) fn new(mut input: mpsc::UnboundedReceiver<Vec<u8>>) -> Self {
        let (kept, pieces) = mpsc::unbounded_channel::<Vec<u8>>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&waiting);
        tokio::spawn(async move {
            while let Some(piece) = input.recv().await {
                let before = count.load(Ordering::Acquire);
                if before > 0 && before.saturating_add(piece.len()) > MAX {
                    continue;
                }
                count.fetch_add(piece.len(), Ordering::AcqRel);
                if kept.send(piece).is_err() {
                    break;
                }
            }
        });
        Self { pieces, waiting }
    }

    /// Cancel safe, as the receiver it takes the place of.
    pub(crate) async fn recv(&mut self) -> Option<Vec<u8>> {
        let piece = self.pieces.recv().await?;
        self.waiting.fetch_sub(piece.len(), Ordering::AcqRel);
        Some(piece)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(pieces: &[usize]) -> Vec<usize> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let (input, received) = mpsc::unbounded_channel();
            for &length in pieces {
                input.send(vec![0; length]).expect("send");
            }
            drop(input);
            let mut backlog = Backlog::new(received);
            // Nothing is taken while the pieces arrive.
            for _ in 0..pieces.len() + 2 {
                tokio::task::yield_now().await;
            }
            let mut kept = Vec::new();
            while let Some(piece) = backlog.recv().await {
                kept.push(piece.len());
            }
            kept
        })
    }

    #[test]
    fn what_waits_is_bounded() {
        assert_eq!(kept(&[MAX - 1, 1, 1, 2]), [MAX - 1, 1]);
        assert_eq!(kept(&[MAX + 1, 1]), [MAX + 1]);
    }
}
