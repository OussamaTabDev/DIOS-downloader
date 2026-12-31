use super::Shared;
use crate::state::Push;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::wrappers::ReceiverStream;

/// One live connection: pushes what changed, as soon as it changes.
pub(super) async fn events(
    State(app): State<Shared>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    // a window of its own listens only for its look and for the order to close
    let lite = q.contains_key("lite");
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(64);
    let mut bus = app.bus.subscribe();
    let waiting: Vec<Push> = if lite {
        Vec::new()
    } else {
        std::mem::take(&mut *app.pending.lock().unwrap_or_else(|e| e.into_inner()))
    };
    tokio::spawn(async move {
        for p in waiting {
            let e = match p {
                Push::Open(u) => Event::default().event("batiie-open").data(u),
                Push::Alert(t) => Event::default().event("batiie-alert").data(t),
                Push::Toast(t) => Event::default().event("batiie-toast").data(t),
                Push::Close(i) => Event::default().event("batiie-close").data(i),
            };
            if tx.send(Ok(e)).await.is_err() {
                return;
            }
        }
        let mut cache = super::page::Cache::default();
        loop {
            let mut event: Option<Event> = None;
            // quick while things change, relaxed when nothing does (a click wakes it at once)
            let delay = if cache.quiet >= 6 { Duration::from_millis(1000) } else { Duration::from_millis(250) };
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = app.wake.notified() => {}
                p = bus.recv() => {
                    match p {
                        Ok(Push::Open(_) | Push::Alert(_) | Push::Toast(_)) if lite => continue,
                        Ok(Push::Open(u)) => event = Some(Event::default().event("batiie-open").data(u)),
                        Ok(Push::Alert(t)) => event = Some(Event::default().event("batiie-alert").data(t)),
                        Ok(Push::Toast(t)) => event = Some(Event::default().event("batiie-toast").data(t)),
                        Ok(Push::Close(i)) => event = Some(Event::default().event("batiie-close").data(i)),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(_) => break,
                    }
                }
                _ = tx.closed() => break,
            }
            if let Some(e) = event {
                if tx.send(Ok(e)).await.is_err() {
                    break;
                }
                continue;
            }
            let html = if lite { super::page::diff_lite(&app, &mut cache) } else { super::page::diff(&app, &mut cache) };
            if !html.is_empty() && tx.send(Ok(Event::default().event("ui").data(html))).await.is_err() {
                break;
            }
        }
    });
    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
