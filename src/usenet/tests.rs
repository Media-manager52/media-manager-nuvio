use super::{nntp::Client, nzb, reader::Reader, yenc};
use std::{collections::HashMap, sync::Arc};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub(super) fn server(name: &str, articles: HashMap<String, Vec<u8>>, close: bool) -> (String, super::nntp::Mock) {
    let (tx, mut listener) = tokio::sync::mpsc::unbounded_channel();
    let articles = Arc::new(articles);
    tokio::spawn(async move {
        while let Some(socket) = listener.recv().await {
            let articles = articles.clone();
            tokio::spawn(async move {
                let (r, mut w) = tokio::io::split(socket);
                let mut lines = BufReader::new(r).lines();
                w.write_all(b"200 hello\r\n").await.unwrap();
                for (expected, reply) in [("AUTHINFO USER u", "381 pass"), ("AUTHINFO PASS p", "281 ok")] {
                    assert_eq!(lines.next_line().await.unwrap().unwrap(), expected);
                    w.write_all(format!("{reply}\r\n").as_bytes()).await.unwrap();
                }
                while let Ok(Some(line)) = lines.next_line().await {
                    let id = line.strip_prefix("BODY <").unwrap().strip_suffix('>').unwrap();
                    if let Some(data) = articles.get(id) {
                        w.write_all(b"222 body\r\n").await.unwrap();
                        if w.write_all(data).await.is_err() {
                            break;
                        }
                        if w.write_all(b".\r\n").await.is_err() {
                            break;
                        }
                    } else {
                        w.write_all(b"430 missing\r\n").await.unwrap();
                    }
                    if close {
                        break;
                    }
                }
            });
        }
    });
    (format!("[[providers]]\nname='{name}'\nhost='127.0.0.1'\nport=119\nuser='u'\npassword='p'\nmax_connections=1\n"), tx)
}
pub(super) fn article(bytes: &[u8], start: usize, total: usize) -> Vec<u8> {
    let n = bytes.len();
    let part = if start == 0 { 1 } else { 2 };
    let mut out =
        format!("=ybegin part={part} total=2 line=128 size={total} name=test file\r\n=ypart begin={} end={}\r\n", start + 1, start + n)
            .into_bytes();
    for chunk in bytes.chunks(64) {
        for (i, &b) in chunk.iter().enumerate() {
            let v = b.wrapping_add(42);
            if i == 0 && v == 46 {
                out.push(46)
            }
            if matches!(v, 0 | 10 | 13 | 61) { out.extend([61, v.wrapping_add(64)]) } else { out.push(v) }
        }
        out.extend(b"\r\n");
    }
    out.extend(format!("=yend size={n} pcrc32={:08x}\r\n", crc32fast::hash(bytes)).bytes());
    out
}

#[test]
fn namespace_and_subject() {
    let n = nzb::parse(
        r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
 <file subject="[01/12] - &quot;Film 2026.MKV&quot; yEnc (1/2)"><segments>
 <segment bytes="111" number="2">b@host</segment><segment bytes="987" number="1">a@host</segment></segments></file>
 <file subject="abc.vol01+02.par2"><segments><segment bytes="2" number="1">other</segment></segments></file></nzb>"#,
    )
    .unwrap();
    assert_eq!(n.files[0].name(), "Film 2026.MKV");
    assert_eq!(n.files[0].kind(), "video");
    assert_eq!(n.files[0].segments.list[0].id, "a@host");
    assert_eq!(n.files[1].kind(), "par2");
}

#[test]
fn crc() {
    let mut body = b"=ybegin line=128 size=3 name=a\nklm\n=yend size=3 crc32=a3830348\n".to_vec();
    assert_eq!(&yenc::decode(&body).unwrap().data[..], b"ABC");
    let idx = body.len() - 2;
    body[idx] = b'9';
    assert!(yenc::decode(&body).err().unwrap().to_string().contains("CRC32"));
}

#[tokio::test]
async fn auth_dot_escape_reconnect_and_failover() {
    let data = [4, 19, 214, 224, 227, 0, 255];
    let missing = server("empty", HashMap::new(), false);
    let good = server("good", HashMap::from([("a@b".into(), article(&data, 0, data.len()))]), true);
    let client = Client::mock(vec![missing, good]);
    for _ in 0..2 {
        let (a, p) = client.article("a@b").await.unwrap();
        assert_eq!(p, "good");
        assert_eq!(&a.data[..], data);
    }
}

fn block(five: bool, kind: u8, flags: u8, fields: &[u8]) -> Vec<u8> {
    let mut raw = if five {
        vec![fields.len() as u8 + 2, kind, flags]
    } else {
        vec![kind, flags, if kind == 0x74 { 128 } else { 0 }, fields.len() as u8 + 7, 0]
    };
    raw.extend(fields);
    let crc = crc32fast::hash(&raw).to_le_bytes();
    [&crc[..if five { 4 } else { 2 }], &raw].concat()
}
pub(super) fn volume(five: bool, i: usize, compression: u8) -> Vec<u8> {
    let split = [2, 3, 1][i];
    let name = b"film.mkv";
    let mut v = b"Rar!\x1a\x07".to_vec();
    if five {
        v.extend([1, 0]);
        v.extend(block(true, 1, 0, &[3, i as u8]));
        let mut fields = vec![10, 0, 30, 0, compression, 0, 8];
        fields.extend(name);
        v.extend(block(true, 2, 2 | (split << 3), &fields));
    } else {
        v.push(0);
        v.extend(block(false, 0x73, 1, &[0; 6]));
        let mut fields = vec![0; 25];
        fields[0] = 10;
        fields[4] = 30;
        fields[18] = 0x30 + compression;
        fields[19] = 8;
        fields.extend(name);
        v.extend(block(false, 0x74, split, &fields));
    }
    v.extend((10 * i as u8)..(10 * i as u8 + 10));
    v
}

#[tokio::test]
async fn compressed_rejected() {
    let volumes = (0..3).map(|i| volume(false, i, 3)).collect::<Vec<_>>();
    let (n, c) = archive(&volumes, 1024);
    let error = Reader::new(&n, c).prepare().await.err().unwrap();
    assert!(error.to_string().contains("compressed"));
    assert!(error.is::<super::reader::Unsupported>());
}

