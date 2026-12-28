//! Hands out the page and opens the connection that everything else goes through.
//!
//! The page itself is public, it is part of every copy of SLV. So whoever asks may have it.

use crate::page;
use crate::session;
use crate::shared::Shared;
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    CONNECTION, CONTENT_ENCODING, CONTENT_TYPE, HOST, HeaderName, ORIGIN, SEC_WEBSOCKET_ACCEPT,
    SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE,
};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

/// Where the page opens its connection.
const SESSION_PATH: &str = "/session";
/// A browser needs a few. Others on this computer must not be able to use up all files.
const MAX_CONNECTIONS: usize = 64;
const IDLE: Duration = Duration::from_secs(30);

/// Nothing runs in the page except its own code, nothing leaves it except to SLV, and no other page
/// can show it. Text never turns into markup by accident, because browsers that know Trusted Types
/// refuse that.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
     img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; \
     frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types slv";

const HEADERS: [(&str, &str); 9] = [
    ("content-security-policy", POLICY),
    ("cache-control", "no-store"),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-embedder-policy", "require-corp"),
    ("cross-origin-resource-policy", "same-origin"),
    (
        "permissions-policy",
        "camera=(), geolocation=(), microphone=(), payment=(), usb=(), clipboard-read=()",
    ),
];

type Answer = Response<Full<Bytes>>;

/// Takes the wanted port, or else a new one every time. Nobody but this computer can connect to it.
///
/// Browsers keep things for every address and port, also programs that answer in place of the
/// server (service workers). With a port that is known, whoever uses it before SLV does could leave
/// one behind that gets between the page and SLV.
pub fn listen(wanted: Option<u16>) -> Result<std::net::TcpListener, String> {
    let bind = |port: u16| std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let listener = match wanted {
        Some(port) => bind(port).map_err(|error| format!("port {port} can't be used: {error}"))?,
        None => (0..50)
            .find_map(|_| bind(any_port()).ok())
            .map_or_else(|| bind(0), Ok)
            .map_err(|error| format!("there is no free port: {error}"))?,
    };
    let result = listener.set_nonblocking(true);
    result.map_err(|error| error.to_string())?;
    Ok(listener)
}

/// One of those that belong to nobody
fn any_port() -> u16 {
    let mut bytes = [0; 2];
    getrandom::fill(&mut bytes).expect("random numbers");
    0xC000 | u16::from_ne_bytes(bytes)
}

pub async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let Ok((stream, client)) = listener.accept().await else {
            // Too many open files, for example. That passes.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Ok(place) = Arc::clone(&places).try_acquire_owned() else {
            continue;
        };
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            let _place = place;
            let _ = answer_all(stream, client, shared).await;
        });
    }
}

async fn answer_all(
    stream: TcpStream,
    client: SocketAddr,
    shared: Arc<Shared>,
) -> Result<(), hyper::Error> {
    let _ = stream.set_nodelay(true);
    let service = service_fn(move |request| {
        let answer = answer(request, client, &shared);
        async move { Ok::<_, Infallible>(answer) }
    });
    http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(IDLE)
        // Cookies don't belong to a port. Those of all other programs on this computer come along.
        .max_buf_size(128 * 1024)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await
}

fn answer(mut request: Request<Incoming>, client: SocketAddr, shared: &Arc<Shared>) -> Answer {
    // With a name of its own that leads to this computer, another website could get around the
    // rule that it can't read anything here.
    if !is_this_computer(text(request.headers(), &HOST)) {
        return plain(
            StatusCode::MISDIRECTED_REQUEST,
            "This address doesn't belong to SLV.",
        );
    }
    if request.uri().path() == SESSION_PATH {
        return match accept_key(&request) {
            Ok(key) => {
                let upgrade = hyper::upgrade::on(&mut request);
                let shared = Arc::clone(shared);
                tokio::spawn(async move {
                    if let Ok(stream) = upgrade.await {
                        let settings = Some(session::limits());
                        let stream = TokioIo::new(stream);
                        let socket =
                            WebSocketStream::from_raw_socket(stream, Role::Server, settings).await;
                        session::run(shared, socket, client).await;
                    }
                });
                with_headers(Response::builder())
                    .status(StatusCode::SWITCHING_PROTOCOLS)
                    .header(CONNECTION, "Upgrade")
                    .header(UPGRADE, "websocket")
                    .header(SEC_WEBSOCKET_ACCEPT, key)
                    .body(Full::default())
                    .expect("a valid response")
            }
            Err(answer) => answer,
        };
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return plain(
            StatusCode::METHOD_NOT_ALLOWED,
            "SLV only hands out files here.",
        );
    }
    match page::find(request.uri().path()) {
        Some(file) => with_headers(Response::builder())
            .header(CONTENT_TYPE, file.kind)
            .header(CONTENT_ENCODING, "gzip")
            .body(Full::new(Bytes::from_static(file.content)))
            .expect("a valid response"),
        None => plain(StatusCode::NOT_FOUND, "There is nothing here."),
    }
}

