//! The relay's HTTP server (#45): the API router on hyper, with the limits
//! `axum::serve` does not set. It sets no timer, so a connection could take
//! as long as it liked to send its headers, and nothing bounds how many
//! requests run at once or for how long.
//!
//! - **Headers.** A connection must show which protocol it speaks within
//!   [`Limits::header_timeout`]: its opening bytes, read until they differ
//!   from HTTP/2's 24-byte preface or complete it (#298). Hyper's own
//!   protocol detection sets no timer, so the relay reads them first and
//!   hands them back to hyper with the rest of the stream. Each HTTP/1.1
//!   request's headers then have the same limit; HTTP/2 connections are
//!   kept alive by pings instead. Nothing bounds a connection once it is
//!   serving, so a WebSocket can stay open.
//! - **Requests.** A request must be answered, its body read, within
//!   [`Limits::request_timeout`], or it gets `503 unavailable`. A WebSocket
//!   counts until its upgrade.
//! - **Concurrency.** At most [`Limits::max_requests`] requests run at once.
//!   Past that a request is shed at once with `503 unavailable`, never
//!   queued; health checks are exempt.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

use crate::api::ApiError;
use crate::RelayError;

/// The server's limits.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// How long a connection may take to send its first bytes, and each
    /// HTTP/1.1 request's headers.
    pub header_timeout: Duration,
    /// How long a request may take, its body included, to be answered.
    pub request_timeout: Duration,
    /// The most requests handled at once.
    pub max_requests: usize,
}

impl Default for Limits {
    /// 10 s for headers, 60 s for a request (a full record over a slow
    /// link), 256 requests at once (the database pool serves 16).
    fn default() -> Self {
        Self {
            header_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(60),
            max_requests: 256,
        }
    }
}

fn unavailable() -> Response {
    ApiError::from(RelayError::Unavailable(sqlx::Error::PoolTimedOut)).into_response()
}

fn exempt(request: &Request) -> bool {
    matches!(request.uri().path(), "/healthz" | "/readyz")
}

async fn shed(State(permits): State<Arc<Semaphore>>, request: Request, next: Next) -> Response {
    if exempt(&request) {
        return next.run(request).await;
    }
    match permits.try_acquire_owned() {
        Ok(_permit) => next.run(request).await,
        Err(_) => unavailable(),
    }
}

async fn deadline(State(limit): State<Duration>, request: Request, next: Next) -> Response {
    tokio::time::timeout(limit, next.run(request))
        .await
        .unwrap_or_else(|_| unavailable())
}

/// The client connection preface every HTTP/2 connection opens with
/// (RFC 9113, section 3.4).
const HTTP2_PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// Read `stream`'s opening bytes until they tell its protocol: until they
/// stop matching [`HTTP2_PREFACE`] (HTTP/1.1, or not HTTP at all, which
/// hyper then refuses) or complete it (HTTP/2). Hyper's protocol detection
/// waits for the same bytes with no timer, so `serve` reads them under its
/// header deadline. `None` if the peer closes first.
async fn opening(stream: &mut TcpStream) -> std::io::Result<Option<Vec<u8>>> {
    let mut read = Vec::with_capacity(HTTP2_PREFACE.len());
    loop {
        let mut chunk = [0u8; HTTP2_PREFACE.len()];
        let n = stream
            .read(&mut chunk[..HTTP2_PREFACE.len() - read.len()])
            .await?;
        if n == 0 {
            return Ok(None);
        }
        read.extend_from_slice(&chunk[..n]);
        if read.len() == HTTP2_PREFACE.len() || !HTTP2_PREFACE.starts_with(&read) {
            return Ok(Some(read));
        }
    }
}

/// `stream` as hyper reads it: the opening bytes already read, then the
/// rest of the stream.
fn replayed(opening: Vec<u8>, stream: TcpStream) -> impl AsyncRead + AsyncWrite + Unpin {
    let (reader, writer) = stream.into_split();
    tokio::io::join(std::io::Cursor::new(opening).chain(reader), writer)
}

/// `app` with the request timeout and the concurrency limit.
pub fn limited(app: Router, limits: &Limits) -> Router {
    app.layer(axum::middleware::from_fn_with_state(
        limits.request_timeout,
        deadline,
    ))
    .layer(axum::middleware::from_fn_with_state(
        Arc::new(Semaphore::new(limits.max_requests.max(1))),
        shed,
    ))
}

