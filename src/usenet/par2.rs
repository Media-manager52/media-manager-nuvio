//! PAR2 over decoded NZB files. Offsets always refer to yEnc =ypart ranges.
mod gf;
mod md5;
use super::{
    nntp::Client,
    nzb::{File, Nzb},
    yenc::Article,
};
use anyhow::{Context, Result, bail, ensure};
use md5::md5;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    time::Instant,
};

type Id = [u8; 16];
const MAGIC: &[u8; 8] = b"PAR2\0PKT";
const MAIN: &[u8; 16] = b"PAR 2.0\0Main\0\0\0\0";
const DESC: &[u8; 16] = b"PAR 2.0\0FileDesc";
const IFSC: &[u8; 16] = b"PAR 2.0\0IFSC\0\0\0\0";
const RECV: &[u8; 16] = b"PAR 2.0\0RecvSlic";
const MAX_PACKET: usize = 256 * 1024 * 1024;
fn id(b: &[u8]) -> Id {
    b[..16].try_into().unwrap()
}
fn word(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn long(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

#[derive(Default)]
struct Member {
    name: String,
    size: u64,
    hash: Id,
    hash16k: Id,
    checks: Vec<(Id, u32)>,
}
impl Member {
    fn valid(&self, i: usize, data: &[u8]) -> bool {
        self.checks.get(i).is_some_and(|&(hash, crc)| crc32fast::hash(data) == crc && md5(data) == hash)
    }
}
struct Recovery {
    file: usize,
    segment: usize,
    offset: u64,
    len: usize,
    exp: u32,
    hash: Id,
}
#[derive(Default)]
struct Par2Set {
    size: usize,
    order: Vec<Id>,
    files: BTreeMap<Id, Member>,
    recovery: Vec<Recovery>,
}
impl Par2Set {
    fn metadata(&mut self, kind: &[u8], b: &[u8]) {
        match kind {
            k if k == MAIN && b.len() >= 12 => {
                let size = long(b);
                let n = word(&b[8..]) as usize;
                if size > 0 && size.is_multiple_of(4) && size <= MAX_PACKET as u64 - 68 && n <= (b.len() - 12) / 16 {
                    self.size = size as usize;
                    // Main already specifies the on-disk recovery order.
                    self.order = b[12..].as_chunks::<16>().0[..n].to_vec();
                }
            }
            k if k == DESC && b.len() > 56 => {
                let f = self.files.entry(id(b)).or_default();
                f.hash = id(&b[16..]);
                f.hash16k = id(&b[32..]);
                f.size = long(&b[48..]);
                f.name = String::from_utf8_lossy(&b[56..]).trim_end_matches('\0').to_owned();
            }
            k if k == IFSC && b.len() >= 16 && (b.len() - 16).is_multiple_of(20) => {
                self.files.entry(id(b)).or_default().checks = b[16..].as_chunks::<20>().0.iter().map(|p| (id(p), word(&p[16..]))).collect();
            }
            _ => {}
        }
    }
    fn target(&self, name: &str) -> Option<Id> {
        self.order.iter().copied().find(|key| self.files.get(key).is_some_and(|f| matches_name(&f.name, name)))
    }
    fn complete(&self) -> bool {
        self.size > 0
            && !self.order.is_empty()
            && self.order.iter().all(|key| {
                self.files.get(key).is_some_and(|f| !f.name.is_empty() && f.size.div_ceil(self.size as u64) == f.checks.len() as u64)
            })
    }
}
fn matches_name(a: &str, b: &str) -> bool {
    a.rsplit(['/', '\\']).next().unwrap_or(a).eq_ignore_ascii_case(b)
}

// One decoded article per stream. Estimate a jump over a recovery body,
// then correct the estimate against the actual ranges (never NZB @bytes).
struct Stream<'a> {
    client: &'a Client,
    file: &'a File,
    index: usize,
    current: Option<Article>,
    fetched: usize,
    providers: BTreeSet<String>,
}
impl<'a> Stream<'a> {
    fn new(client: &'a Client, file: &'a File, index: usize) -> Self {
        Self { client, file, index, current: None, fetched: 0, providers: BTreeSet::new() }
    }
    async fn article(&mut self, id: &str) -> Result<Article> {
        let (a, provider) = self.client.article(id).await?;
        self.fetched += 1;
        self.providers.insert(provider.to_owned());
        Ok(a)
    }
    async fn seek(&mut self, pos: u64) -> Result<()> {
        if self.current.as_ref().is_some_and(|a| (a.start..a.end).contains(&pos)) {
            return Ok(());
        }
        let mut lo = self.index;
        let mut hi = self.file.segments.list.len();
        if let Some(a) = &self.current {
            if pos < a.start {
                lo = 0;
                hi = self.index;
            } else {
                lo += 1;
            }
            // Adjacent reads must not overshoot when part sizes vary.
            self.index = if pos == a.end { lo } else { ((pos / a.data.len() as u64) as usize).min(hi) };
        }
        while lo < hi {
            self.index = self.index.clamp(lo, hi - 1);
            let seg = &self.file.segments.list[self.index];
            self.current = None;
            let a = match self.article(&seg.id).await {
                Ok(a) => a,
                // The first input article can itself be the requested erasure.
                // Probe forward, still requiring an exact yEnc range match.
                Err(_) if pos > 0 && self.index == lo && lo + 1 < hi => {
                    lo += 1;
                    self.index = lo;
                    continue;
                }
                Err(err) => return Err(err),
            };
            if pos < a.start {
                hi = self.index;
                if lo == hi {
                    self.current = Some(a);
                    bail!("gap before decoded byte range");
                }
            } else if pos >= a.end {
                lo = self.index + 1;
                self.index = lo;
            } else {
                self.current = Some(a);
                return Ok(());
            }
        }
        bail!("missing decoded byte {pos}")
    }
    async fn read(&mut self, mut pos: u64, n: usize) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        while data.len() < n {
            self.seek(pos).await?;
            let a = self.current.as_ref().unwrap();
            let start = (pos - a.start) as usize;
            let take = (n - data.len()).min(a.data.len() - start);
            data.extend_from_slice(&a.data[start..start + take]);
            pos += take as u64;
        }
        Ok(data)
    }
    // Scan through junk or unavailable articles, retaining a possible
    // partial magic at the end of each decoded article.
    async fn magic(&mut self, mut pos: u64) -> Option<(u64, usize)> {
        loop {
            if self.seek(pos).await.is_err() {
                if let Some(a) = &self.current
                    && pos < a.start
                {
                    pos = a.start;
                    continue;
                }
                self.current = None;
                loop {
                    self.index += 1;
                    let seg = self.file.segments.list.get(self.index)?;
                    if let Ok(a) = self.article(&seg.id).await {
                        pos = pos.max(a.start);
                        self.current = Some(a);
                        break;
                    }
                }
                continue;
            }
            let a = self.current.as_ref()?;
            let bytes = &a.data[(pos - a.start) as usize..];
            if let Some(i) = bytes.windows(8).position(|w| w == MAGIC) {
                return Some((pos + i as u64, self.index));
            }
            let end = a.end;
            let partial = (1..=7.min(bytes.len())).rev().find(|&n| bytes.ends_with(&MAGIC[..n]));
            if let Some(n) = partial {
                let start = end - n as u64;
                let segment = self.index;
                if self.read(start, 8).await.is_ok_and(|v| v == MAGIC) {
                    return Some((start, segment));
                }
            }
            pos = end;
        }
    }
}