fn with_headers(builder: hyper::http::response::Builder) -> hyper::http::response::Builder {
    let add = |builder: hyper::http::response::Builder, (name, value)| builder.header(name, value);
    HEADERS.into_iter().fold(builder, add)
}

fn plain(status: StatusCode, text: &'static str) -> Answer {
    with_headers(Response::builder())
        .status(status)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from_static(text.as_bytes())))
        .expect("a valid response")
}

fn text<'a>(headers: &'a HeaderMap, name: &HeaderName) -> &'a str {
    let value = headers.get(name).and_then(|value| value.to_str().ok());
    value.unwrap_or_default()
}

/// The port may be another one, because somebody can forward it, for example with SSH.
fn is_this_computer(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.parse::<u16>().is_ok() => name,
        _ => host,
    };
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

/// Checks that the page of SLV asks for the connection, and no other one. Browsers don't let pages
/// choose what they say about themselves here.
fn accept_key(request: &Request<Incoming>) -> Result<String, Answer> {
    let headers = request.headers();
    let get = |name: HeaderName| text(headers, &name);
    let has = |name: HeaderName, word: &str| {
        let mut words = get(name).split(',');
        words.any(|part| part.trim().eq_ignore_ascii_case(word))
    };
    if get(ORIGIN) != format!("http://{}", get(HOST)) {
        return Err(plain(
            StatusCode::FORBIDDEN,
            "Only the page of SLV can connect.",
        ));
    }
    let site = get(HeaderName::from_static("sec-fetch-site"));
    if !matches!(site, "" | "same-origin") {
        return Err(plain(
            StatusCode::FORBIDDEN,
            "Only the page of SLV can connect.",
        ));
    }
    let is_complete = request.method() == Method::GET
        && has(CONNECTION, "upgrade")
        && has(UPGRADE, "websocket")
        && get(SEC_WEBSOCKET_VERSION) == "13"
        && !get(SEC_WEBSOCKET_KEY).is_empty();
    match is_complete {
        true => Ok(derive_accept_key(get(SEC_WEBSOCKET_KEY).as_bytes())),
        false => Err(plain(
            StatusCode::UPGRADE_REQUIRED,
            "This is for a WebSocket.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_of_this_computer_are_accepted() {
        for host in [
            "127.0.0.1:47474",
            "localhost:8080",
            "[::1]:47474",
            "127.0.0.1",
            "localhost",
        ] {
            assert!(is_this_computer(host), "{host}");
        }
        for host in [
            "",
            "evil.example",
            "evil.example:47474",
            "127.0.0.1.evil.example:47474",
            "localhost.evil.example",
            "127.0.0.1:47474.evil.example",
            "evil.example:80:47474",
            "0.0.0.0:47474",
            "192.168.1.5:47474",
            "user@127.0.0.1:47474",
        ] {
            assert!(!is_this_computer(host), "{host}");
        }
    }

    #[test]
    fn it_only_listens_on_this_computer_and_finds_a_free_port() {
        let first = listen(None).unwrap().local_addr().unwrap();
        assert!(first.ip().is_loopback());
        let [one, two] = [listen(None).unwrap(), listen(None).unwrap()];
        assert_ne!(one.local_addr().unwrap(), two.local_addr().unwrap());
        let ports: std::collections::BTreeSet<u16> = (0..64).map(|_| any_port()).collect();
        assert!(
            ports.len() > 55 && ports.iter().all(|port| *port >= 49152),
            "{ports:?}"
        );
        let taken = one.local_addr().unwrap().port();
        let error = listen(Some(taken)).unwrap_err();
        assert!(
            error.starts_with(&format!("port {taken} can't be used")),
            "{error}"
        );
    }
}
