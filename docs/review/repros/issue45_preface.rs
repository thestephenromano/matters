//! Review-only reproducer for the protocol-detection deadline, Issue #45.
use std::time::Duration;

use axum::{routing::get, Router};
use matters_relay::server::{serve, Limits};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[tokio::test]
async fn partial_protocol_preface_must_obey_header_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(
        listener,
        Router::new().route("/", get(|| async { "ok" })),
        Limits {
            header_timeout: Duration::from_millis(100),
            request_timeout: Duration::from_millis(200),
            max_requests: 1,
        },
        std::future::pending(),
    ));
    let mut results = Vec::new();
    for prefix in [
        b"".as_slice(),
        b"GET / HTTP/1.1\r\n",
        b"P",
        b"PRI * HTTP/2.0\r\n",
    ] {
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(prefix).await.unwrap();
        let mut bytes = Vec::new();
        let closed =
            tokio::time::timeout(Duration::from_millis(700), stream.read_to_end(&mut bytes))
                .await
                .is_ok();
        eprintln!("prefix={prefix:?}, closed_within_700ms={closed}");
        results.push(closed);
    }
    server.abort();
    let _ = server.await;
    assert!(
        results.iter().all(|closed| *closed),
        "incomplete protocol detection bypassed the 100 ms header deadline: {results:?}"
    );
}
