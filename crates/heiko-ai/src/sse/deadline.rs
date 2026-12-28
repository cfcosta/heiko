//! A caller can retain a stream between polls, including while it waits
//! for admission or credentials. On the absolute deadline, drive the
//! existing timeout path once and leave that batch for the reader. Never
//! pull ahead while the turn can make progress.

use std::{
    future::poll_fn,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use futures_util::{
    Stream,
    StreamExt,
    stream::{self, BoxStream, Peekable},
};
use tokio::{
    task::JoinHandle,
    time::{Instant, sleep_until},
};

use crate::event::AssistantEvent;

type Batch = Vec<AssistantEvent>;

struct State {
    batches: Peekable<BoxStream<'static, Batch>>,
    reader: Option<Waker>,
}

struct Watched {
    state: Arc<Mutex<State>>,
    alarm: JoinHandle<()>,
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.alarm.abort();
    }
}

impl Stream for Watched {
    type Item = Batch;

    fn poll_next(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Batch>> {
        let mut state = self.state.lock().expect("not poisoned");
        let next = state.batches.poll_next_unpin(cx);
        state.reader = next.is_pending().then(|| cx.waker().clone());
        if let Poll::Ready(batch) = &next
            && batch.as_ref().is_none_or(|events| {
                events
                    .last()
                    .and_then(AssistantEvent::terminal_usage)
                    .is_some()
            })
        {
            self.alarm.abort();
        }
        next
    }
}

pub(super) fn watch(
    batches: BoxStream<'static, Batch>,
    at: Instant,
) -> impl Stream<Item = Batch> {
    // Construct the task on first poll, inside the caller's runtime.
    stream::once(async move {
        let state = Arc::new(Mutex::new(State {
            batches: batches.peekable(),
            reader: None,
        }));
        let weak = Arc::downgrade(&state);
        let alarm = tokio::spawn(async move {
            sleep_until(at).await;
            let reader = poll_fn(|cx| {
                let Some(state) = weak.upgrade() else {
                    return Poll::Ready(None);
                };
                let mut state = state.lock().expect("not poisoned");
                // The caller may be between events of an earlier batch.
                // Peek only the next one. A completed turn stays complete.
                std::task::ready!(Pin::new(&mut state.batches).poll_peek(cx));
                Poll::Ready(state.reader.take())
            })
            .await;
            if let Some(reader) = reader {
                reader.wake();
            }
        });
        Watched { state, alarm }
    })
    .flatten()
}
