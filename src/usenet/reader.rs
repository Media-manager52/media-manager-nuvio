use super::{
    nntp::Client,
    nzb::{self, Nzb},
    par2, rar, rar_crypto, sevenzip,
    yenc::Article,
};
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use futures::{StreamExt, stream};
use hashlink::LinkedHashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Extent {
    file: usize,
    // First decoded segment length lets a fresh reader seek without probing headers.
    stride: u64,
    base: u64,
    len: u64,
    total: u64,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Video {
    stored: bool,
    cipher: Option<rar_crypto::Cipher>,
    pub name: String,
    pub size: u64,
    pub parts: Vec<Extent>,
}
// Keep part CRCs after eviction so even out-of-order reads can verify
// the file CRC once every article has been read in full.
#[derive(Default)]
struct Checksums {
    expected: Option<u32>,
    parts: BTreeMap<usize, (u32, u64)>,
}
impl Checksums {
    fn record(&mut self, i: usize, count: usize, a: &Article) -> Result<()> {
        self.expected = a.file_crc.or(self.expected);
        self.parts.insert(i, (crc32fast::hash(&a.data), a.data.len() as u64));
        if let Some(expected) = self.expected
            && self.parts.len() == count
        {
            let mut file = crc32fast::Hasher::new();
            for &(crc, len) in self.parts.values() {
                file.combine(&crc32fast::Hasher::new_with_initial_len(crc, len));
            }
            ensure!(file.finalize() == expected, "multipart file CRC32 mismatch");
        }
        Ok(())
    }
}
#[derive(Debug)]
pub(super) struct EpisodeMissing;
impl std::fmt::Display for EpisodeMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("episode missing")
    }
}
impl std::error::Error for EpisodeMissing {}

