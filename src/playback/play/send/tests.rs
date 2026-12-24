use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

const TEXT: &[u8] = b"0123456789";

fn film(folder: &std::path::Path, name: &str, body: &[u8]) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, body).unwrap();
    let at = std::time::UNIX_EPOCH + Duration::from_millis(1_766_500_000_500);
    File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
    path
}

async fn ask(path: &std::path::Path, headers: &[(header::HeaderName, &'static str)]) -> (u16, HeaderMap, Bytes) {
    let reads = Reads::default();
    let path = path.to_path_buf();
    let video = open(&reads, true, move || Some(path)).await.unwrap();
    let headers = headers.iter().map(|(n, v)| (n.clone(), HeaderValue::from_static(v))).collect();
    let answer = match video.asked(&headers) {
        Ok(part) => video.send(&reads, part, |_, _| {}, std::future::pending()).await,
        Err(answer) => answer,
    };
    let (parts, body) = answer.into_parts();
    (parts.status.as_u16(), parts.headers, axum::body::to_bytes(body, 64 << 20).await.unwrap())
}

#[tokio::test]
async fn ranges() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path(), "film.mkv", TEXT);
    for (range, status, content_range, body) in [
        ("bytes=0-", 206, "bytes 0-9/10", "0123456789"),
        ("bytes=2-4", 206, "bytes 2-4/10", "234"),
        ("bytes=7-", 206, "bytes 7-9/10", "789"),
        ("bytes=7-99999999999", 206, "bytes 7-9/10", "789"),
        ("bytes=-3", 206, "bytes 7-9/10", "789"),
        ("bytes=-30", 206, "bytes 0-9/10", "0123456789"),
        ("bytes=9-9", 206, "bytes 9-9/10", "9"),
        ("bytes=10-", 416, "bytes */10", ""),
        ("bytes=-0", 416, "bytes */10", ""),
        ("bytes=5-4", 416, "bytes */10", ""),
        ("bytes=a-b", 416, "bytes */10", ""),
        ("bytes=--1", 416, "bytes */10", ""),
        ("bytes=-", 416, "bytes */10", ""),
        ("bytes=99999999999999999999999-", 416, "bytes */10", ""),
        ("bytes=1-2,4-5", 200, "", "0123456789"),
    ] {
        let (got, headers, sent) = ask(&path, &[(header::RANGE, range)]).await;
        assert_eq!((got, &sent[..]), (status, body.as_bytes()), "{range}");
        let found = headers.get(header::CONTENT_RANGE).map_or("", |v| v.to_str().unwrap());
        assert_eq!(found, content_range, "{range}");
        assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
        if status != 416 {
            assert_eq!(headers[header::CONTENT_LENGTH], sent.len().to_string().as_str(), "{range}");
        }
    }
}

#[tokio::test]
async fn dates() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path(), "film.mkv", TEXT);
    let (status, headers, _) = ask(&path, &[]).await;
    assert_eq!((status, headers[header::LAST_MODIFIED].to_str().unwrap()), (200, "Tue, 23 Dec 2025 14:26:40 GMT"));
    let (same, before) = ("Tue, 23 Dec 2025 14:26:40 GMT", "Mon, 22 Dec 2025 14:26:40 GMT");
    let range = (header::RANGE, "bytes=2-4");
    for (what, headers, want) in [
        ("unchanged", vec![range.clone(), (header::IF_RANGE, same)], 206),
        ("another file", vec![range.clone(), (header::IF_RANGE, before)], 200),
        ("an ETag we never gave", vec![range.clone(), (header::IF_RANGE, "\"abc\"")], 200),
        ("the player has it", vec![(header::IF_MODIFIED_SINCE, same)], 304),
        ("newer here", vec![(header::IF_MODIFIED_SINCE, before)], 200),
        ("ETag goes first", vec![(header::IF_MODIFIED_SINCE, same), (header::IF_NONE_MATCH, "\"abc\"")], 200),
        ("changed", vec![(header::IF_UNMODIFIED_SINCE, before)], 412),
        ("not changed", vec![range, (header::IF_UNMODIFIED_SINCE, same)], 206),
    ] {
        assert_eq!(ask(&path, &headers).await.0, want, "{what}");
    }
}