#[tokio::test]
async fn rar_store_ranges() {
    for five in [false, true] {
        let mut xml = String::from("<nzb>");
        let mut articles = HashMap::new();
        for i in [2, 0, 1] {
            let name = if five { format!("set.part0{}.rar", i + 1) } else { ["set.rar", "set.r00", "set.r01"][i].into() };
            let v = volume(five, i, 0);
            xml += &format!(r#"<file subject="{name}"><segments>"#);
            for (j, (start, end)) in [(0, v.len() - 6), (v.len() - 6, v.len())].into_iter().enumerate() {
                let id = format!("{i}-{j}");
                articles.insert(id.clone(), article(&v[start..end], start, v.len()));
                xml += &format!(r#"<segment bytes="999" number="{}">{id}</segment>"#, j + 1);
            }
            xml += "</segments></file>";
        }
        let nzb = nzb::parse(&(xml + "</nzb>")).unwrap();
        let client = Client::mock(vec![server("local", articles, false)]);
        let mut reader = Reader::new(&nzb, client);
        let v = reader.prepare().await.unwrap();
        assert_eq!(v.size, 30);
        assert_eq!(reader.fetched, 4); // Includes EOF verification of the final volume.
        for _ in 0..2 {
            let mut out = vec![];
            reader
                .read(&v, 2, 26, |s| {
                    out.extend_from_slice(s);
                    Ok(())
                })
                .await
                .unwrap();
            assert_eq!(out, (2..28).collect::<Vec<u8>>());
            assert_eq!(reader.fetched, 6);
        }
    }
}

#[tokio::test]
async fn reject_incomplete_header_article() {
    let mut partial = article(&vec![1; 70000], 0, 200000);
    partial.truncate(partial.windows(5).position(|w| w == b"=yend").unwrap());
    let client = Client::mock(vec![server("prefix", HashMap::from([("large".into(), partial)]), false)]);
    assert!(client.article("large").await.is_err());
}

#[tokio::test]
async fn largest_direct_video_and_gap() {
    let xml = r#"<nzb><file subject="clip.mp4"><segments><segment bytes="999" number="1">clip</segment></segments></file>
 <file subject="movie.mkv"><segments><segment bytes="1" number="1">a</segment><segment bytes="1" number="2">b</segment></segments></file></nzb>"#;
    let n = nzb::parse(xml).unwrap();
    let articles =
        HashMap::from([("clip".into(), article(b"x", 0, 1)), ("a".into(), article(b"ab", 0, 6)), ("b".into(), article(b"def", 3, 6))]);
    let mut reader = Reader::new(&n, Client::mock(vec![server("localhost", articles, false)]));
    assert!(reader.prepare().await.err().unwrap().to_string().contains("non-contiguous"));
}

#[tokio::test]
async fn multipart_file_crc() {
    let n=nzb::parse(r#"<nzb><file subject="video.mp4"><segments><segment bytes="1" number="1">a</segment><segment bytes="2" number="2">b</segment></segments></file></nzb>"#).unwrap();
    for valid in [true, false] {
        let mut last = article(b"def", 3, 6);
        last.truncate(last.len() - 2);
        let crc = crc32fast::hash(b"abcdef") ^ u32::from(!valid);
        last.extend(format!(" crc32={crc:08x}\r\n").bytes());
        let client = Client::mock(vec![server("local", HashMap::from([("a".into(), article(b"abc", 0, 6)), ("b".into(), last)]), false)]);
        let mut reader = Reader::new(&n, client);
        let result = reader.prepare().await;
        if valid {
            assert_eq!(contents(&mut reader, &result.unwrap()).await, b"abcdef");
        } else {
            assert!(result.err().unwrap().to_string().contains("CRC32"));
        }
    }
}

fn ebml_fixture(size: u8) -> Vec<u8> {
    [0x1a, 0x45, 0xdf, 0xa3].into_iter().chain(4..size).collect()
}

// Synthetic RAR5 vectors generated independently with Python hashlib and
// OpenSSL. One 77-byte STORE file, zero-filled to 80 and split at byte 37.
fn encrypted_volumes() -> [Vec<u8>; 2] {
    [
        hex::decode(concat!(
            "526172211a0701008748eae821040000010a01010101010101010101010101010101e32af8cbccb2160be628bdbd",
            "040404040404040404040404040404046cdb77d67b059dde888e896311868745",
            "05050505050505050505050505050505d8a62f35270d320a29c6d225ad730671d4b0b82f5fbafee3cc43804b206bb885",
            "f389707b0a8be19d24f3efaf308a8707b95189cbaea45a74e0125e83ac75bcb89e1ee2b2a2c1afedb01e43ba1736c34f",
            "979f53a3e2effbf4dfa39d4a43ddd35be0a16944c7670ca10053cf2402eb4c7cc4e09cda93",
        ))
        .unwrap(),
        hex::decode(concat!(
            "526172211a070100fc13c1a021040000010a0202020202020202020202020202020207b16ef3ada525f08124bae0",
            "060606060606060606060606060606068909188a6f877cc74aee93696d96bbac",
            "07070707070707070707070707070707dfbbc7fd958fd578178d774bf34809a58ae504b8ec0e8e70b564affc1f0b761c",
            "c9bc56138972089a94a6c311f00fbf9b05e0a1becb4e44b8f45b7e710545e628af7bc7db2f0b6dbc16921f8588f1e6dd",
            "f9bfc542cc4b10223cbad8187951bce07035d143bb8aec0435263fafc94e2c9bb4c7f9f5a67603d9258e17",
        ))
        .unwrap(),
    ]
}

#[tokio::test]
async fn encrypted_rar5_ranges_and_passwords() {
    let mut files = String::new();
    let mut articles = HashMap::new();
    for (i, volume) in encrypted_volumes().iter().enumerate() {
        files += &format!(r#"<file subject="set.part{}.rar"><segments>"#, i + 1);
        let split = volume.len() - 23;
        for (j, (a, b)) in [(0, split), (split, volume.len())].into_iter().enumerate() {
            let id = format!("{i}-{j}");
            articles.insert(id.clone(), article(&volume[a..b], a, volume.len()));
            files += &format!(r#"<segment bytes="999" number="{}">{id}</segment>"#, j + 1);
        }
        files += "</segments></file>";
    }
    for (value, error) in [("", "missing"), ("wrong", "incorrect"), ("p&amp;ø", "")] {
        let n =
            nzb::parse(&format!(r#"<nzb><head><meta type="title">test</meta><meta type="password">{value}</meta></head>{files}</nzb>"#))
                .unwrap();
        let mut reader = Reader::new(&n, Client::mock(vec![server("local", articles.clone(), false)]));
        if !error.is_empty() {
            let msg = reader.prepare().await.err().unwrap().to_string();
            assert!(msg.contains(error) && msg.contains("password"));
            continue;
        }
        assert_eq!(n.password.as_deref(), Some("p&ø"));
        let video = reader.prepare().await.unwrap();
        assert_eq!(video.size, 77);
        // The first article holds only 14 ciphertext bytes. The signature
        // check needs the next article to complete the first AES block.
        assert_eq!(reader.fetched, 4);
        for (start, end) in [(49, 77), (36, 39), (15, 17), (16, 48), (0, 77), (77, 77)] {
            let mut out = vec![];
            reader
                .read(&video, start, end - start, |bytes| {
                    out.extend_from_slice(bytes);
                    Ok(())
                })
                .await
                .unwrap();
            assert_eq!(out, ebml_fixture(77)[start as usize..end as usize]);
            assert_eq!(reader.fetched, 4);
        }
    }
}

fn archive(volumes: &[Vec<u8>], chunk: usize) -> (nzb::Nzb, Client) {
    let mut xml = String::from("<nzb>");
    let mut articles = HashMap::new();
    for (i, v) in volumes.iter().enumerate() {
        xml += &format!(r#"<file subject="set.part{}.rar"><segments>"#, i + 1);
        for (j, data) in v.chunks(chunk).enumerate() {
            let id = format!("{i}-{j}");
            articles.insert(id.clone(), article(data, j * chunk, v.len()));
            xml += &format!(r#"<segment bytes="999" number="{}">{id}</segment>"#, j + 1);
        }
        xml += "</segments></file>";
    }
    let (config, tx) = server("local", articles, false);
    (nzb::parse(&(xml + "</nzb>")).unwrap(), Client::mock(vec![(config.replace("max_connections=1", "max_connections=3"), tx)]))
}

fn entry(five: bool, name: &str, data: &[u8]) -> Vec<u8> {
    let n = data.len() as u8;
    let mut fields = if five {
        vec![n, 0, n, 0, 0, 0, name.len() as u8]
    } else {
        let mut f = vec![0; 25];
        f[0] = n;
        f[4] = n;
        f[18] = 48;
        f[19] = name.len() as u8;
        f
    };
    fields.extend(name.as_bytes());
    let mut bytes = if five { block(true, 2, 2, &fields) } else { block(false, 0x74, 0, &fields) };
    bytes.extend(data);
    bytes
}

pub(super) async fn contents(reader: &mut Reader<&nzb::Nzb>, v: &super::reader::Video) -> Vec<u8> {
    let mut out = vec![];
    reader
        .read(v, 0, v.size, |b| {
            out.extend_from_slice(b);
            Ok(())
        })
        .await
        .unwrap();
    out
}

#[tokio::test]
async fn sidecars_around_split_video() {
    for five in [false, true] {
        let mut volumes = [0, 1, 2].map(|i| volume(five, i, 0));
        let start = if five { 17 } else { 20 };
        volumes[0].splice(start..start, entry(five, "read.nfo", b"abc"));
        volumes[2].extend(entry(five, "end.txt", &[1; 45]));
        let (n, c) = archive(&volumes, 13);
        let mut reader = Reader::new(&n, c);
        let v = reader.prepare().await.unwrap();
        assert_eq!(v.parts.len(), 3);
        assert_eq!(contents(&mut reader, &v).await, (0..30).collect::<Vec<_>>());
    }
}

#[tokio::test]
async fn season_pick() {
    let mut v = volume(true, 0, 0);
    v.truncate(17);
    v.extend(entry(true, "S01E01.mkv", &[7; 110]));
    v.extend(block(true, 3, 2, &[3]));
    v.extend(b"abc");
    v.extend(entry(true, "S01E02.mp4", b"episode"));
    v.extend(block(true, 5, 0, &[0]));
    let (n, c) = archive(&[v], 20);
    let mut reader = Reader::new(&n, c);
    let largest = reader.prepare_with_pick(None).await.unwrap();
    assert_eq!(largest.name, "S01E01.mkv");
    assert!(reader.fetched < n.files[0].segments.list.len());
    let picked = reader.prepare_with_pick(Some("s01e02")).await.unwrap();
    assert_eq!(contents(&mut reader, &picked).await, b"episode");
    assert!(reader.prepare_with_pick(Some("E03")).await.err().unwrap().to_string().contains("USENET_POC_PICK"));
}

#[tokio::test]
async fn multiple_encrypted_headers() {
    // Independent hashlib / OpenSSL vectors, fresh IV or salt per header.
    let mut volumes = encrypted_volumes();
    let mut sidecar =
        hex::decode("0808080808080808080808080808080844a130de4ab6d89f779f08f5a93f2eadcf52e8eabe5c026ba448d4d95ed5a0ba").unwrap();
    sidecar.extend(b"abc");
    volumes[0].splice(78..78, sidecar);
    let (mut n, c) = archive(&volumes, 41);
    n.password = Some("p&ø".into());
    let mut reader = Reader::new(&n, c);
    let v = reader.prepare().await.unwrap();
    assert_eq!(contents(&mut reader, &v).await, ebml_fixture(77));

    let mut legacy = b"Rar!\x1a\x07\0".to_vec();
    legacy.extend(block(false, 0x73, 128, &[0; 6]));
    legacy.extend(
        hex::decode("01010101010101012fbcd6c173d7b65ac29243b428b37cc795a9f00cf58bf1cb60f9590ded36dc702dd354d553c417b33ed8faad14e617bb")
            .unwrap(),
    );
    legacy.extend(b"abc");
    legacy.extend(
        hex::decode("020202020202020236bc1c92e6e4b7dab5b20813409f86a9f49a5688ff739b196842ababdd69a1dfbce6730abf70682335e629bcd1f88b8e")
            .unwrap(),
    );
    legacy.extend(b"xyz");
    let (mut n, c) = archive(&[legacy], 1024);
    n.password = Some("test".into());
    let mut reader = Reader::new(&n, c);
    let v = reader.prepare().await.unwrap();
    assert_eq!(contents(&mut reader, &v).await, b"xyz");
}

#[tokio::test]
async fn parallel_prepare_respects_pool_limit() {
    let volumes = vec![volume(true, 0, 0); 140];
    let (n, _) = archive(&volumes, 1024);
    for (limit, expected) in [(3, 3), (12, 12), (140, 64)] {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let config = format!("[[providers]]\nname='mock'\nhost='local'\nport=119\nmax_connections={limit}\n");
        let mut reader = Reader::new(&n, Client::mock(vec![(config, tx)]));
        // Withhold all greetings. Every queued socket is a simultaneous connection.
        let mut prepare = std::pin::pin!(reader.prepare());
        assert!(futures::poll!(&mut prepare).is_pending());
        while rx.len() < expected {
            tokio::task::yield_now().await;
            let before = rx.len();
            assert!(futures::poll!(&mut prepare).is_pending());
            if before == rx.len() {
                break;
            }
        }
        assert_eq!(rx.len(), expected);
    }
}

#[tokio::test]
async fn split_tail_and_service_records() {
    let mut volumes = [0, 1, 2].map(|i| volume(true, i, 0));
    // A clipped recovery record beyond a split extent must not affect video mapping.
    volumes[0].extend(block(true, 3, 2, &[100, 0, 100, 0, 0, 0, 2, b'R', b'R']));
    volumes[1].extend(block(true, 5, 0, &[1]));
    // Quick-open with extra area followed by another file in the final volume.
    volumes[2].extend(block(true, 3, 3, &[2, 3, 0, 3, 0, 0, 0, 2, b'Q', b'O', 1, 9]));
    volumes[2].extend(b"abc");
    volumes[2].extend(entry(true, "extra.mp4", b"ok"));
    let (n, c) = archive(&volumes, 45);
    let mut reader = Reader::new(&n, c);
    let video = reader.prepare_with_pick(None).await.unwrap();
    assert_eq!(contents(&mut reader, &video).await, (0..30).collect::<Vec<_>>());
    let other = reader.prepare_with_pick(Some("extra")).await.unwrap();
    assert_eq!(contents(&mut reader, &other).await, b"ok");
}

#[tokio::test]
async fn oversized_split_payload_still_rejected() {
    let mut v = volume(true, 0, 0);
    v.pop();
    let (n, c) = archive(&[v], 100);
    let error = Reader::new(&n, c).prepare().await.err().unwrap().to_string();
    for field in ["outside volume", "file_index=0", "pos=17", "block_type=0x2", "packed=10", "total="] {
        assert!(error.contains(field), "{error}");
    }
}

#[tokio::test]
async fn large_headers_cached_and_bench_counts_reads() {
    let mut volumes = [0, 1, 2].map(|i| volume(true, i, 0));
    for v in &mut volumes {
        v.extend(block(true, 5, 0, &[0]));
        v.resize(90000, 0);
    }
    let (n, c) = archive(&volumes, 80000);
    let mut reader = Reader::new(&n, c);
    let report = super::poc::bench(&mut reader, &[], std::time::Instant::now()).await.unwrap();
    assert_eq!(report["prepare_segments_fetched"], 3);
    assert_eq!(report["reads"][1]["offset"], 15);
    assert_eq!(report["reads"][2]["offset"], 15);
    assert_eq!(reader.fetched, 3);
    let (n, c) = archive(&[volume(true, 0, 0), volume(true, 1, 0), volume(true, 2, 0)], 40);
    let mut reader = Reader::new(&n, c);
    let report = super::poc::bench(&mut reader, &["0:10", "0:10"], std::time::Instant::now()).await.unwrap();
    assert_eq!(report["reads"][0]["segments_fetched"], 1);
    assert_eq!(report["reads"][0]["providers_used"], serde_json::json!(["local"]));
    assert_eq!(report["reads"][1]["segments_fetched"], 0);
    assert_eq!(report["reads"][1]["providers_used"], serde_json::json!([]));
}

#[tokio::test]
async fn range_uses_both_pools_and_reuses_prepare_socket() {
    let segments = (1..=12).map(|i| format!(r#"<segment bytes="1" number="{i}">{i}</segment>"#)).collect::<String>();
    let n = nzb::parse(&format!(r#"<nzb><file subject="clip.mp4"><segments>{segments}</segments></file></nzb>"#)).unwrap();
    let config = |name| format!("[[providers]]\nname='{name}'\nhost='local'\nport=119\nmax_connections=4\n");
    let (a, mut first) = tokio::sync::mpsc::unbounded_channel();
    let (b, mut second) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = Reader::new(&n, Client::mock(vec![(config("one"), a), (config("two"), b)]));
    let answer = |stream, i| async move {
        let mut socket = BufReader::new(stream);
        socket.write_all(b"200 hello\r\n").await.unwrap();
        let mut cmd = String::new();
        socket.read_line(&mut cmd).await.unwrap();
        assert_eq!(cmd, format!("BODY <{}>\r\n", i + 1));
        socket.write_all(b"222 body\r\n").await.unwrap();
        socket.write_all(&article(b"a", i, 12)).await.unwrap();
        socket.write_all(b".\r\n").await.unwrap();
        socket
    };
    let (video, (mut socket, _other)) = tokio::join!(reader.prepare_with_pick(None), async {
        let first = answer(first.recv().await.unwrap(), 0).await;
        let last = answer(second.recv().await.unwrap(), 11).await;
        (first, last)
    });
    let video = video.unwrap();
    let mut read = std::pin::pin!(reader.read(&video, 1, 11, |_| Ok(())));
    assert!(futures::poll!(&mut read).is_pending());
    for _ in 0..10 {
        if first.len() + second.len() == 6 {
            break;
        }
        tokio::task::yield_now().await;
        assert!(futures::poll!(&mut read).is_pending());
    }
    assert_eq!((first.len(), second.len()), (3, 3));
    let mut cmd = String::new();
    assert!(futures::poll!(Box::pin(socket.read_line(&mut cmd))).is_ready());
    assert!(cmd.starts_with("BODY <"));
}

#[tokio::test]
async fn hash_ranges_sha256_across_segments() {
    let n=nzb::parse(r#"<nzb><file subject="video.mp4"><segments><segment bytes="2" number="1">a</segment><segment bytes="2" number="2">b</segment></segments></file></nzb>"#).unwrap();
    let data = HashMap::from([("a".into(), article(b"xa", 0, 4)), ("b".into(), article(b"bc", 2, 4))]);
    let mut reader = Reader::new(&n, Client::mock(vec![server("local", data, false)]));
    let (_, _, ranges) = super::poc::range_command(&["hash", "test.nzb", "providers.toml", "1:3", "0:0"]).unwrap();
    let report = super::poc::bench(&mut reader, ranges, std::time::Instant::now()).await.unwrap();
    assert_eq!(report["prepare_segments_fetched"], 2);
    assert_eq!(report["reads"][0]["sha256"], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(report["reads"][0]["from_cache"], true);
    assert_eq!(report["reads"][1]["sha256"], "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
}

#[tokio::test]
async fn restored_mapping_seeks_without_rar_headers() {
    for five in [false, true] {
        let volumes = (0..3).map(|i| volume(five, i, 0)).collect::<Vec<_>>();
        let chunk = volumes[0].len() - 6;
        let (nzb, client) = archive(&volumes, chunk);
        let mapping = Reader::new(&nzb, client).prepare_with_pick(None).await.unwrap();
        let json = serde_json::to_vec(&mapping).unwrap();
        let restored = serde_json::from_slice(&json).unwrap();
        // Only the second article of volume 2 remains available.
        let v = &volumes[1];
        let articles = HashMap::from([("1-1".into(), article(&v[chunk..], chunk, v.len()))]);
        let mut reader = Reader::new(&nzb, Client::mock(vec![server("local", articles, false)]));
        assert!(reader.valid(&restored));
        let mut out = vec![];
        reader
            .read(&restored, 15, 4, |bytes| {
                out.extend_from_slice(bytes);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(out, [15, 16, 17, 18]);
        assert_eq!(reader.fetched, 1);
    }
}

#[tokio::test]
async fn rar_zero_and_underreported_wire_sizes() {
    for five in [false, true] {
        let volumes = [0, 1, 2].map(|i| volume(five, i, 0));
        for hint in [0, 1, if five { 8 } else { 7 }, 13, volumes[0].len() as u64 - 1] {
            let (mut nzb, client) = archive(&volumes, 13);
            for file in &mut nzb.files {
                for segment in &mut file.segments.list {
                    segment.bytes = if segment.number == 1 { hint } else { 0 };
                }
            }
            let mut reader = Reader::new(&nzb, client);
            let video = reader.prepare().await.unwrap();
            let mut out = vec![];
            reader
                .read(&video, 0, video.size, |bytes| {
                    out.extend_from_slice(bytes);
                    Ok(())
                })
                .await
                .unwrap();
            assert_eq!(out, (0..30).collect::<Vec<u8>>());
            assert_eq!(reader.fetched, nzb.files.iter().map(|f| f.segments.list.len()).sum::<usize>());
        }
    }
}

#[test]
fn subject_suffixes_preserve_spaces_and_real_parentheses() {
    for (subject, expected, kind) in [
        ("My Movie (2026).MKV yEnc (1/12)", "My Movie (2026).MKV", "video"),
        ("set.part02.rar [2/5] YENC", "set.part02.rar", "rar"),
        ("[01/20] - Film Title.mkv yEnc [1/2]", "Film Title.mkv", "video"),
        ("post set.r01 12345 bytes yEnc", "set.r01", "rar"),
        ("clip.mp4 yEnc", "clip.mp4", "video"),
        (r#"[1/5] "set.r00 (1/0)" yEnc"#, "set.r00", "rar"),
        ("notes (final)", "notes (final)", "other"),
    ] {
        let file = nzb::File { subject: subject.into(), segments: nzb::Segments { list: vec![] } };
        assert_eq!((file.name(), file.kind()), (expected, kind));
    }
}

#[tokio::test]
async fn direct_probes_overlap_and_preserve_selection() {
    let (mut n, c) = archive(&[vec![1; 5], vec![2; 7], vec![3; 7], vec![4]], 4);
    for (i, file) in n.files.iter_mut().enumerate() {
        file.subject = format!("{i}.mp4");
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let config = "[[providers]]\nname='mock'\nhost='local'\nport=119\nmax_connections=10\n";
    let mut stalled = Reader::new(&n, Client::mock(vec![(config.into(), tx)]));
    let mut pending = std::pin::pin!(stalled.prepare_with_pick(None));
    // FuturesUnordered can yield after just two self-waking socket futures.
    for _ in 0..10 {
        assert!(futures::poll!(&mut pending).is_pending());
        if rx.len() == 7 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(rx.len(), 7);

    let mut reader = Reader::new(&n, c);
    let largest = reader.prepare_with_pick(None).await.unwrap();
    assert_eq!((largest.name.as_str(), largest.size), ("2.mp4", 7));
    assert_eq!(contents(&mut reader, &largest).await, vec![3; 7]);
    assert_eq!(reader.prepare_with_pick(Some("0.mp4")).await.unwrap().size, 5);
    assert_eq!(reader.fetched, 7);
}

#[tokio::test]
async fn cache_hits_refresh_lru_before_byte_eviction() {
    let (mut n, c) = archive(&[b"abcdef".to_vec()], 2);
    n.files[0].subject = "test.mp4".into();
    let mut r = Reader::shared(&n, Arc::new(c), 4);
    let v = r.prepare_with_pick(None).await.unwrap();
    for (offset, expected) in [(0, 2), (2, 3), (0, 3), (4, 4), (0, 4), (2, 5)] {
        r.read(&v, offset, 1, |_| Ok(())).await.unwrap();
        assert_eq!(r.fetched, expected);
    }
}

#[tokio::test]
async fn irregular_batches_survive_seek_miss_and_failed_write() {
    let bytes = b"abcdefghijkl";
    let mut xml = String::from(r#"<nzb><file subject="clip.mp4"><segments>"#);
    let mut articles = HashMap::new();
    let mut start = 0;
    for (i, len) in [2, 5, 1, 1, 1, 2].into_iter().enumerate() {
        xml += &format!(r#"<segment bytes="1" number="{}">{i}</segment>"#, i + 1);
        articles.insert(i.to_string(), article(&bytes[start..start + len], start, bytes.len()));
        start += len;
    }
    let n = nzb::parse(&(xml + "</segments></file></nzb>")).unwrap();
    for fail in [false, true] {
        let mut r = Reader::new(&n, Client::mock(vec![server("local", articles.clone(), false)]));
        let v = r.prepare_with_pick(None).await.unwrap();
        if fail {
            let err = r.read(&v, 0, 12, |_| anyhow::bail!("closed")).await.unwrap_err();
            assert_eq!(err.to_string(), "closed");
        } else {
            let mut out = vec![];
            r.read(&v, 4, 8, |b| {
                out.extend_from_slice(b);
                Ok(())
            })
            .await
            .unwrap();
            assert_eq!(out, &bytes[4..]);
        }
        assert_eq!(r.fetched, 6);
        assert_eq!(contents(&mut r, &v).await, bytes);
        assert_eq!(r.fetched, 6);
    }
}

#[tokio::test]
async fn libarchive_rar4_multivolume_store() {
    // Decoded libarchive/test/*.rar.uu from libarchive commit 9ac54986fbdfb9c09df8fd8d566b3eba4d0253cc.
    let volumes: Vec<_> = (1..=10)
        .map(|i| std::fs::read(format!("src/usenet/testdata/rar4/test_rar_multivolume_uncompressed_files.part{i:02}.rar")).unwrap())
        .collect();
    let (mut n, client) = archive(&volumes, 8192);
    for (i, file) in n.files.iter_mut().enumerate() {
        file.subject = format!("set.part{:02}.rar", i + 1);
    }
    let mut reader = Reader::new(&n, client);
    for (name, boundary) in [(r"testdir\LibarchiveAddingTest2.html", 13196), (r"testdir\testsubdir\LibarchiveAddingTest2.html", 6194)] {
        let file = reader.prepare_with_pick(Some(name)).await.unwrap();
        assert_eq!(file.name, name);
        assert_eq!(file.size, 20111);
        let html = contents(&mut reader, &file).await;
        assert_eq!(html.len(), 20111);
        assert_eq!(crc32fast::hash(&html), 0x5e05_a663); // File CRC from the final split header.
        assert!(html.starts_with(b"<!DOCTYPE HTML PUBLIC"));
        assert!(html.ends_with(b"</HTML>"));

        let mut range = Vec::new();
        reader
            .read(&file, boundary - 32, 64, |bytes| {
                range.extend_from_slice(bytes);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(range, html[boundary as usize - 32..boundary as usize + 32]);
    }
}

#[tokio::test]
async fn rar4_long_blocks_skip_payload_before_video() {
    let mut data = b"Rar!\x1a\x07\0".to_vec();
    data.extend(block(false, 0x73, 0, &[0; 6]));
    for kind in [0x78, 0x7a, 0x79] {
        let mut raw = vec![kind, 0, 0x80, 36, 0, 3, 0, 0, 0];
        raw.extend([1; 25]);
        data.extend(&(crc32fast::hash(&raw) as u16).to_le_bytes());
        data.extend(raw);
        data.extend(b"xyz");
    }
    data.extend(entry(false, "clip.mkv", b"data"));
    let (n, c) = archive(&[data], 19);
    let mut r = Reader::new(&n, c);
    let v = r.prepare_with_pick(None).await.unwrap();
    assert_eq!(contents(&mut r, &v).await, b"data");
}

#[test]
fn clear_rar4_headers_with_password_need_no_runtime() {
    use super::rar::{Block, Scanner};
    use futures::FutureExt;
    let mut scanner = Scanner::default();
    let mut parse = |raw: Vec<u8>| scanner.next(&raw.into(), Some("fixture")).now_or_never().expect("clear header yielded");
    parse(b"Rar!\x1a\x07\0".to_vec()).unwrap();
    parse(block(false, 0x73, 0, &[0; 6])).unwrap();
    let subblock = |len: u8| {
        let mut raw = vec![0x7a, 0, 0x81, len, 0, 3];
        raw.resize(len as usize - 2, 0);
        if len >= 40 {
            raw[30] = 1;
        }
        [&(crc32fast::hash(&raw) as u16).to_le_bytes()[..], &raw].concat()
    };
    assert!(parse(subblock(10)).is_err());
    assert!(parse(subblock(36)).is_err());
    assert!(matches!(parse(subblock(40)), Ok((Block::Skip(0x7a, 0x1_0000_0003), 40))));
    assert!(matches!(parse(entry(false, "film.mkv", b"x")), Ok((Block::File(_), _))));
}

pub(super) fn seven_archive(data: &[u8], header: &[u8]) -> Vec<u8> {
    let mut start = (data.len() as u64).to_le_bytes().to_vec();
    start.extend((header.len() as u64).to_le_bytes());
    start.extend(crc32fast::hash(header).to_le_bytes());
    let mut bytes = b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec();
    bytes.extend(crc32fast::hash(&start).to_le_bytes());
    bytes.extend(start);
    bytes.extend(data);
    bytes.extend(header);
    bytes
}

fn seven_mock(bytes: &[u8]) -> (nzb::Nzb, Client) {
    let volumes = bytes.chunks(41).map(<[u8]>::to_vec).collect::<Vec<_>>();
    let (mut n, c) = archive(&volumes, 13);
    for (i, file) in n.files.iter_mut().enumerate() {
        file.subject = format!("set.7z.{:03}", i + 1);
    }
    n.files.reverse();
    (n, c)
}

#[tokio::test]
async fn seven_copy_pick_and_ranges() {
    // Directory without a stream, sample and main video in separate folders.
    let mut header = vec![1, 4, 6, 0, 2, 9, 3, 61, 0, 7, 11, 2, 0, 1, 1, 0, 1, 1, 0, 12, 3, 61, 0, 8, 0, 0, 5, 3, 14, 1, 128];
    let names = "Film\0sample.mp4\0Film/main.mkv\0".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    header.extend([17, 1 + names.len() as u8, 0]);
    header.extend(names);
    header.extend([0, 0]);
    let data: Vec<_> = (0..64).collect();
    let (n, c) = seven_mock(&seven_archive(&data, &header));
    let mut reader = Reader::new(&n, c);
    let main = reader.prepare_with_pick(None).await.unwrap();
    assert_eq!(main.name, "Film/main.mkv");
    assert_eq!(contents(&mut reader, &main).await, data[3..]);
    let sample = reader.prepare_with_pick(Some("SAMP")).await.unwrap();
    assert_eq!(contents(&mut reader, &sample).await, data[..3]);
}

#[tokio::test]
async fn seven_encrypted_copy_ranges() {
    // Independent OpenSSL fixture, UTF-16LE test password, 32 rounds, salt xy,
    // IV 00..0f, EBML followed by 04..3c and three zero padding bytes.
    let data = hex::decode(concat!(
        "916c84be631565bfe9b9070be7e3eb04ea1580c421af52afb85c6bf808485dbf",
        "043bbed1fa599c5cfca3c5f47d888dbac7be67686abc0be5a249bea7083073c7"
    ))
    .unwrap();
    let mut header = vec![1, 4, 6, 0, 1, 9, 64, 0, 7, 11, 1, 0, 2, 0x24, 6, 241, 7, 1, 20, 0xc5, 0x1f, b'x', b'y'];
    header.extend(0..16);
    header.extend([1, 0, 1, 0, 12, 61, 61, 0, 0, 5, 1, 17, 13, 0]);
    header.extend("x.mkv\0".encode_utf16().flat_map(u16::to_le_bytes));
    header.extend([0, 0]);
    let bytes = seven_archive(&data, &header);
    let (n, c) = seven_mock(&bytes);
    assert!(Reader::new(&n, c).prepare_with_pick(None).await.err().unwrap().to_string().contains("missing 7z password"));
    let (mut n, c) = seven_mock(&bytes);
    n.password = Some("wrong".into());
    let err = Reader::new(&n, c).prepare_with_pick(None).await.err().unwrap();
    assert!(err.is::<super::reader::Unsupported>() && err.to_string().contains("incorrect 7z password"));
    let (mut n, c) = seven_mock(&bytes);
    n.password = Some("fixtureø".into());
    let mut reader = Reader::new(&n, c);
    let v = reader.prepare_with_pick(None).await.unwrap();
    assert_eq!(v.size, 61);
    for (start, end) in [(0, 61), (7, 26), (31, 61), (51, 56)] {
        let mut out = vec![];
        reader
            .read(&v, start, end - start, |b| {
                out.extend_from_slice(b);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(out, ebml_fixture(61)[start as usize..end as usize]);
    }
}

#[tokio::test]
async fn seven_encoded_headers() {
    // Raw liblzma LZMA1EXT without end marker and Python FORMAT_RAW LZMA2, single Copy file x.mkv.
    for (coder, packed) in [
        (vec![0x23, 3, 1, 1, 5, 0x5d, 0, 0, 16, 0], "0000813307ae0fd1c5948ca090a09d9c2801a7d55686837726a50fc4bc04ae3f20ddea66b406f21200"),
        (vec![0x21, 33, 1, 16], "0100270104060001093d00070b01000101000c3d000800000501110d0078002e006d006b0076000000000000"),
    ] {
        let mut data: Vec<_> = (0..61).collect();
        let packed = hex::decode(packed).unwrap();
        let mut header = vec![23, 6, 61, 1, 9, packed.len() as u8, 0, 7, 11, 1, 0, 1];
        header.extend(coder);
        header.extend([12, 40, 0, 0]);
        data.extend(packed);
        let (n, c) = seven_mock(&seven_archive(&data, &header));
        let mut reader = Reader::new(&n, c);
        let v = reader.prepare_with_pick(None).await.unwrap();
        assert_eq!(v.name, "x.mkv");
        assert_eq!(contents(&mut reader, &v).await, data[..61]);
    }
}

#[tokio::test]
async fn seven_compression_and_crc_errors() {
    let mut header = vec![1, 4, 6, 0, 1, 9, 5, 0, 7, 11, 1, 0, 1, 3, 3, 1, 1, 12, 20, 0, 0, 5, 1, 17, 13, 0];
    header.extend("x.mkv\0".encode_utf16().flat_map(u16::to_le_bytes));
    header.extend([0, 0]);
    let mut bytes = seven_archive(&[0; 5], &header);
    for msg in ["compressed 7z", "next header CRC", "start header CRC"] {
        let (n, c) = seven_mock(&bytes);
        let err = Reader::new(&n, c).prepare_with_pick(None).await.err().unwrap();
        assert!(err.to_string().contains(msg), "{err}");
        assert_eq!(err.is::<super::reader::Unsupported>(), msg == "compressed 7z");
        if msg == "compressed 7z" {
            *bytes.last_mut().unwrap() ^= 1;
        } else {
            bytes[12] ^= 1;
        }
    }
}

#[test]
fn seven_large_copy_sizes() {
    // Five-byte 7z UINT64, with a high bit in the prefix (5 GiB + 3).
    let size = (5u64 << 30) + 3;
    let encoded = [0xf1, 3, 0, 0, 0x40];
    let mut header = vec![1, 4, 6, 0, 1, 9];
    header.extend(encoded);
    header.extend([0, 7, 11, 1, 0, 1, 1, 0, 12]);
    header.extend(encoded);
    header.extend([0, 8, 10, 1, 0, 0, 0, 0, 0, 0, 5, 1, 17, 13, 0]);
    header.extend("x.mkv\0".encode_utf16().flat_map(u16::to_le_bytes));
    header.extend([0, 0]);
    let entries = super::sevenzip::files(&header, size + 32, &mut Default::default(), None).unwrap();
    assert_eq!(entries[0].folder.size, size);
}

#[tokio::test]
async fn seven_encrypted_headers() {
    // OpenSSL AES-CBC over the two raw streams in seven_encoded_headers.
    // 32 rounds, no salt, zero IV. No CRC, so decoding must catch bad keys.
    for (coder, len, packed) in [
        (
            vec![0x23, 3, 1, 1, 5, 0x5d, 0, 0, 16, 0],
            41,
            "70bd67bf5fed5d32541d7bc8fd40aa84f7d1d48b0bb16c58bd839dcc0120f3793c4a231f7f5f1e0353c802a612667dfe",
        ),
        (vec![0x21, 33, 1, 16], 44, "03f5af0c22e470abd75c6905d99be1af01c1191002743f4447e8dcfabeba2a98075141a6748619b1f3b223043132d1d1"),
    ] {
        let mut data = ebml_fixture(61);
        data.extend(hex::decode(packed).unwrap());
        let mut header = vec![23, 6, 61, 1, 9, 48, 0, 7, 11, 1, 0, 2, 0x24, 6, 241, 7, 1, 1, 5];
        header.extend(coder);
        header.extend([1, 0, 12, len, 40, 0, 0]);
        let bytes = seven_archive(&data, &header);
        for (password, expected) in [(None, "missing"), (Some("wrong"), "incorrect"), (Some("fixtureø"), "")] {
            let (mut n, c) = seven_mock(&bytes);
            n.password = password.map(str::to_owned);
            let mut reader = Reader::new(&n, c);
            let result = reader.prepare_with_pick(None).await;
            if expected.is_empty() {
                let v = result.unwrap();
                assert_eq!(v.name, "x.mkv");
                assert_eq!(contents(&mut reader, &v).await, data[..61]);
            } else {
                let err = result.err().unwrap();
                assert!(
                    err.is::<super::reader::Unsupported>() && err.to_string().contains(&format!("{expected} 7z header password")),
                    "{err}"
                );
            }
        }
    }
}

#[tokio::test]
async fn compressed_sidecars_before_stored_video() {
    // LZMA2 sidecar followed by a separate Copy folder.
    let mut header = vec![1, 4, 6, 0, 2, 9, 5, 4, 0, 7, 11, 2, 0, 1, 0x21, 33, 1, 16, 1, 1, 0, 12, 1, 4, 0, 0, 5, 2, 17, 25, 0];
    header.extend("x.srt\0x.mkv\0".encode_utf16().flat_map(u16::to_le_bytes));
    header.extend([0, 0]);
    let (n, c) = seven_mock(&seven_archive(b"\x01\0\0x\0film", &header));
    let mut reader = Reader::new(&n, c);
    let v = reader.prepare_with_pick(None).await.unwrap();
    assert_eq!(contents(&mut reader, &v).await, b"film");

    let mut rar = b"Rar!\x1a\x07\x01\0".to_vec();
    rar.extend(block(true, 1, 0, &[0]));
    rar.extend(block(true, 2, 2, b"\x03\0\x20\0\x80\x01\0\x05x.nfo"));
    rar.extend(b"abc");
    rar.extend(entry(true, "x.mkv", b"film"));
    let (n, c) = archive(&[rar], 13);
    let mut reader = Reader::new(&n, c);
    let v = reader.prepare_with_pick(None).await.unwrap();
    assert_eq!(contents(&mut reader, &v).await, b"film");
}

#[tokio::test]
async fn rar5_without_password_check() {
    // Reuse the split ciphertext with clear headers and no check record.
    let [a, b] = encrypted_volumes();
    let mut rar = b"Rar!\x1a\x07\x01\0".to_vec();
    rar.extend(block(true, 1, 0, &[0]));
    let mut fields = vec![37, 80, 0, 77, 0, 0, 0, 5];
    fields.extend(b"x.mkv");
    fields.extend([36, 1, 0, 0, 10]);
    fields.extend([3; 16]);
    fields.extend(0..16);
    rar.extend(block(true, 2, 3, &fields));
    rar.extend(&a[a.len() - 37..]);
    rar.extend(&b[b.len() - 43..]);
    for password in ["wrong", "p&ø"] {
        let (mut n, c) = archive(std::slice::from_ref(&rar), 1024);
        n.password = Some(password.into());
        let mut reader = Reader::new(&n, c);
        let result = reader.prepare_with_pick(None).await;
        if password == "wrong" {
            assert!(result.err().unwrap().to_string().contains("incorrect RAR password"));
        } else {
            let v = result.unwrap();
            assert_eq!(contents(&mut reader, &v).await, ebml_fixture(77));
            assert_eq!(reader.fetched, 1);
        }
    }
}

#[test]
fn encrypted_video_signatures() {
    use nzb::Container;
    for (name, head) in [
        ("x.MKV", &b"\x1a\x45\xdf\xa3"[..]),
        ("x.webm", b"\x1a\x45\xdf\xa3"),
        ("x.mp4", b"\0\0\0\x18ftyp"),
        ("x.mov", b"\0\0\0\x08wide"),
        ("x.m4v", b"\0\0\0\x10mdat"),
        ("x.avi", b"RIFF....AVI "),
        ("x.mpeg", b"\0\0\x01\xba"),
        ("x.wmv", b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c"),
        ("x.flv", b"FLV"),
        ("x.ogg", b"OggS"),
    ] {
        let format = Container::from_name(name).unwrap();
        assert!(format.matches(head));
        assert!(!format.matches(&head[..head.len() - 1]));
        assert!(!format.matches(&[0; 16]));
    }
    for (name, start, stride) in [("x.ts", 0, 188), ("x.m2ts", 4, 192)] {
        let format = Container::from_name(name).unwrap();
        let mut head = vec![0; format.probe_len() as usize];
        head[start] = 0x47;
        assert!(!format.matches(&head));
        head[start + stride] = 0x47;
        head[start + 2 * stride] = 0x47;
        assert!(format.matches(&head));
    }
    assert!(Container::from_name("x.bin").is_none());
}
