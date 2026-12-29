//! The web servers of the operator. Every pod in the cluster can connect to them, so nobody may be
//! able to keep them busy or to fill their memory.

use crate::certs::Certificate;
use futures::future::BoxFuture;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CONNECTION, HeaderValue};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use std::collections::HashMap;
use std::convert::Infallible;
use std::io::ErrorKind;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

pub(crate) type Answer = Response<Full<Bytes>>;
pub(crate) type Handler =
    Arc<dyn Fn(Request<Incoming>) -> BoxFuture<'static, Answer> + Send + Sync>;

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub connections: usize,
    /// Per address
    pub connections_of_client: usize,
    pub handshake: Duration,
    /// How long a client may wait before it sends the next request. The one of Kubernetes keeps a
    /// connection for 90 seconds. If this was shorter, requests would get lost now and then.
    pub idle: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connections: 500,
            connections_of_client: 250,
            handshake: Duration::from_secs(10),
            idle: Duration::from_secs(120),
        }
    }
}

/// How many connections there are by address.
type Clients = Arc<Mutex<HashMap<IpAddr, usize>>>;

/// Counts one connection for as long as it exists.
struct Place {
    clients: Clients,
    address: IpAddr,
}

impl Place {
    fn take(clients: &Clients, address: IpAddr, limits: &Limits) -> Option<Self> {
        let mut counts = clients.lock().expect("clients");
        let own = counts.get(&address).copied().unwrap_or(0);
        if own >= limits.connections_of_client
            || counts.values().sum::<usize>() >= limits.connections
        {
            return None;
        }
        counts.insert(address, own + 1);
        let clients = clients.clone();
        Some(Self { clients, address })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut counts = self.clients.lock().expect("clients");
        if let Some(count) = counts.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.address);
            }
        }
    }
}