#[tokio::test]
async fn types_and_odd_files() {
    let folder = tempfile::tempdir().unwrap();
    for (name, want) in [
        ("a.mkv", "video/x-matroska"),
        ("a.MP4", "video/mp4"),
        ("a.ts", "video/mp2t"),
        ("a.avi", "video/x-msvideo"),
        ("a.webm", "video/webm"),
        ("a.b", "application/octet-stream"),
    ] {
        assert_eq!(ask(&film(folder.path(), name, TEXT), &[]).await.1[header::CONTENT_TYPE], want, "{name}");
    }
    let (status, headers, _) = ask(&film(folder.path(), "empty.mkv", b""), &[(header::RANGE, "bytes=0-")]).await;
    assert_eq!((status, headers[header::CONTENT_LENGTH].to_str().unwrap()), (200, "0"));
    let reads = Reads::default();
    let directory = folder.path().to_path_buf();
    assert_eq!(open(&reads, true, move || Some(directory)).await.err(), Some(ReadError::Missing));
    let gone = folder.path().join("gone.mkv");
    assert_eq!(open(&reads, true, move || Some(gone)).await.err(), Some(ReadError::Missing));
    assert_eq!(open(&reads, true, || None).await.err(), Some(ReadError::Missing));
}

#[tokio::test]
async fn a_large_file_arrives_whole_and_is_counted() {
    let folder = tempfile::tempdir().unwrap();
    let body: Vec<u8> = (0..5_000_001u32).map(|n| (n % 251) as u8).collect();
    let path = film(folder.path(), "film.mkv", &body);
    let (reads, count, ends) = (Reads::default(), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    for start in [0, 1_234_567] {
        let (path, counter, ended) = (path.clone(), count.clone(), ends.clone());
        count.store(0, Ordering::Relaxed);
        let video = open(&reads, start == 0, move || Some(path)).await.unwrap();
        let part = Part::Range { start: start as u64, length: (body.len() - start) as u64 };
        let sent = move |n, last: bool| {
            counter.fetch_add(n, Ordering::Relaxed);
            ended.fetch_add(last.into(), Ordering::Relaxed);
        };
        let answer = video.send(&reads, part, sent, std::future::pending()).await;
        let got = axum::body::to_bytes(answer.into_body(), 64 << 20).await.unwrap();
        assert!(got[..] == body[start..]);
        assert_eq!(count.load(Ordering::Relaxed), got.len() as u64);
    }
    assert_eq!(ends.load(Ordering::Relaxed), 2);
}

/// Sets a flag when the sending task lets go of it.
struct Gone(tokio::sync::watch::Sender<bool>);
impl Drop for Gone {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

/// A real server on this machine with one film, and what it reports.
async fn server(
    video: Video,
    reads: Reads,
    stop: impl Future<Output = ()> + Send + 'static,
) -> (String, tokio::sync::watch::Receiver<bool>) {
    let (gone, left) = tokio::sync::watch::channel(false);
    let once = Arc::new(std::sync::Mutex::new(Some((video, Gone(gone), stop))));
    let handler = move || {
        let (video, gone, stop) = once.lock().unwrap().take().unwrap();
        let reads = reads.clone();
        async move {
            let sent = move |_, _| _ = &gone;
            video.send(&reads, Part::Whole, sent, stop).await
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    let routes = axum::Router::new().route("/", axum::routing::get(handler));
    tokio::spawn(async move { axum::serve(listener, routes).await });
    (address, left)
}

/// 200 MB of nothing: too much for the buffers of a connection.
async fn sparse(folder: &std::path::Path, reads: &Reads) -> (PathBuf, Video) {
    let path = film(folder, "film.mkv", b"");
    File::options().write(true).open(&path).unwrap().set_len(200 << 20).unwrap();
    let find = path.clone();
    (path, open(reads, true, move || Some(find)).await.unwrap())
}

const SOON: Duration = Duration::from_secs(10);

#[tokio::test]
async fn the_transfer_ends_when_the_player_leaves_or_the_owner_stops_it() {
    let (folder, reads) = (tempfile::tempdir().unwrap(), Reads::default());
    let (_, video) = sparse(folder.path(), &reads).await;
    let (address, mut left) = server(video, reads.clone(), std::future::pending()).await;
    let mut player = reqwest::get(&address).await.unwrap();
    player.chunk().await.unwrap().unwrap();
    assert!(!*left.borrow());
    drop(player);
    tokio::time::timeout(SOON, left.wait_for(|gone| *gone)).await.unwrap().unwrap();

    // Paused: the player reads nothing more, and still it ends at once.
    let (_, video) = sparse(folder.path(), &reads).await;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let (address, mut left) = server(video, reads, async move { _ = stopped.await }).await;
    let mut player = reqwest::get(&address).await.unwrap();
    player.chunk().await.unwrap().unwrap();
    stop.send(()).unwrap();
    tokio::time::timeout(SOON, left.wait_for(|gone| *gone)).await.unwrap().unwrap();
    // And what it got does not look like a whole film.
    assert!(player.bytes().await.is_err());
}

#[tokio::test]
async fn a_file_that_breaks_is_not_shown_as_whole() {
    let (folder, reads) = (tempfile::tempdir().unwrap(), Reads::default());
    let (path, video) = sparse(folder.path(), &reads).await;
    let (address, _) = server(video, reads.clone(), std::future::pending()).await;
    let mut player = reqwest::get(&address).await.unwrap();
    assert_eq!(player.content_length(), Some(200 << 20));
    player.chunk().await.unwrap().unwrap();
    File::options().write(true).open(&path).unwrap().set_len(1000).unwrap();
    assert!(tokio::time::timeout(SOON, player.bytes()).await.unwrap().is_err());

    // Broken before anything is sent: an error status, not a video.
    let (path, video) = sparse(folder.path(), &reads).await;
    File::options().write(true).open(&path).unwrap().set_len(1000).unwrap();
    let answer = video.send(&reads, Part::Range { start: 5000, length: 10 }, |_, _| {}, std::future::pending()).await;
    assert_eq!(answer.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn a_hanging_mount_is_reported_and_holds_only_its_own_slots() {
    let reads = Reads { slots: Arc::new(Semaphore::new(1)), wait: Duration::from_millis(50) };
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let stuck = reads.run(move || {
        _ = hang.recv();
        Ok(())
    });
    assert_eq!(stuck.await, Err(ReadError::Hangs));
    // No free slot: told within the wait instead of using up another thread.
    assert_eq!(reads.run(|| Ok(())).await, Err(ReadError::Hangs));
    drop(release);
    let reads = Reads { wait: SOON, ..reads };
    assert_eq!(reads.run(|| Ok(7)).await, Ok(7));
}

#[test]
fn byte_ranges_never_exceed_the_file_even_at_integer_limits() {
    use Part::{Outside, Range};
    for size in [1, 2, 255, FIRST_CHUNK, CHUNK, u32::MAX as u64 + 1, u64::MAX] {
        let edges = [0, 1, size / 2, size - 1, size, size.saturating_add(1), u64::MAX];
        for start in edges {
            let open = if start < size { Range { start, length: size - start } } else { Outside };
            assert_eq!(part(&format!("bytes={start}-"), size), open);
            let length = start.min(size);
            let suffix = if length == 0 { Outside } else { Range { start: size - length, length } };
            assert_eq!(part(&format!("bytes=-{start}"), size), suffix);
            for end in edges {
                let expected = if start >= size || start > end { Outside } else { Range { start, length: end.min(size - 1) - start + 1 } };
                assert_eq!(part(&format!("bytes={start}-{end}"), size), expected);
            }
        }
        assert_eq!(part("bytes=18446744073709551616-", size), Outside);
    }
}
