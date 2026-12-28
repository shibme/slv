//! The life of a connection: the key of the link, the user who lets the page in, and then questions
//! and answers until one of the two sides ends it.

use crate::api;
use crate::channel::{Channel, MAX_FRAME};
use crate::peer::{self, Owner, Peer};
use crate::shared::{End, Entered, Shared};
use crate::terminal::{Message as ToTerminal, Visitor};
use futures_util::{SinkExt, StreamExt};
use hyper::body::Bytes;
use serde_json::json;
use slv_core::config;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, interval, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};

/// A browser has it ready at once.
const FIRST_MESSAGE: Duration = Duration::from_secs(10);
const LOOKUP: Duration = Duration::from_secs(4);
const TICK: Duration = Duration::from_secs(1);
/// How many answers may wait for a page that doesn't read them.
const MAX_WAITING: usize = 256;

pub fn limits() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME))
}

pub async fn run<S>(shared: Arc<Shared>, mut socket: WebSocketStream<S>, client: SocketAddr)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let reason = match enter(&shared, &mut socket).await {
        Ok(entered) => {
            let number = entered.number;
            let reason = talk(&shared, &mut socket, client, entered).await;
            shared.leave(number);
            shared.terminal.tell(ToTerminal::Ended(reason));
            reason
        }
        Err(reason) => reason,
    };
    let frame = CloseFrame {
        code: reason.code().into(),
        reason: "".into(),
    };
    let farewell = async {
        let _ = socket.close(Some(frame)).await;
        // The page answers. If SLV hangs up before that, the reason can get lost on the way.
        while let Some(Ok(_)) = socket.next().await {}
    };
    let _ = timeout(TICK, farewell).await;
}

/// Reads the first message. Whoever has no key, or an old one, gets no answer and no attention.
async fn enter<S>(shared: &Shared, socket: &mut WebSocketStream<S>) -> Result<Entered, End>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Ok(Some(Ok(Message::Binary(first)))) = timeout(FIRST_MESSAGE, socket.next()).await else {
        return Err(End::Unreadable);
    };
    // Before the user has agreed, the page only gets to know what everybody can see.
    let greeting = json!({ "version": config::VERSION }).to_string();
    shared.let_in(&first, greeting.as_bytes())
}

async fn talk<S>(
    shared: &Arc<Shared>,
    socket: &mut WebSocketStream<S>,
    client: SocketAddr,
    entered: Entered,
) -> End
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Entered {
        accepted,
        mut ended,
        ..
    } = entered;
    let mut channel = accepted.channel;
    if socket.send(binary(accepted.answer)).await.is_err() {
        return End::Gone;
    }
    let server = SocketAddr::from((Ipv4Addr::LOCALHOST, shared.port));
    let lookup = tokio::task::spawn_blocking(move || peer::find(client, server));
    let peer = timeout(LOOKUP, lookup).await.ok().and_then(Result::ok);
    let peer = peer.unwrap_or(Peer::UNKNOWN);
    if peer.owner == Owner::Somebody {
        return End::Stranger;
    }
    let visitor = Visitor {
        session_id: accepted.session_id,
        peer,
        from: client,
    };
    let (answer, agreed) = oneshot::channel();
    shared.terminal.tell(ToTerminal::Visitor(visitor, answer));
    tokio::select! {
        agreed = agreed => if agreed != Ok(true) {
            return End::Declined;
        },
        // The page waits as well. Whatever arrives now, it isn't what it should be.
        message = socket.next() => return match message {
            Some(Ok(Message::Close(_)) | Err(_)) | None => End::Gone,
            _ => End::Unreadable,
        },
        reason = reason_of(&mut ended) => return reason,
    }
    shared.touch();
    converse(shared, socket, &mut channel, &mut ended).await
}

/// Waits until somebody else ends the connection.
async fn reason_of(ended: &mut watch::Receiver<Option<End>>) -> End {
    match ended.wait_for(Option::is_some).await {
        Ok(reason) => reason.expect("a reason"),
        Err(_) => End::Quit,
    }
}

fn binary(frame: Vec<u8>) -> Message {
    Message::Binary(Bytes::from(frame))
}

async fn converse<S>(
    shared: &Arc<Shared>,
    socket: &mut WebSocketStream<S>,
    channel: &mut Channel,
    ended: &mut watch::Receiver<Option<End>>,
) -> End
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (sender, mut messages) = mpsc::channel::<Vec<u8>>(MAX_WAITING);
    let watcher = api::watch::Watcher::start(Arc::clone(shared), sender.clone());
    let _ = sender.try_send(json!({ "event": "welcome" }).to_string().into_bytes());
    let mut clock = interval(TICK);
    let mut last_warning = Instant::now();
    let end = loop {
        tokio::select! {
            message = socket.next() => match message {
                Some(Ok(Message::Binary(frame))) => match channel.open(&frame) {
                    Ok(None) => {}
                    Ok(Some(request)) => answer(shared, request, sender.clone()),
                    Err(_) => break End::Unreadable,
                },
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_)) | Err(_)) | None => break End::Gone,
                Some(Ok(_)) => break End::Unreadable,
            },
            Some(message) = messages.recv() => {
                let mut is_sent = true;
                for frame in channel.seal(&message) {
                    is_sent = is_sent && socket.send(binary(frame)).await.is_ok();
                }
                if !is_sent {
                    break End::Gone;
                }
            }
            reason = reason_of(ended) => break reason,
            _ = clock.tick() => {
                if shared.is_idle() {
                    break End::Idle;
                }
                // Two clocks never agree, so the page gets to know how much time is left.
                if last_warning.elapsed() >= Duration::from_secs(20) {
                    last_warning = Instant::now();
                    let event = json!({ "event": "time", "left": shared.time_left().as_secs() });
                    let _ = sender.try_send(event.to_string().into_bytes());
                }
            }
        }
    };
    watcher.stop();
    // Nobody waits for an answer any more.
    shared.terminal.tell(ToTerminal::Withdraw);
    end
}

/// Actions can take long, for example if they ask a server. Others don't wait for them.
fn answer(shared: &Arc<Shared>, request: Vec<u8>, sender: mpsc::Sender<Vec<u8>>) {
    let shared = Arc::clone(shared);
    tokio::task::spawn_blocking(move || {
        for message in api::answer(&shared, &request) {
            let _ = sender.blocking_send(message);
        }
    });
}