/// The next connection. If somebody hangs up at once, that is no reason to end the server.
async fn accept(listener: &TcpListener) -> Result<(TcpStream, IpAddr), String> {
    use ErrorKind::{ConnectionAborted, ConnectionReset};
    loop {
        match listener.accept().await {
            Ok((stream, address)) => return Ok((stream, address.ip())),
            Err(error) if matches!(error.kind(), ConnectionAborted | ConnectionReset) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// Answers requests, with TLS as soon as there is a certificate, and always with the latest one.
pub(crate) async fn serve(
    name: &'static str,
    listener: TcpListener,
    certificate: Option<Certificate>,
    limits: Limits,
    handler: Handler,
    stopping: watch::Receiver<bool>,
) -> Result<(), String> {
    let clients = Clients::default();
    loop {
        let (stream, address) = accept(&listener).await?;
        let Some(place) = Place::take(&clients, address, &limits) else {
            continue;
        };
        let acceptor = match &certificate {
            None => None,
            Some(certificate) => match certificate.borrow().clone() {
                Some(config) => Some(TlsAcceptor::from(config)),
                None => continue,
            },
        };
        let (handler, stopping) = (handler.clone(), stopping.clone());
        tokio::spawn(async move {
            let _place = place;
            let result = match acceptor {
                None => answer(stream, false, limits, handler, stopping).await,
                Some(acceptor) => match timeout(limits.handshake, acceptor.accept(stream)).await {
                    Ok(Ok(stream)) => {
                        let http2 = stream.get_ref().1.alpn_protocol() == Some(b"h2");
                        answer(stream, http2, limits, handler, stopping).await
                    }
                    Ok(Err(error)) if error.kind() != ErrorKind::UnexpectedEof => {
                        Err(error.to_string())
                    }
                    // Somebody has hung up or said nothing, maybe just to see if there is an answer.
                    _ => return,
                },
            };
            if let Err(error) = result {
                eprintln!("{name}: {error}");
            }
        });
    }
}

/// Answers the requests of one connection. When the operator is asked to stop, the client may not use
/// it again. Otherwise, a request could be on its way when the process ends, and get lost. A new
/// connection leads to another replica, as soon as Kubernetes knows that this one is gone.
/// Kubernetes only uses HTTP/1.1 for its checks, and hyper leaves the header out of HTTP/2.
async fn answer(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    http2: bool,
    limits: Limits,
    handler: Handler,
    stopping: watch::Receiver<bool>,
) -> Result<(), String> {
    let mut http = Builder::new(TokioExecutor::new());
    http.http1()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.idle)
        .max_buf_size(64 * 1024);
    http.http2()
        .timer(TokioTimer::new())
        .keep_alive_interval(Duration::from_secs(30))
        .max_concurrent_streams(50);
    let http = match http2 {
        true => http.http2_only(),
        false => http.http1_only(),
    };
    let service = service_fn(move |request| {
        let (answer, stopping) = (handler(request), stopping.clone());
        async move {
            let mut answer = answer.await;
            if *stopping.borrow() {
                let close = HeaderValue::from_static("close");
                answer.headers_mut().insert(CONNECTION, close);
            }
            Ok::<_, Infallible>(answer)
        }
    });
    match http.serve_connection(TokioIo::new(stream), service).await {
        Err(error) if is_timeout(&*error) => Ok(()),
        result => result.map_err(|error| error.to_string()),
    }
}

/// True if somebody just didn't send another request.
fn is_timeout(error: &(dyn std::error::Error + 'static)) -> bool {
    let error = error.downcast_ref::<hyper::Error>();
    error.is_some_and(hyper::Error::is_timeout)
}

pub(crate) fn response(
    status: StatusCode,
    content_type: &'static str,
    body: impl Into<Bytes>,
) -> Answer {
    Response::builder()
        .status(status)
        .header("content-type", content_type)
        .body(Full::new(body.into()))
        .expect("valid HTTP response")
}

/// Bodies up to this size can always be read.
const SMALL_BODY: usize = 64 * 1024;

/// Reads bodies, of which only a few may be large at the same time.
pub(crate) struct BodyReader {
    max_size: usize,
    large_ones: Arc<Semaphore>,
}

pub(crate) struct Content {
    pub bytes: Vec<u8>,
    /// Counts a large one for as long as it exists.
    _permit: Option<OwnedSemaphorePermit>,
}

impl BodyReader {
    pub fn new(max_size: usize, large_ones: usize) -> Self {
        Self {
            max_size,
            large_ones: Arc::new(Semaphore::new(large_ones)),
        }
    }

    pub async fn read(&self, mut body: Incoming) -> Result<Content, StatusCode> {
        let mut content = Content {
            bytes: Vec::new(),
            _permit: None,
        };
        let announced = usize::try_from(body.size_hint().lower()).unwrap_or(usize::MAX);
        if announced > self.max_size {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| StatusCode::BAD_REQUEST)?;
            let Ok(data) = frame.into_data() else {
                continue;
            };
            let size = content.bytes.len() + data.len();
            if size > self.max_size {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            if size > SMALL_BODY && content._permit.is_none() {
                content._permit = self.large_ones.clone().acquire_owned().await.ok();
            }
            content.bytes.extend_from_slice(&data);
        }
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::sleep;

    async fn start(limits: Limits) -> std::net::SocketAddr {
        start_until(limits, watch::channel(false).1).await
    }

    async fn start_until(limits: Limits, stopping: watch::Receiver<bool>) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let reader = Arc::new(BodyReader::new(200_000, 1));
        let handler: Handler = Arc::new(move |request| {
            let reader = reader.clone();
            Box::pin(async move {
                match reader.read(request.into_body()).await {
                    Ok(body) => {
                        response(StatusCode::OK, "text/plain", body.bytes.len().to_string())
                    }
                    Err(status) => response(status, "text/plain", ""),
                }
            })
        });
        let server = serve("test", listener, None, limits, handler, stopping);
        tokio::spawn(server);
        address
    }

    /// Sends something and returns all that comes back until the server closes the connection.
    async fn exchange(address: std::net::SocketAddr, text: &[u8]) -> String {
        let mut stream = TcpStream::connect(address).await.unwrap();
        // The server may close the connection before it has read all of that.
        let _ = stream.write_all(text).await;
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer).await;
        String::from_utf8(answer).unwrap()
    }

    fn post(size: usize, announced: usize) -> Vec<u8> {
        let head =
            format!("POST / HTTP/1.1\r\nConnection: close\r\nContent-Length: {announced}\r\n\r\n");
        [head.as_bytes(), &vec![b'x'; size]].concat()
    }

    #[tokio::test]
    async fn a_body_has_a_limit() {
        let address = start(Limits::default()).await;
        for size in [0, 10, 70_000, 200_000] {
            let answer = exchange(address, &post(size, size)).await;
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
            assert!(answer.ends_with(&format!("\r\n\r\n{size}")), "{answer}");
        }
        // It isn't even read if it says that it is too large.
        let answer = exchange(address, &post(0, 200_001)).await;
        assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
        let chunk = format!("{:x}\r\n{}\r\n", 100_000, "x".repeat(100_000));
        let chunked =
            format!("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n{chunk}{chunk}{chunk}");
        let answer = exchange(address, chunked.as_bytes()).await;
        assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    }

    #[tokio::test]
    async fn a_large_body_waits_for_another_one_but_a_small_one_does_not() {
        let address = start(Limits::default()).await;
        let mut slow = TcpStream::connect(address).await.unwrap();
        slow.write_all(&post(100_000, 100_001)).await.unwrap();
        sleep(Duration::from_millis(200)).await;
        let answer = exchange(address, &post(10, 10)).await;
        assert!(answer.ends_with("\r\n10"), "{answer}");
        let large = tokio::spawn(async move { exchange(address, &post(100_000, 100_000)).await });
        sleep(Duration::from_millis(200)).await;
        assert!(!large.is_finished());
        slow.write_all(b"x").await.unwrap();
        assert!(large.await.unwrap().ends_with("\r\n100000"));
    }

    #[tokio::test]
    async fn a_client_can_not_take_all_connections() {
        let limits = Limits {
            connections_of_client: 2,
            idle: Duration::from_millis(400),
            ..Limits::default()
        };
        let address = start(limits).await;
        let is_closed = async |stream: &mut TcpStream| {
            let read = timeout(Duration::from_millis(100), stream.read_u8());
            read.await.is_ok_and(|result| result.is_err())
        };
        let mut streams = Vec::new();
        for _ in 0..3 {
            streams.push(TcpStream::connect(address).await.unwrap());
        }
        assert!(is_closed(&mut streams[2]).await);
        assert!(!is_closed(&mut streams[0]).await && !is_closed(&mut streams[1]).await);
        // Whoever sends nothing loses the place.
        sleep(Duration::from_millis(500)).await;
        assert!(is_closed(&mut streams[0]).await && is_closed(&mut streams[1]).await);
        let answer = exchange(address, &post(1, 1)).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    /// Kubernetes likes to use a connection again. When the process ends, a request that is on its
    /// way would get lost.
    #[tokio::test]
    async fn nobody_stays_with_a_server_that_stops() {
        let request = b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\n\r\nx";
        let (stop, stopping) = watch::channel(false);
        let address = start_until(Limits::default(), stopping).await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        let ask = async |stream: &mut TcpStream| {
            stream.write_all(request).await.unwrap();
            let mut answer = String::new();
            while !answer.ends_with("\r\n\r\n1") {
                answer.push(char::from(stream.read_u8().await.unwrap()));
            }
            answer.to_lowercase()
        };
        for _ in 0..2 {
            assert!(!ask(&mut stream).await.contains("connection: close"));
        }
        stop.send(true).unwrap();
        let last = ask(&mut stream).await;
        assert!(last.contains("connection: close"), "{last}");
        let closed = timeout(Duration::from_secs(5), stream.read_u8()).await;
        assert!(closed.expect("the connection is closed").is_err());
        // Some don't know yet that it stops. They need an answer as well.
        let answer = timeout(Duration::from_secs(5), exchange(address, request)).await;
        let answer = answer.expect("the connection is closed");
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    #[test]
    fn places_are_counted_by_address_and_in_total() {
        let limits = Limits {
            connections: 3,
            connections_of_client: 2,
            ..Limits::default()
        };
        let clients = Clients::default();
        let take = |address: &str| Place::take(&clients, address.parse().unwrap(), &limits);
        let first = take("10.0.0.1").unwrap();
        let _second = take("10.0.0.1").unwrap();
        assert!(take("10.0.0.1").is_none());
        let other = take("10.0.0.2").unwrap();
        assert!(take("10.0.0.2").is_none(), "there are three");
        drop(other);
        assert_eq!(clients.lock().unwrap().len(), 1);
        drop(first);
        assert!(take("10.0.0.1").is_some());
    }
}
