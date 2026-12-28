use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tower::ServiceExt;

async fn interrupted(second: &'static str) -> Result<bytes::Bytes, axum::Error> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = router(listener.local_addr().unwrap().port(), Duration::from_millis(5)).unwrap();
    let server = tokio::spawn(async move {
        for (i, response) in
            ["206 Partial Content\r\nContent-Range: bytes 2-7/10\r\nContent-Length: 6\r\nx-mm-source: original\r\n\r\n23", second]
                .into_iter()
                .enumerate()
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut input = Vec::new();
            while !input.ends_with(b"\r\n\r\n") {
                input.push(stream.read_u8().await.unwrap());
                assert!(input.len() < 8192);
            }
            let request = String::from_utf8(input).unwrap().to_lowercase();
            assert!(request.starts_with("get /person/uden-unge/usenet/file http/1.1"));
            assert!(request.contains("x-forwarded-for: 192.0.2.1"));
            assert!(!request.contains("private") && !request.contains("forged"));
            if i == 1 {
                assert!(request.contains("range: bytes=4-7\r\n") && request.contains("x-mm-resume: original"));
            }
            let response = response.replacen("\r\n", "\r\nConnection: close\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\n", 1);
            stream.write_all(format!("HTTP/1.1 {response}").as_bytes()).await.unwrap();
        }
    });
    let request = axum::http::Request::builder()
        .uri("/person/uden-unge/usenet/file")
        .header("range", "bytes=2-7")
        .header("x-forwarded-for", "192.0.2.1")
        .header("cookie", "private")
        .header("x-mm-resume", "forged")
        .body(Body::empty())
        .unwrap();
    let response = relay.oneshot(request).await.unwrap();
    assert_eq!(response.status(), 206);
    assert!(!response.headers().contains_key("x-mm-source"));
    let result = timeout(Duration::from_secs(3), axum::body::to_bytes(response.into_body(), 64)).await.unwrap();
    timeout(Duration::from_secs(1), server).await.unwrap().unwrap();
    result
}

#[tokio::test]
async fn resumes_only_the_missing_bytes() {
    let result =
        interrupted("206 Partial Content\r\nContent-Range: bytes 4-7/10\r\nContent-Length: 4\r\nx-mm-source: original\r\n\r\n4567")
            .await
            .unwrap();
    assert_eq!(result, "234567");
}

#[tokio::test]
async fn refuses_changed_file_range_length_or_access() {
    for second in [
        "206 Partial Content\r\nContent-Range: bytes 4-7/10\r\nContent-Length: 4\r\nx-mm-source: other\r\n\r\n4567",
        "206 Partial Content\r\nContent-Range: bytes 3-6/10\r\nContent-Length: 4\r\nx-mm-source: original\r\n\r\n3456",
        "206 Partial Content\r\nContent-Range: bytes 4-7/11\r\nContent-Length: 4\r\nx-mm-source: original\r\n\r\n4567",
        "404 Not Found\r\nContent-Length: 0\r\n\r\n",
        "200 OK\r\nContent-Length: 4\r\nx-mm-source: original\r\n\r\n4567",
    ] {
        assert!(interrupted(second).await.is_err());
    }
}

#[tokio::test]
async fn never_proxies_owner_or_normalized_paths() {
    for path in ["/admin", "/a/usenet/%2e%2e", "/a/usenet/..", "/a/usenet/%2fadmin"] {
        let request = axum::http::Request::builder().uri(path).body(Body::empty()).unwrap();
        assert_eq!(router(9, Duration::ZERO).unwrap().oneshot(request).await.unwrap().status(), 404);
    }
}

/// A long film can lose its connection many times; only cuts in a row end it.
#[tokio::test]
async fn cuts_far_apart_do_not_add_up() {
    for (each, whole) in [(5, true), (1, false)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = router(listener.local_addr().unwrap().port(), Duration::from_millis(5)).unwrap();
        let server = tokio::spawn(async move {
            // Every connection is cut after `each` bytes of a film of 30.
            for start in (0..30).step_by(each) {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let _ = stream.read(&mut [0; 8192]).await;
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nConnection: close\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\nx-mm-source: a\r\n\
                     Content-Range: bytes {start}-29/30\r\nContent-Length: {}\r\n\r\n{}",
                    30 - start,
                    "x".repeat(each)
                );
                let _ = stream.write_all(head.as_bytes()).await;
            }
        });
        let request = axum::http::Request::builder().uri("/person/usenet/file").header("range", "bytes=0-").body(Body::empty()).unwrap();
        let body = relay.oneshot(request).await.unwrap().into_body();
        let got = timeout(Duration::from_secs(5), axum::body::to_bytes(body, 64)).await.unwrap();
        assert_eq!(got.is_ok_and(|bytes| bytes.len() == 30), whole, "{each} bytes each time");
        server.abort();
    }
}