async fn payload(client: &Client, nzb: &Nzb, set: Id, r: &Recovery) -> Result<Vec<u8>> {
    let mut stream = Stream::new(client, &nzb.files[r.file], r.segment);
    let mut packet = stream.read(r.offset - 68, r.len + 68).await?;
    ensure!(id(&packet[32..]) == set && word(&packet[64..]) == r.exp && md5(&packet[32..]) == r.hash, "bad recovery packet MD5");
    Ok(packet.split_off(68))
}

type Sets = BTreeMap<Id, Par2Set>;
fn volumes(nzb: &Nzb) -> Vec<(usize, &File)> {
    let mut volumes: Vec<_> = nzb.files.iter().enumerate().filter(|(_, f)| f.kind() == "par2").collect();
    volumes.sort_by_key(|(_, f)| f.segments.list.iter().map(|s| s.bytes as u128).sum::<u128>());
    volumes
}

pub(super) const PREFIX: usize = 16 * 1024;
pub(super) fn hash16k(mut data: Vec<u8>) -> Id {
    data.resize(PREFIX, 0);
    md5(&data)
}

pub(super) struct Description {
    pub file_id: Id,
    pub name: String,
    pub size: u64,
    pub hash16k: Id,
}

impl Par2Set {
    fn described(&self) -> bool {
        !self.order.is_empty() && self.order.iter().all(|id| self.files.get(id).is_some_and(|f| !f.name.is_empty()))
    }
}

