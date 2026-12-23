//! Turns in progress. Each runs in its own task and records its events, so a client can leave,
//! come back, and pick up where it was, or stop the turn from another request.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{stream, Stream, StreamExt};
use harness_core::{EngineError, HarnessEngine, SessionGuard, TurnOutcome};
use harness_proto::TurnStreamEvent;
use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;

/// How long a finished turn can still be replayed to a client that lost its connection.
const REPLAY_WINDOW: Duration = Duration::from_secs(60);

/// How a turn ended. `None` means it was stopped.
pub type TurnEnd = Option<Result<TurnOutcome, EngineError>>;

/// The latest turn of each session, while it runs and for [`REPLAY_WINDOW`] after.
#[derive(Default)]
pub struct LiveTurns(Mutex<HashMap<String, LiveTurn>>);

#[derive(Clone)]
pub struct LiveTurn {
    id: String,
    /// Length of the session's stored log when the turn started.
    events_before: u64,
    /// Everything emitted so far. The sender belongs to the turn's task, so a closed channel
    /// means the turn is over, even if it panicked.
    events: watch::Receiver<Vec<TurnStreamEvent>>,
    /// Takes the name of whoever stops the turn.
    stop: mpsc::UnboundedSender<&'static str>,
}

impl LiveTurns {
    /// Runs a turn of the session that `claim` holds, in the background.
    pub fn start<F, Fut>(
        self: &Arc<Self>,
        engine: Arc<HarnessEngine>,
        claim: SessionGuard,
        events_before: u64,
        run: F,
    ) -> (LiveTurn, oneshot::Receiver<TurnEnd>)
    where
        F: FnOnce(SessionGuard, mpsc::UnboundedSender<TurnStreamEvent>) -> Fut,
        Fut: Future<Output = Result<TurnOutcome, EngineError>> + Send + 'static,
    {
        let (log, events) = watch::channel(Vec::new());
        let (end_tx, end_rx) = oneshot::channel();
        let (stop, mut stopped) = mpsc::unbounded_channel();
        let turn = LiveTurn {
            id: Uuid::new_v4().simple().to_string(),
            events_before,
            events,
            stop,
        };
        let session_id = claim.session_id().to_string();
        self.lock().insert(session_id.clone(), turn.clone());

        let (tx, mut rx) = mpsc::unbounded_channel();
        let run = run(claim.clone(), tx);
        let (turns, id) = (self.clone(), turn.id.clone());
        tokio::spawn(async move {
            // Dropping the turn kills the command it is running.
            let run = async move {
                tokio::select! {
                    biased;
                    Some(by) = stopped.recv() => Err(by),
                    end = run => Ok(end),
                }
            };
            let record = async {
                while let Some(event) = rx.recv().await {
                    log.send_modify(|events| events.push(event));
                }
            };
            let (end, ()) = tokio::join!(run, record);
            let last = match &end {
                Err(by) => {
                    if let Err(err) = engine.record_stop(&claim, by).await {
                        tracing::error!(%session_id, %err, "failed to log a stopped turn");
                    }
                    Some(TurnStreamEvent::TurnCancelled {
                        session_id: session_id.clone(),
                    })
                }
                Ok(Err(err)) => Some(TurnStreamEvent::Error {
                    message: err.to_string(),
                }),
                Ok(Ok(_)) => None,
            };
            drop(claim);
            if let Some(event) = last {
                log.send_modify(|events| events.push(event));
            }
            drop(log);
            let _ = end_tx.send(end.ok());

            tokio::time::sleep(REPLAY_WINDOW).await;
            let mut turns = turns.lock();
            if turns.get(&session_id).is_some_and(|turn| turn.id == id) {
                turns.remove(&session_id);
            }
        });
        (turn, end_rx)
    }

    pub fn get(&self, session_id: &str) -> Option<LiveTurn> {
        self.lock().get(session_id).cloned()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, LiveTurn>> {
        self.0.lock().expect("live turns lock poisoned")
    }
}

impl LiveTurn {
    pub fn is_over(&self) -> bool {
        self.events.has_changed().is_err()
    }

    pub fn stop(&self, by: &'static str) {
        let _ = self.stop.send(by);
    }

    /// Stops the turn and waits for it to end. False if it ended by itself first.
    pub async fn stop_and_wait(mut self, by: &'static str) -> bool {
        self.stop(by);
        while self.events.changed().await.is_ok() {}
        let events = self.events.borrow();
        matches!(events.last(), Some(TurnStreamEvent::TurnCancelled { .. }))
    }

    /// The turn from its first event, for the request that started it.
    pub fn sse(self) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
        self.sse_from(0, None)
    }

    /// The turn for a client that reconnects, or `None` if there is nothing left to send.
    ///
    /// `last_event_id` continues after that event. Without it, a turn that is still running is
    /// replayed from the start, after an `attached` event that says where it began in the log.
    pub fn resume(
        self,
        last_event_id: Option<&str>,
    ) -> Option<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
        let seen = last_event_id
            .and_then(|id| id.split_once(':'))
            .filter(|(turn, _)| *turn == self.id)
            .and_then(|(_, index)| index.parse::<usize>().ok());
        let next = seen.map_or(0, |index| index.saturating_add(1));
        // Checked first: a turn that is over has all of its events.
        let over = self.is_over();
        if over && (seen.is_none() || next >= self.events.borrow().len()) {
            return None;
        }
        let attached = seen.is_none().then(|| {
            let data = json!({ "events_before": self.events_before });
            Event::default().event("attached").data(data.to_string())
        });
        Some(self.sse_from(next, attached))
    }

    fn sse_from(
        self,
        next: usize,
        first: Option<Event>,
    ) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
        let id = self.id;
        let events = stream::unfold((self.events, next), move |(mut events, next)| {
            let id = format!("{id}:{next}");
            async move {
                let event = events
                    .wait_for(|events| events.len() > next)
                    .await
                    .ok()?
                    .get(next)
                    .cloned()?;
                let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".into());
                Some((Event::default().id(id).data(data), (events, next + 1)))
            }
        });
        Sse::new(stream::iter(first).chain(events).map(Ok)).keep_alive(KeepAlive::default())
    }
}

/// Stops the turn when dropped, for requests whose client is the only one waiting for it.
pub struct StopOnDrop(pub LiveTurn);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop("client disconnected");
    }
}