/// Serve `app` on `listener` with `limits` until `shutdown`, then let open
/// connections finish their requests.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    limits: Limits,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    let app = limited(app, &limits);
    let (signal, signalled) = watch::channel(());
    let (closed, open) = watch::channel(());
    let mut shutdown = std::pin::pin!(shutdown);
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                // Out of descriptors or a reset: let others finish first.
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            () = &mut shutdown => break,
        };
        let (app, mut signalled, open) = (app.clone(), signalled.clone(), open.clone());
        let mut stream = stream;
        tokio::spawn(async move {
            let _open = open;
            // The protocol is told from the opening bytes, before hyper's
            // own timers start: a peer that doesn't send them in time, all
            // at once or a few at a time, is dropped (#298).
            let opening =
                match tokio::time::timeout(limits.header_timeout, opening(&mut stream)).await {
                    Ok(Ok(Some(opening))) => opening,
                    _ => return,
                };
            let mut builder = Builder::new(TokioExecutor::new());
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(limits.header_timeout);
            builder
                .http2()
                .timer(TokioTimer::new())
                // WebSockets over HTTP/2.
                .enable_connect_protocol()
                .keep_alive_interval(Duration::from_secs(30))
                .keep_alive_timeout(Duration::from_secs(20));
            let connection = builder.serve_connection_with_upgrades(
                TokioIo::new(replayed(opening, stream)),
                TowerToHyperService::new(app),
            );
            let mut connection = std::pin::pin!(connection);
            tokio::select! {
                _ = connection.as_mut() => return,
                _ = signalled.changed() => connection.as_mut().graceful_shutdown(),
            }
            let _ = connection.await;
        });
    }
    drop(listener);
    let _ = signal.send(());
    drop(open);
    closed.closed().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ws::WebSocketUpgrade;
    use axum::routing::get;
    use futures_util::{SinkExt, StreamExt};
    use hyper_util::rt::TokioIo;
    use tokio::io::AsyncWriteExt;

    const HEADERS: Duration = Duration::from_millis(200);

    /// A relay of `app` on a local port, with a 200 ms header deadline,
    /// and the sender that shuts it down.
    async fn relay() -> (
        std::net::SocketAddr,
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<std::io::Result<()>>,
    ) {
        let app = Router::new().route("/", get(|| async { "ok" })).route(
            "/ws",
            get(|ws: WebSocketUpgrade| async move {
                ws.on_upgrade(|mut socket| async move {
                    while let Some(Ok(message)) = socket.recv().await {
                        if socket.send(message).await.is_err() {
                            break;
                        }
                    }
                })
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let limits = Limits {
            header_timeout: HEADERS,
            request_timeout: Duration::from_secs(5),
            max_requests: 4,
        };
        let server = tokio::spawn(serve(listener, app, limits, async {
            let _ = stopped.await;
        }));
        (address, stop, server)
    }

    /// Whether the server closes a connection that sent `bytes`, `pause`
    /// apart, within twice the header deadline of the last.
    async fn closed_after(address: std::net::SocketAddr, bytes: &[&[u8]], pause: Duration) -> bool {
        let mut stream = TcpStream::connect(address).await.unwrap();
        for chunk in bytes {
            if stream.write_all(chunk).await.is_err() {
                return true;
            }
            tokio::time::sleep(pause).await;
        }
        let mut out = Vec::new();
        tokio::time::timeout(HEADERS * 2, stream.read_to_end(&mut out))
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn a_peer_that_does_not_say_which_protocol_in_time_is_dropped() {
        let (address, _stop, _server) = relay().await;
        assert!(closed_after(address, &[], Duration::ZERO).await, "silent");
        assert!(
            closed_after(
                address,
                &[b"GET / HTTP/1.1\r\nHost: relay\r\n"],
                Duration::ZERO
            )
            .await,
            "partial HTTP/1.1 headers"
        );
        // Every incomplete HTTP/2 preface: hyper's own detection waits for
        // the rest with no timer (#298).
        for length in 1..HTTP2_PREFACE.len() {
            assert!(
                closed_after(address, &[&HTTP2_PREFACE[..length]], Duration::ZERO).await,
                "the first {length} bytes of the HTTP/2 preface"
            );
        }
        // The preface trickled in, each byte inside the deadline: the
        // deadline covers the whole of it, not each read.
        let trickle: Vec<&[u8]> = HTTP2_PREFACE.chunks(1).collect();
        assert!(
            closed_after(address, &trickle, HEADERS / 4).await,
            "the preface a byte at a time"
        );
    }

    #[tokio::test]
    async fn http1_and_http2_requests_are_served() {
        let (address, _stop, _server) = relay().await;
        let request = || {
            axum::http::Request::get(format!("http://{address}/"))
                .body(axum::body::Body::empty())
                .unwrap()
        };
        let io = TokioIo::new(TcpStream::connect(address).await.unwrap());
        let (mut http1, connection) = hyper::client::conn::http1::handshake(io).await.unwrap();
        tokio::spawn(connection);
        assert_eq!(http1.send_request(request()).await.unwrap().status(), 200);

        let io = TokioIo::new(TcpStream::connect(address).await.unwrap());
        let (mut http2, connection) =
            hyper::client::conn::http2::handshake(hyper_util::rt::TokioExecutor::new(), io)
                .await
                .unwrap();
        tokio::spawn(connection);
        let answer = http2.send_request(request()).await.unwrap();
        assert_eq!(answer.status(), 200);
        assert_eq!(answer.version(), axum::http::Version::HTTP_2);
    }

    #[tokio::test]
    async fn a_websocket_idle_past_the_header_deadline_stays_open() {
        let (address, _stop, _server) = relay().await;
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws"))
            .await
            .unwrap();
        tokio::time::sleep(HEADERS * 3).await;
        socket
            .send(tokio_tungstenite::tungstenite::Message::text("still here"))
            .await
            .unwrap();
        let echo = socket.next().await.unwrap().unwrap();
        assert_eq!(echo.into_text().unwrap().as_str(), "still here");
    }

    #[tokio::test]
    async fn a_connection_stuck_before_its_protocol_does_not_hold_up_shutdown() {
        let (address, stop, server) = relay().await;
        let mut stuck = TcpStream::connect(address).await.unwrap();
        stuck.write_all(b"P").await.unwrap();
        tokio::time::sleep(HEADERS / 4).await;
        stop.send(()).unwrap();
        // Shutdown waits for open connections; this one ends at its
        // deadline and releases its task.
        let done = tokio::time::timeout(HEADERS * 3, server).await;
        assert!(matches!(done, Ok(Ok(Ok(())))), "{done:?}");
    }
}