pub(super) async fn index(nzb: &Nzb, client: &Client, fetched: &mut usize, providers: &mut BTreeSet<String>) -> Vec<Description> {
    let mut sets = Sets::new();
    for (i, file) in volumes(nzb) {
        let mut stream = Stream::new(client, file, 0);
        scan(&mut stream, i, &mut sets, Scan::Index).await;
        *fetched += stream.fetched;
        providers.append(&mut stream.providers);
        if let Some(set) = sets.values().find(|set| set.described()) {
            return set
                .order
                .iter()
                .map(|&file_id| {
                    let f = &set.files[&file_id];
                    Description { file_id, name: f.name.clone(), size: f.size, hash16k: f.hash16k }
                })
                .collect();
        }
    }
    Vec::new()
}

enum Scan<'a> {
    Index,
    Recovery(Option<&'a str>),
}

async fn scan(stream: &mut Stream<'_>, file: usize, sets: &mut Sets, mode: Scan<'_>) -> Option<(Id, Vec<u8>, u32)> {
    let mut pos = 0;
    while let Some((start, segment)) = stream.magic(pos).await {
        pos = start + 1;
        let Ok(header) = stream.read(start, 64).await else { continue };
        let len = long(&header[8..]) as usize;
        if len < 64 || !len.is_multiple_of(4) || start.checked_add(len as u64).is_none() {
            continue;
        }
        let key = id(&header[32..]);
        let kind = &header[48..];
        let hash = id(&header[16..]);
        if matches!(mode, Scan::Index) && kind != MAIN && kind != DESC {
            // Skip by decoded packet length, including the recovery exponent.
            pos = start + len as u64;
            continue;
        }
        if len > MAX_PACKET {
            continue;
        }
        if kind == RECV && len >= 72 {
            let Scan::Recovery(stop_for) = mode else { unreachable!() };
            let Ok(e) = stream.read(start + 64, 4).await else { continue };
            let exp = word(&e);
            let set = sets.entry(key).or_default();
            let r = Recovery { file, segment, offset: start + 68, len: len - 68, exp, hash };
            let needed = stop_for.is_some_and(|name| set.complete() && set.target(name).is_some() && set.size == r.len);
            // Validate immediately if already in memory, otherwise defer
            // until selected. A check only counts indexed exponents.
            if needed || stream.current.as_ref().is_some_and(|a| a.end >= start + len as u64) {
                let Ok(data) = stream.read(r.offset, r.len).await else { continue };
                if md5(&[&header[32..], &e, &data].concat()) != hash {
                    continue;
                }
                if needed {
                    return Some((key, data, exp));
                }
            }
            set.recovery.push(r);
        } else if kind == MAIN || kind == DESC || kind == IFSC {
            let Ok(body) = stream.read(start + 64, len - 64).await else { continue };
            if md5(&[&header[32..], &body].concat()) != hash {
                continue;
            }
            let set = sets.entry(key).or_default();
            set.metadata(kind, &body);
            if matches!(mode, Scan::Index) && set.described() {
                break;
            }
        } else if kind != b"PAR 2.0\0Creator\0" {
            continue;
        }
        pos = start + len as u64;
    }
    None
}