#[derive(Debug)]
pub(super) struct Unsupported(pub &'static str);
impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Unsupported {}

#[derive(Default)]
struct Groups {
    direct: Vec<usize>,
    seven: BTreeMap<String, Vec<(usize, usize)>>,
    sets: BTreeMap<String, Vec<(usize, usize)>>,
}
impl Groups {
    fn add(&mut self, f: usize, name: &str) {
        if nzb::video(name) {
            self.direct.push(f);
        } else if let Some((key, n)) = nzb::volume(name) {
            self.sets.entry(key).or_default().push((n, f));
        } else if let Some((key, n)) = sevenzip::volume(name) {
            self.seven.entry(key).or_default().push((n, f));
        }
    }

    fn incomplete(&self, nzb: &Nzb) -> bool {
        if self.direct.is_empty() && self.seven.is_empty() && self.sets.is_empty() {
            return true;
        }
        self.seven.values().chain(self.sets.values()).any(|set| {
            let mut parts = set.clone();
            parts.sort_unstable();
            let (first, f) = parts[0];
            // Old-style .r00 requires a preceding .rar, while .part01.rar starts a set.
            first > 1
                || (first == 1 && nzb.files[f].name().to_ascii_lowercase().ends_with(".r00"))
                || parts.windows(2).any(|pair| pair[1].0 - pair[0].0 > 1)
        })
    }
}

pub struct Reader<N> {
    nzb: N,
    client: Arc<Client>,
    cache: LinkedHashMap<(usize, usize), Article>,
    ranges: BTreeMap<(usize, usize), (u64, u64)>,
    checksums: BTreeMap<usize, Checksums>,
    used: usize,
    cache_limit: usize,
    mapped: Option<Vec<Video>>,
    pub(super) recovered: BTreeMap<usize, String>,
    pub fetched: usize,
    pub providers: BTreeSet<String>,
}
impl<'a> Reader<&'a Nzb> {
    pub fn new(nzb: &'a Nzb, client: Client) -> Self {
        Self::shared(nzb, Arc::new(client), 256 * 1024 * 1024)
    }
}

impl<N: std::ops::Deref<Target = Nzb> + Clone> Reader<N> {
    pub(super) fn shared(nzb: N, client: Arc<Client>, cache_limit: usize) -> Self {
        Self {
            nzb,
            client,
            cache: LinkedHashMap::new(),
            ranges: BTreeMap::new(),
            checksums: BTreeMap::new(),
            used: 0,
            cache_limit,
            mapped: None,
            recovered: BTreeMap::new(),
            fetched: 0,
            providers: BTreeSet::new(),
        }
    }
    pub(super) fn fresh(&self) -> Self {
        Self::shared(self.nzb.clone(), self.client.clone(), self.cache_limit)
    }

    fn cached(&mut self, f: usize, i: usize) -> Option<Article> {
        self.cache.to_back(&(f, i)).cloned()
    }

    fn cache_article(&mut self, key: (usize, usize), article: Article) {
        self.used += article.data.len();
        if let Some(old) = self.cache.insert(key, article) {
            self.used -= old.data.len();
        }
        while self.used > self.cache_limit || self.cache.len() > 4096 {
            self.used -= self.cache.pop_front().unwrap().1.data.len();
        }
    }

    async fn fetch(&mut self, f: usize, i: usize) -> Result<Article> {
        if let Some(a) = self.cached(f, i) {
            return Ok(a);
        }
        let (a, p) = self.client.article(&self.nzb.files[f].segments.list[i].id).await?;
        self.record(f, i, a, p.to_owned())
    }
    fn record(&mut self, f: usize, i: usize, a: Article, p: String) -> Result<Article> {
        let key = (f, i);
        let segments = &self.nzb.files[f].segments.list;
        self.providers.insert(p);
        self.fetched += 1;
        ensure!(i != 0 || a.start == 0, "incomplete yEnc file");
        if i > 0
            && let Some(&(_, end)) = self.ranges.get(&(f, i - 1))
        {
            ensure!(end == a.start, "non-contiguous yEnc segments");
        }
        if let Some(&(start, _)) = self.ranges.get(&(f, i + 1)) {
            ensure!(start == a.end, "non-contiguous yEnc segments");
        }
        if let Some(&old) = self.ranges.get(&key) {
            ensure!(old == (a.start, a.end), "yEnc range changed");
        }
        self.checksums.entry(f).or_default().record(i, segments.len(), &a)?;
        self.ranges.insert(key, (a.start, a.end));
        self.cache_article(key, a.clone());
        Ok(a)
    }
    // The NZB reports wire bytes, sometimes zero or understated. Resolve
    // the boundary lazily, keeping the decoded end even after cache eviction.
    async fn volume_end(&mut self, f: usize) -> Result<u64> {
        let last = self.nzb.files[f].segments.list.len() - 1;
        if let Some(&(_, end)) = self.ranges.get(&(f, last)) {
            return Ok(end);
        }
        Ok(self.fetch(f, last).await?.end)
    }

    async fn scan(&mut self, f: usize) -> Result<(Vec<rar::Part>, u64)> {
        let first = self.fetch(f, 0).await?;
        let segments = &self.nzb.files[f].segments.list;
        let mut total =
            if segments.len() == 1 { first.end } else { segments.iter().try_fold(0u64, |sum, s| sum.checked_add(s.bytes)).unwrap_or(0) };
        let mut window = first.data;
        let mut pos = 0;
        let mut scanner = rar::Scanner::default();
        let mut files = vec![];
        loop {
            if pos >= total {
                total = self.volume_end(f).await?;
                ensure!(pos <= total, "RAR scan outside volume");
                if pos == total {
                    break;
                }
            }
            if window.is_empty() {
                // The wire bound may extend beyond EOF on archives without an end block.
                match self.chunk(f, pos).await? {
                    Some(bytes) => window = bytes,
                    None => break,
                }
            }
            let (block, len) = loop {
                match scanner.next(&window, self.nzb.password.as_deref()).await {
                    Err(e) if e.is::<rar::Truncated>() && window.len() < 2 * 1024 * 1024 => {
                        let next_at = pos.checked_add(window.len() as u64).context("RAR header overflow")?;
                        if next_at >= total {
                            total = self.volume_end(f).await?;
                            ensure!(next_at < total, "truncated RAR header");
                        }
                        let next = self.chunk(f, next_at).await?.context("truncated RAR header")?;
                        window = Bytes::from([&window[..], &next[..]].concat());
                    }
                    result => break result?,
                }
            };
            let base = pos.checked_add(len).context("RAR header overflow")?;
            let (kind, packed, split_after) = match block {
                rar::Block::End => break,
                rar::Block::Skip(kind, n) => (kind, n, false),
                rar::Block::File(mut part) => {
                    part.offset = base;
                    let info = (if scanner.is_five() { 2 } else { 0x74 }, part.packed, part.after);
                    files.push(part);
                    info
                }
            };
            if base > total || packed > total - base {
                total = self.volume_end(f).await?;
            }
            ensure!(
                base <= total && packed <= total - base,
                "RAR payload outside volume (volume={} file_index={f} pos={pos} block_type={kind:#x} header={len} packed={packed} total={total})",
                nzb::volume(self.nzb.files[f].name()).unwrap().1
            );
            // A split file continues in the next volume. Its trailing service
            // records (quick-open, recovery) cannot add another file extent.
            if split_after {
                break;
            }
            let end = base + packed;
            window = window.slice((end - pos).min(window.len() as u64) as usize..);
            pos = end;
        }
        Ok((files, total))
    }

    fn merge(&mut self, mut worker: Self) {
        self.fetched += worker.fetched;
        self.providers.append(&mut worker.providers);
        self.ranges.append(&mut worker.ranges);
        self.checksums.append(&mut worker.checksums);
        for (key, article) in worker.cache {
            self.cache_article(key, article);
        }
    }

    pub async fn prepare(&mut self) -> Result<Video> {
        self.prepare_with_pick(std::env::var("USENET_POC_PICK").ok().as_deref()).await
    }

    pub(super) async fn prepare_episode(&mut self, season: u16, episode: u16) -> Result<Video> {
        use crate::altmount::files::{episodes_in, stem};
        let videos = self.map_files().await?;
        let mut numbered = false;
        let pick = videos
            .iter()
            .filter(|v| nzb::video(&v.name))
            .filter(|v| {
                let numbers = episodes_in(stem(&v.name));
                numbered |= !numbers.is_empty();
                numbers.iter().any(|&(s, e, _)| (s, e) == (season, episode))
            })
            .max_by_key(|v| v.size)
            .map(|v| v.name.clone());
        ensure!(!numbered || pick.is_some(), EpisodeMissing);
        self.mapped = Some(videos);
        self.prepare_with_pick(pick.as_deref()).await
    }

    pub(super) async fn prepare_with_pick(&mut self, pick: Option<&str>) -> Result<Video> {
        if self.mapped.is_none() {
            self.mapped = Some(self.map_files().await?);
        }
        let files_found = self.mapped.as_ref().unwrap();
        let video = if let Some(pick) = pick {
            let pattern = pick.to_lowercase();
            files_found
                .iter()
                .filter(|v| v.name.to_lowercase().contains(&pattern))
                .max_by_key(|v| v.size)
                .context("no file matches USENET_POC_PICK")?
        } else {
            files_found
                .iter()
                .filter(|v| nzb::video(&v.name))
                .max_by_key(|v| v.size)
                .context(Unsupported("no video found in NZB, RAR or 7z files"))?
        };
        Self::validate(video)?;
        let video = video.clone();
        if video.cipher.is_some()
            && let Some(format) = nzb::Container::from_name(&video.name)
        {
            let mut head = Vec::new();
            self.read(&video, 0, video.size.min(format.probe_len()), |bytes| {
                head.extend_from_slice(bytes);
                Ok(())
            })
            .await?;
            if !format.matches(&head) {
                let first = video.parts.first().context("missing encrypted video data")?;
                let name = self.recovered.get(&first.file).map_or_else(|| self.nzb.files[first.file].name(), String::as_str);
                bail!(Unsupported(if sevenzip::volume(name).is_some() {
                    "incorrect 7z password or invalid video data"
                } else {
                    "incorrect RAR password or invalid video data"
                }));
            }
        }
        Ok(video)
    }

    fn validate(video: &Video) -> Result<()> {
        ensure!(video.stored, Unsupported("compressed RAR or unknown size (only STORE supported)"));
        let packed = video.parts.iter().try_fold(0u64, |sum, e| sum.checked_add(e.len)).context("RAR size overflow")?;
        if video.cipher.is_some() {
            ensure!(packed.is_multiple_of(16) && video.size <= packed && packed - video.size <= 16, "invalid encrypted RAR STORE size");
        } else {
            ensure!(video.size == packed, "inconsistent RAR STORE size");
        }
        Ok(())
    }

    async fn prefix(&mut self, f: usize) -> Result<([u8; 16], Option<u64>)> {
        let count = self.nzb.files[f].segments.list.len();
        let mut bytes = Vec::with_capacity(par2::PREFIX);
        for i in 0..count {
            let a = self.fetch(f, i).await?;
            bytes.extend_from_slice(&a.data[..a.data.len().min(par2::PREFIX - bytes.len())]);
            if bytes.len() == par2::PREFIX || i + 1 == count {
                // Multipart ybegin size can be bogus. Only trust the final ypart.
                return Ok((par2::hash16k(bytes), (i + 1 == count).then_some(a.end)));
            }
        }
        bail!("empty NZB file")
    }

    async fn recover_names(&mut self, other: Vec<usize>) {
        let index = par2::index(&self.nzb, &self.client, &mut self.fetched, &mut self.providers).await;
        if index.is_empty() {
            return;
        }
        let (nzb, client) = (self.nzb.clone(), self.client.clone());
        let mut pending = stream::iter(other)
            .map(move |f| {
                let mut worker = Self::shared(nzb.clone(), client.clone(), 8 << 20);
                async move {
                    let result = worker.prefix(f).await;
                    (f, worker, result)
                }
            })
            .buffer_unordered(8);
        // Reject ambiguity in both directions, independent of fetch order.
        let mut matches = BTreeMap::new();
        while let Some((f, worker, result)) = pending.next().await {
            self.merge(worker);
            let Ok((hash, size)) = result else { continue };
            let mut candidates = index.iter().filter(|d| d.hash16k == hash && size.is_none_or(|n| d.size == n));
            if let Some(d) = candidates.next()
                && candidates.next().is_none()
            {
                matches.entry(d.file_id).and_modify(|slot| *slot = None).or_insert(Some((f, d.name.clone())));
            }
        }
        self.recovered = matches.into_values().flatten().collect();
    }

    async fn map_files(&mut self) -> Result<Vec<Video>> {
        let mut files_found = vec![];
        let nzb = self.nzb.clone();
        let mut groups = Groups::default();
        let mut other = Vec::new();
        for (f, file) in nzb.files.iter().enumerate() {
            let name = file.name();
            if nzb::kind(name) == "other" {
                other.push(f);
            } else {
                groups.add(f, name);
            }
        }
        if !other.is_empty() && groups.incomplete(&nzb) {
            self.recover_names(other).await;
            for (&f, name) in &self.recovered {
                groups.add(f, name);
            }
            groups.direct.sort_unstable();
        }
        let Groups { direct, mut seven, sets } = groups;
        for set in seven.values_mut() {
            set.sort_unstable();
            ensure!(set.iter().enumerate().all(|(i, &(n, _))| n == i + 1), "missing or duplicate 7z volume");
        }
        let probes = direct
            .iter()
            .chain(seven.values().flatten().map(|(_, f)| f))
            .flat_map(|&f| {
                let last = nzb.files[f].segments.list.len() - 1;
                std::iter::once((f, 0)).chain((last != 0).then_some((f, last)))
            })
            .filter(|key| !self.ranges.contains_key(key))
            .collect::<Vec<_>>();
        let client = self.client.clone();
        let mut pending = stream::iter(probes)
            .map(|(f, i)| {
                let id = &nzb.files[f].segments.list[i].id;
                let client = &client;
                async move { (f, i, client.article(id).await) }
            })
            .buffer_unordered(64);
        while let Some((f, i, result)) = pending.next().await {
            let (article, provider) = result?;
            self.record(f, i, article, provider.to_owned())?;
        }
        // Keep NZB order for equal-size candidates regardless of completion order.
        for f in direct {
            let file = &nzb.files[f];
            let end = self.ranges[&(f, file.segments.list.len() - 1)].1;
            ensure!(end > 0, "empty video file");
            files_found.push(Video {
                stored: true,
                cipher: None,
                name: self.recovered.get(&f).cloned().unwrap_or_else(|| file.name().into()),
                size: end,
                parts: vec![Extent { file: f, stride: self.ranges[&(f, 0)].1, base: 0, len: end, total: end }],
            });
        }
        for mut set in sets.into_values() {
            set.sort_unstable();
            for (i, &(n, _)) in set.iter().enumerate() {
                ensure!(n == set[0].0.checked_add(i).context("RAR volume number overflow")?, "missing RAR volume");
            }
            // Independent windows and caches per volume, one shared provider pool.
            // Merge caches immediately so one slow volume cannot stall new
            // scans. Only metadata needs reordering for split assembly.
            let (nzb, client) = (self.nzb.clone(), self.client.clone());
            let mut scans = stream::iter(set)
                .map(move |(number, f)| {
                    let mut worker = Self::shared(nzb.clone(), client.clone(), 8 * 1024 * 1024);
                    async move {
                        let result = worker.scan(f).await;
                        (worker, number, f, result)
                    }
                })
                .buffer_unordered(64);
            let mut scanned = BTreeMap::new();
            while let Some((worker, number, f, result)) = scans.next().await {
                self.merge(worker);
                scanned.insert(number, (f, result?));
            }
            let mut open: Option<Video> = None;
            for (f, (files, total)) in scanned.into_values() {
                ensure!(open.is_none() || !files.is_empty(), "missing RAR split continuation");
                for p in files {
                    ensure!(p.before == open.is_some(), "incomplete RAR split sequence");
                    let mut file = if let Some(file) = open.take() {
                        ensure!(file.name == p.name && file.size == p.size && file.stored == p.stored, "inconsistent RAR split metadata");
                        ensure!(file.cipher.is_some() == p.cipher.is_some(), "inconsistent RAR encryption");
                        file
                    } else {
                        Video { name: p.name, size: p.size, stored: p.stored, cipher: p.cipher, parts: vec![] }
                    };
                    file.parts.push(Extent { file: f, stride: self.ranges[&(f, 0)].1, base: p.offset, len: p.packed, total });
                    if p.after {
                        open = Some(file);
                    } else {
                        files_found.push(file);
                    }
                }
            }
            ensure!(open.is_none(), "missing final RAR split part");
        }
        for set in seven.into_values() {
            let mut parts = vec![];
            let mut size = 0u64;
            for (_, file) in set {
                let total = self.volume_end(file).await?;
                size = size.checked_add(total).context("7z size overflow")?;
                parts.push(Extent { file, stride: self.ranges[&(file, 0)].1, base: 0, len: total, total });
            }
            let archive = Video { stored: true, cipher: None, name: String::new(), size, parts };
            files_found.extend(self.map_seven(&archive).await?);
        }
        Ok(files_found)
    }

    async fn archive_bytes(&mut self, archive: &Video, offset: u64, len: u64) -> Result<Vec<u8>> {
        let mut data = Vec::with_capacity(len as usize);
        self.read_raw(archive, offset, len, |chunk| {
            data.extend_from_slice(chunk);
            Ok(())
        })
        .await?;
        Ok(data)
    }

    async fn map_seven(&mut self, archive: &Video) -> Result<Vec<Video>> {
        let (limit, len, crc) = sevenzip::start(&self.archive_bytes(archive, 0, 32).await?)?;
        let header = self.archive_bytes(archive, limit, len).await?;
        ensure!(crc32fast::hash(&header) == crc, "bad 7z next header CRC");
        let password = self.nzb.password.clone();
        let entries = if let Some(folder) = sevenzip::encoded(&header, limit)? {
            let data = self.archive_bytes(archive, folder.offset, folder.packed).await?;
            tokio::task::spawn_blocking(move || sevenzip::encoded_files(folder, data, password.as_deref()))
        } else {
            tokio::task::spawn_blocking(move || sevenzip::files(&header, limit, &mut Default::default(), password.as_deref()))
        }
        .await??;
        let mut videos = Vec::new();
        // PackInfo lists consecutive streams. Walk the volumes only once.
        let mut volumes = archive.parts.iter();
        let mut volume = volumes.next();
        let mut base = 0;
        for entry in entries {
            let mut pos = entry.folder.offset;
            let end = pos + entry.folder.packed;
            let mut parts = vec![];
            while pos < end {
                let e = volume.context("short 7z archive")?;
                let next = base + e.len;
                if pos >= next {
                    base = next;
                    volume = volumes.next();
                    continue;
                }
                let len = end.min(next) - pos;
                parts.push(Extent { base: pos - base, len, ..e.clone() });
                pos += len;
            }
            videos.push(Video { stored: true, cipher: entry.cipher, name: entry.name, size: entry.folder.size, parts });
        }
        Ok(videos)
    }

    // NZB bytes are wire sizes. Assume segment numbers follow ascending ypart
    // ranges. Seek by binary search and verify actual offsets on every hit.
    async fn chunk(&mut self, f: usize, pos: u64) -> Result<Option<Bytes>> {
        let (mut lo, mut hi) = (0, self.nzb.files[f].segments.list.len());
        // Try the usual fixed part size first, then bisect on a miss.
        let mut guess = self.ranges.get(&(f, 0)).map(|&(_, end)| (pos / end).min((hi - 1) as u64) as usize);
        while lo < hi {
            let i = guess.take().unwrap_or(lo + (hi - lo) / 2);
            let a = self.fetch(f, i).await?;
            let start = a.start;
            let data = a.data.clone();

            if pos < start {
                hi = i;
            } else if pos - start >= data.len() as u64 {
                lo = i + 1;
            } else {
                return Ok(Some(data.slice((pos - start) as usize..)));
            }
        }
        let last = self.nzb.files[f].segments.list.len() - 1;
        if self.ranges.get(&(f, last)).is_some_and(|&(_, end)| end == pos) {
            return Ok(None);
        }
        bail!("gap or out-of-order yEnc segments")
    }

    pub(super) fn valid(&self, video: &Video) -> bool {
        video.size > 0
            && video.stored
            && video
                .parts
                .iter()
                .all(|e| e.stride > 0 && e.file < self.nzb.files.len() && e.base.checked_add(e.len).is_some_and(|end| end <= e.total))
            && Self::validate(video).is_ok()
    }

    pub async fn read(&mut self, v: &Video, offset: u64, mut length: u64, mut write: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        ensure!(offset <= v.size && length <= v.size - offset, "range outside video");
        let Some(cipher) = &v.cipher else {
            return self.read_raw(v, offset, length, write).await;
        };
        let mut iv = cipher.iv;
        let mut start = offset / 16 * 16;
        let mut skip = (offset - start) as usize;
        let mut previous = start != 0;
        while length > 0 {
            let n = length.min(8 * 1024 * 1024 - skip as u64);
            let aligned = (n + skip as u64).next_multiple_of(16);
            let prefix = if previous { 16 } else { 0 };
            let mut buf = Vec::with_capacity((prefix + aligned) as usize);
            self.read_raw(v, start - prefix, prefix + aligned, |chunk| {
                buf.extend_from_slice(chunk);
                Ok(())
            })
            .await?;
            if previous {
                iv.copy_from_slice(&buf[..16]);
                previous = false;
            }
            let clear = rar_crypto::decrypt(cipher, &iv, &buf[prefix as usize..])?;
            write(&clear[skip..skip + n as usize])?;
            iv.copy_from_slice(&buf[buf.len() - 16..]);
            start += aligned;
            skip = 0;
            length -= n;
        }
        Ok(())
    }

    async fn read_raw(&mut self, v: &Video, mut offset: u64, mut length: u64, mut write: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        for e in &v.parts {
            if offset >= e.len {
                offset -= e.len;
                continue;
            }
            let n = length.min(e.len - offset);
            self.read_extent(e, e.base + offset, e.base + offset + n, &mut write).await?;
            length -= n;
            if length == 0 {
                break;
            }
            offset = 0;
        }
        ensure!(length == 0, "short range");
        Ok(())
    }

    async fn read_extent(&mut self, e: &Extent, mut pos: u64, end: u64, write: &mut impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let f = e.file;
        let nzb = self.nzb.clone();
        let segments = &nzb.files[f].segments.list;
        let client = self.client.clone();
        let stride = e.stride;
        // Only speculate on the usual fixed-size layout. Check every ypart
        // before writing and revert to verified seeks for irregular parts.
        let mut i = (pos / stride).min((segments.len() - 1) as u64) as usize;
        while pos < end && i < segments.len() {
            let count = end.div_ceil(stride).saturating_sub(i as u64).min(8) as usize;
            if count == 0 {
                break;
            }
            let stop = (i + count).min(segments.len());
            let batch = (i..stop).map(|j| (j, self.cached(f, j))).collect::<Vec<_>>();
            let mut pending = stream::iter(batch)
                .map(|(j, cached)| {
                    let client = &client;
                    async move {
                        if let Some(a) = cached {
                            return Ok::<_, anyhow::Error>((j, a, None));
                        }
                        let (a, p) = client.article(&segments[j].id).await?;
                        Ok((j, a, Some(p.to_owned())))
                    }
                })
                .buffered(8);
            // Drain the bounded batch even after a seek miss or a failed write.
            // Ignore speculative fetch errors beyond the requested range.
            let mut writing = true;
            let mut status = Ok(());
            while let Some(result) = pending.next().await {
                let result = result.and_then(|(j, a, provider)| match provider {
                    Some(p) => self.record(f, j, a, p),
                    None => Ok(a),
                });
                if !writing {
                    continue;
                }
                status = result.and_then(|a| {
                    if !(a.start..a.end).contains(&pos) {
                        writing = false;
                        return Ok(());
                    }
                    let next = end.min(a.end);
                    write(&a.data[(pos - a.start) as usize..(next - a.start) as usize])?;
                    pos = next;
                    Ok(())
                });
                writing &= status.is_ok() && pos < end;
            }
            status?;
            if pos == end {
                return Ok(());
            }
            if !writing {
                break;
            }
            if Some(pos) != (stop as u64).checked_mul(stride) {
                break;
            }
            i = stop;
        }
        while pos < end {
            let bytes = self.chunk(e.file, pos).await?.context("short range")?;
            let n = (end - pos).min(bytes.len() as u64);
            write(&bytes[..n as usize])?;
            pos += n;
        }
        Ok(())
    }
}
