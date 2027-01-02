use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
#[derive(Clone)]
pub struct Article {
    pub start: u64,
    pub end: u64,
    pub total: u64,
    pub data: Bytes,
    pub name: String,
    pub file_crc: Option<u32>,
}
fn field<'a>(s: &'a str, k: &str) -> Option<&'a str> {
    s.split_ascii_whitespace().find_map(|v| v.strip_prefix(k))
}
fn num(s: &str, k: &str) -> Result<u64> {
    Ok(field(s, k).context("missing yEnc field")?.parse()?)
}

pub fn decode(body: &[u8]) -> Result<Article> {
    let mut lines = body.split(|&b| b == 10).map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    let head = String::from_utf8_lossy(lines.find(|l| l.starts_with(b"=ybegin ")).context("missing ybegin")?);
    let (h, name) = head.split_once(" name=").context("missing yEnc name")?;
    let multipart = field(h, "part=").is_some();
    let total = if multipart {
        // Multipart posts sometimes carry a bogus size=; =ypart is authoritative.
        field(h, "size=").and_then(|v| v.parse().ok()).unwrap_or(0)
    } else {
        num(h, "size=")?
    };
    ensure!(num(h, "line=")? > 0, "invalid line length");
    let (start, end) = if multipart {
        let p = std::str::from_utf8(lines.next().context("missing ypart")?)?;
        ensure!(p.starts_with("=ypart "), "expected ypart");
        (num(p, "begin=")?.checked_sub(1).context("invalid begin")?, num(p, "end=")?)
    } else {
        (0, total)
    };
    if multipart {
        // Some posters write a random size= in =ybegin; =ypart is authoritative.
        ensure!(start < end, "invalid yEnc range");
    } else {
        ensure!(start < end && end == total, "invalid yEnc range");
    }
    let mut data = Vec::new();
    for l in lines {
        if l.starts_with(b"=yend ") {
            let tail = std::str::from_utf8(l)?;
            ensure!(data.len() as u64 == end - start && num(tail, "size=")? == end - start, "yEnc size mismatch");
            let checksum = |key| field(tail, key).map(|v| u32::from_str_radix(v, 16)).transpose();
            let file_crc = checksum("crc32=")?;
            let part_crc = checksum("pcrc32=")?;
            // On a multipart article a crc32 present in =yend covers the whole file.
            let whole_file = multipart;
            for expected in [part_crc, file_crc.filter(|_| !whole_file)].into_iter().flatten() {
                ensure!(crc32fast::hash(&data) == expected, "yEnc CRC32 mismatch");
            }
            return Ok(Article { start, end, total, data: data.into(), name: name.into(), file_crc: file_crc.filter(|_| whole_file) });
        }
        let mut it = l.iter().copied();
        while let Some(b) = it.next() {
            let v = if b == 61 { it.next().context("broken yEnc escape")?.wrapping_sub(64) } else { b };
            data.push(v.wrapping_sub(42));
        }
        ensure!(data.len() as u64 <= end - start, "oversized yEnc part");
    }
    bail!("missing yend")
}