pub(super) async fn run(nzb: &Nzb, client: &Client, needle: &str, repair: Option<(usize, &str)>, reference: Option<&str>) -> Result<Value> {
    let start = Instant::now();
    let mut candidates =
        nzb.files.iter().filter(|f| f.kind() != "par2" && f.name().to_ascii_lowercase().contains(&needle.to_ascii_lowercase()));
    let name = candidates.next().context("no matching NZB file")?.name();
    ensure!(candidates.next().is_none(), "ambiguous NZB file substring");
    let volumes = volumes(nzb);
    let mut sets = Sets::new();
    let mut selected = None;
    let mut tried = BTreeSet::new();
    'volumes: for (i, file) in volumes {
        let mut stream = Stream::new(client, file, 0);
        selected = scan(&mut stream, i, &mut sets, Scan::Recovery(repair.map(|_| name))).await;
        if selected.is_some() {
            break;
        }
        if repair.is_some() {
            // Recovery headers may precede the last required metadata.
            for (&key, set) in &sets {
                if !set.complete() || set.target(name).is_none() {
                    continue;
                }
                for r in &set.recovery {
                    if r.len == set.size
                        && tried.insert((r.file, r.offset))
                        && let Ok(data) = payload(client, nzb, key, r).await
                    {
                        selected = Some((key, data, r.exp));
                        break 'volumes;
                    }
                }
            }
        }
    }
    let (&key, set) = sets
        .iter()
        .find(|(k, s)| selected.as_ref().is_none_or(|x| x.0 == **k) && s.complete() && s.target(name).is_some())
        .context("no complete PAR2 set for target (check Main, FileDesc and IFSC)")?;
    let target = set.target(name).unwrap();
    let member = &set.files[&target];
    let mut local = reference.map(fs::File::open).transpose()?;
    if let Some(f) = &local {
        ensure!(f.metadata()?.len() == member.size, "reference size mismatch");
    }
    let Some((index, out)) = repair else {
        let mut verified = None;
        if let Some(f) = &mut local {
            let mut count = 0;
            for i in 0..member.checks.len() {
                let mut data = vec![0; set.size];
                f.read_exact(&mut data[..slice_len(member, set.size, i)])?;
                count += usize::from(member.valid(i, &data));
            }
            verified = Some(count);
        }
        let files = set
            .order
            .iter()
            .map(|id| {
                let f = &set.files[id];
                json!({"file_id":hex::encode(id),"name":f.name,"size":f.size,"md5":hex::encode(f.hash),"slices":f.checks.len()})
            })
            .collect::<Vec<_>>();
        let exps = set.recovery.iter().filter(|r| r.len == set.size).map(|r| r.exp).collect::<BTreeSet<_>>();
        return Ok(json!({"set_id":hex::encode(key),"slice_size":set.size,"files":files,"target":name,
            "verified_slices":verified,"recovery_slices":exps.len(),"recovery_exponents":exps,"recovery_count_is_indexed":true}));
    };
    ensure!(index < member.checks.len(), "slice index out of range");
    let (.., data, e) = selected.context("insufficient valid recovery slices: need 1, got 0")?;
    let total: usize = set.order.iter().map(|id| set.files[id].checks.len()).sum();
    ensure!(total <= 32768, "PAR2 supports at most 32768 input slices");
    let base: usize = set.order.iter().take_while(|&&id| id != target).map(|id| set.files[id].checks.len()).sum();
    let mut solver = gf::Solver::new(vec![base + index]);
    solver.add(e, data);
    let mut expected = None;
    let mut j = 0;
    for &id in &set.order {
        let f = &set.files[&id];
        let mut source = if id == target { local.take() } else { None };
        let mut stream = if source.is_none() {
            let file = nzb.files.iter().find(|file| matches_name(&f.name, file.name())).context("PAR2 member missing from NZB")?;
            Some(Stream::new(client, file, 0))
        } else {
            None
        };
        for i in 0..f.checks.len() {
            let len = slice_len(f, set.size, i);
            let missing = j == base + index;
            let mut data = vec![0; set.size];
            if let Some(file) = &mut source {
                file.read_exact(&mut data[..len])?;
                if missing {
                    expected = Some(data[..len].to_vec());
                }
            } else if !missing {
                data = stream.as_mut().unwrap().read((i * set.size) as u64, len).await?;
                data.resize(set.size, 0);
            }
            if !missing {
                ensure!(f.valid(i, &data), "input checksum mismatch in {} slice {i}", f.name);
                solver.present(j, &data);
            }
            j += 1;
        }
    }
    let mut result = solver.solve()?.remove(0);
    ensure!(member.valid(index, &result), "reconstructed slice failed IFSC MD5/CRC32");
    result.truncate(slice_len(member, set.size, index));
    let mut output = fs::File::create_new(out)?;
    if let Err(err) = output.write_all(&result) {
        drop(output);
        let _ = fs::remove_file(out);
        return Err(err.into());
    }
    Ok(json!({"slice_index":index,"md5_ok":true,"crc32_ok":true,"bytes":result.len(),"recovery_slices_used":1,
        "recovery_exponent":e,"elapsed_ms":start.elapsed().as_millis(),"equal":expected.map(|v|v==result)}))
}
fn slice_len(file: &Member, size: usize, i: usize) -> usize {
    (file.size - (i * size) as u64).min(size as u64) as usize
}

#[cfg(test)]
mod tests;
