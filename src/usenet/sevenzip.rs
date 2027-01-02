//! Single-input 7z folders. Offsets refer to the concatenated decoded volumes.
use super::{
    rar_crypto::{self, Cipher},
    reader::Unsupported,
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};

const LIMIT: u64 = 16 << 20;
const VARIANT: Unsupported = Unsupported("unsupported 7z layout; use AltMount");
const COMPRESSED: Unsupported = Unsupported("compressed 7z is not supported; use AltMount");

pub fn volume(name: &str) -> Option<(String, usize)> {
    let name = name.to_ascii_lowercase();
    if name.ends_with(".7z") {
        return Some((name, 1));
    }
    let (base, num) = name.rsplit_once('.')?;
    if !base.ends_with(".7z") || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((base.into(), num.parse().ok()?))
}

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (data, rest) = self.0.split_at_checked(n).context("truncated 7z header")?;
        self.0 = rest;
        Ok(data)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn tag(&mut self, id: u8) -> bool {
        if self.0.first() != Some(&id) {
            return false;
        }
        self.0 = &self.0[1..];
        true
    }
    fn expect(&mut self, id: u8) -> Result<()> {
        ensure!(self.tag(id), VARIANT);
        Ok(())
    }
    // Leading ones count the low-order bytes that follow the prefix.
    fn num(&mut self) -> Result<u64> {
        let first = self.byte()?;
        let n = first.leading_ones() as usize;
        let mut bytes = [0; 8];
        bytes[..n].copy_from_slice(self.take(n)?);
        if n < 8 {
            bytes[n] = first & (0x7f >> n);
        }
        Ok(u64::from_le_bytes(bytes))
    }
    fn count(&mut self) -> Result<usize> {
        let n = self.num()?;
        ensure!(n <= 65536, VARIANT);
        Ok(n as usize)
    }
    fn property(&mut self) -> Result<&'a [u8]> {
        let n = usize::try_from(self.num()?)?;
        self.take(n)
    }
    fn bits(&mut self, n: usize) -> Result<Vec<bool>> {
        let bytes = self.take(n.div_ceil(8))?;
        Ok((0..n).map(|i| bytes[i / 8] & (128 >> (i % 8)) != 0).collect())
    }
    fn crcs(&mut self, n: usize) -> Result<Vec<Option<u32>>> {
        if !self.tag(10) {
            return Ok(vec![None; n]);
        }
        let present = if self.byte()? == 0 { self.bits(n)? } else { vec![true; n] };
        present.into_iter().map(|yes| yes.then(|| self.take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))).transpose()).collect()
    }
}

pub fn start(bytes: &[u8]) -> Result<(u64, u64, u32)> {
    let mut r = Input(bytes);
    ensure!(r.take(6)? == b"7z\xbc\xaf\x27\x1c", "invalid 7z signature");
    ensure!(r.byte()? == 0, VARIANT);
    r.byte()?;
    ensure!(r.take(4)? == crc32fast::hash(r.0).to_le_bytes(), "bad 7z start header CRC");
    let offset = u64::from_le_bytes(r.take(8)?.try_into()?);
    let len = u64::from_le_bytes(r.take(8)?.try_into()?);
    ensure!((1..=LIMIT).contains(&len), VARIANT);
    Ok((offset.checked_add(32).context("7z offset overflow")?, len, u32::from_le_bytes(r.take(4)?.try_into()?)))
}

struct Coder {
    id: Vec<u8>,
    props: Vec<u8>,
    size: u64,
}
pub struct Folder {
    pub offset: u64,
    pub packed: u64,
    pub size: u64,
    coders: Vec<Coder>,
    crc: Option<u32>,
}

fn streams(r: &mut Input, limit: u64, header: bool) -> Result<Vec<Folder>> {
    r.expect(6)?; // PackInfo
    let mut offset = r.num()?.checked_add(32).context("7z pack offset overflow")?;
    let n = r.count()?;
    ensure!(!header || n == 1, VARIANT);
    r.expect(9)?;
    let mut folders = Vec::new();
    for _ in 0..n {
        let packed = r.num()?;
        folders.push(Folder { offset, packed, size: 0, coders: vec![], crc: None });
        offset = offset.checked_add(packed).filter(|&x| x <= limit).context("invalid 7z pack range")?;
    }
    r.crcs(n)?;
    r.expect(0)?;
    r.expect(7)?; // UnpackInfo
    r.expect(11)?;
    ensure!(r.count()? == n, VARIANT);
    r.expect(0)?; // inline folders
    for f in &mut folders {
        let count = r.count()?;
        ensure!((1..=4).contains(&count), VARIANT);
        for _ in 0..count {
            let flags = r.byte()?;
            let id = r.take((flags & 15) as usize)?;
            ensure!(flags & 0xd0 == 0, VARIANT);
            let props = if flags & 32 != 0 { r.property()? } else { &[] };
            f.coders.push(Coder { id: id.into(), props: props.into(), size: 0 });
        }
        // One packed input, in decoder order (e.g. AES -> LZMA).
        for i in 1..count {
            ensure!(r.num()? == i as u64 && r.num()? == i as u64 - 1, VARIANT);
        }
    }
    r.expect(12)?;
    for f in &mut folders {
        for c in &mut f.coders {
            c.size = r.num()?;
            f.size = c.size;
        }
    }
    for (f, crc) in folders.iter_mut().zip(r.crcs(n)?) {
        f.crc = crc;
    }
    r.expect(0)?;
    if r.tag(8) {
        // SubStreamsInfo
        if r.tag(13) {
            for _ in 0..n {
                ensure!(r.num()? == 1, Unsupported("solid 7z is not supported; use AltMount"))
            }
        }
        r.tag(9); // no explicit sizes with one substream per folder
        let mut digests = r.crcs(folders.iter().filter(|f| f.crc.is_none()).count())?.into_iter();
        for f in &mut folders {
            if f.crc.is_none() {
                f.crc = digests.next().context("missing 7z digest")?;
            }
        }
        r.expect(0)?;
    }
    r.expect(0)?;
    Ok(folders)
}

pub fn encoded(data: &[u8], limit: u64) -> Result<Option<Folder>> {
    let mut r = Input(data);
    if !r.tag(23) {
        return Ok(None);
    }
    let f = streams(&mut r, limit, true)?.pop().context("missing encoded header")?;
    ensure!(f.packed <= LIMIT && f.coders.iter().all(|c| c.size <= LIMIT), VARIANT);
    Ok(Some(f))
}

#[derive(Default)]
pub struct Keys {
    cache: std::collections::HashMap<(u8, Vec<u8>), [u8; 32]>,
    work: u64,
}
impl Keys {
    fn cipher(&mut self, props: &[u8], password: Option<&str>) -> Result<Cipher> {
        let password = password.context(Unsupported("missing 7z password in NZB; use AltMount"))?;
        let mut r = Input(props);
        let flags = r.byte()?;
        let lengths = if flags & 192 != 0 { r.byte()? } else { 0 };
        let salt = r.take(((flags >> 7) + (lengths >> 4)) as usize)?;
        let mut iv = [0; 16];
        let n = (((flags >> 6) & 1) + (lengths & 15)) as usize;
        iv[..n].copy_from_slice(r.take(n)?);
        ensure!(r.0.is_empty(), VARIANT);
        let power = flags & 63;
        let id = (power, salt.to_vec());
        let key = if let Some(&key) = self.cache.get(&id) {
            key
        } else {
            ensure!(password.len() <= 1024, VARIANT);
            let mut input = salt.to_vec();
            input.extend(password.encode_utf16().flat_map(u16::to_le_bytes));
            let key = if power == 63 {
                input.resize(32, 0);
                input.try_into().unwrap()
            } else {
                ensure!(power <= 21, VARIANT);
                let rounds = 1u64 << power;
                self.work += rounds * (input.len() as u64 + 8);
                ensure!(self.work <= 256 << 20, Unsupported("7z key derivation exceeds budget; use AltMount"));
                let mut h = Sha256::new();
                for i in 0..rounds {
                    h.update(&input);
                    h.update(i.to_le_bytes());
                }
                h.finalize().into()
            };
            self.cache.insert(id, key);
            key
        };
        Ok(Cipher { legacy: false, key, iv })
    }
}

pub fn encoded_files(f: Folder, data: Vec<u8>, password: Option<&str>) -> Result<Vec<Entry>> {
    let mut keys = Keys::default();
    let limit = f.offset;
    let encrypted = f.coders.iter().any(|c| c.id == [6, 241, 7, 1]);
    if encrypted && password.is_none() {
        bail!(Unsupported("missing 7z header password in NZB"));
    }
    decode_header(f, data, &mut keys, password).and_then(|header| files(&header, limit, &mut keys, password)).map_err(|err| {
        // Preserve specific diagnostics for solid archives, compression and KDF limits.
        if encrypted && err.downcast_ref::<Unsupported>().is_none_or(|e| e.0 == VARIANT.0) {
            err.context(Unsupported("incorrect 7z header password or corrupt encoded header"))
        } else {
            err
        }
    })
}

fn decode_header(f: Folder, mut data: Vec<u8>, keys: &mut Keys, password: Option<&str>) -> Result<Vec<u8>> {
    for c in f.coders {
        match c.id.as_slice() {
            [0] => ensure!(data.len() as u64 == c.size, VARIANT),
            [6, 241, 7, 1] => {
                ensure!(data.len() as u64 == c.size.next_multiple_of(16), VARIANT);
                let cipher = keys.cipher(&c.props, password)?;
                data = rar_crypto::decrypt(&cipher, &cipher.iv, &data)?;
                data.truncate(c.size as usize);
            }
            [3, 1, 1] | [33] => data = lzma::decode(c.id == [33], &c.props, &data, c.size as usize)?,
            _ => bail!(VARIANT),
        }
    }
    if let Some(crc) = f.crc {
        ensure!(crc32fast::hash(&data) == crc, "bad decoded 7z header CRC or incorrect password")
    }
    Ok(data)
}

pub struct Entry {
    pub name: String,
    pub folder: Folder,
    pub cipher: Option<Cipher>,
}
pub fn files(data: &[u8], limit: u64, keys: &mut Keys, password: Option<&str>) -> Result<Vec<Entry>> {
    let mut r = Input(data);
    ensure!(r.tag(1), "invalid 7z file header");
    if r.tag(2) {
        while !r.tag(0) {
            r.num()?;
            r.property()?;
        }
    }
    r.expect(4)?;
    let folders = streams(&mut r, limit, false)?;
    r.expect(5)?;
    let n = r.count()?;
    let mut empty = vec![false; n];
    let mut names = vec![];
    while !r.tag(0) {
        let tag = r.byte()?;
        let mut p = Input(r.property()?);
        match tag {
            14 => empty = p.bits(n)?,
            17 => {
                p.expect(0)?;
                for _ in 0..n {
                    let mut name = vec![];
                    loop {
                        let ch = u16::from_le_bytes(p.take(2)?.try_into()?);
                        if ch == 0 {
                            break;
                        }
                        name.push(ch);
                    }
                    names.push(String::from_utf16(&name)?);
                }
                ensure!(p.0.is_empty(), VARIANT);
            }
            _ => (),
        }
    }
    r.expect(0)?;
    ensure!(names.len() == n && empty.iter().filter(|&&b| !b).count() == folders.len(), VARIANT);
    let names = names.into_iter().zip(empty).filter_map(|(name, empty)| (!empty).then_some(name));
    names
        .zip(folders)
        // Pack offsets are already absolute. Skip compressed sidecars only
        // after pairing streams with names, before deriving any content key.
        .filter(|(name, f)| super::nzb::video(name) || f.coders.iter().all(|c| matches!(c.id.as_slice(), [0] | [6, 241, 7, 1])))
        .map(|(name, folder)| {
            let mut cipher = None;
            let mut len = folder.packed;
            for (i, c) in folder.coders.iter().enumerate() {
                match c.id.as_slice() {
                    [0] => ensure!(len == c.size, VARIANT),
                    [6, 241, 7, 1] if i == 0 => {
                        ensure!(c.size.checked_next_multiple_of(16) == Some(len), VARIANT);
                        cipher = Some(keys.cipher(&c.props, password)?);
                    }
                    [6, 241, 7, 1] => bail!(VARIANT),
                    _ => bail!(COMPRESSED),
                }
                len = c.size;
            }
            Ok(Entry { name, folder, cipher })
        })
        .collect()
}

// Raw LZMA1 in 7z can omit the end marker. Stop at the declared output
// size instead of requiring STREAM_END from a one-shot buffer decoder.
mod lzma {
    use super::*;
    use std::ffi::c_void;
    #[repr(C)]
    struct Filter {
        id: u64,
        options: *mut c_void,
    }
    #[repr(C)]
    struct Stream {
        input: *const u8,
        avail_in: usize,
        total_in: u64,
        output: *mut u8,
        avail_out: usize,
        total_out: u64,
        allocator: *const c_void,
        internal: *mut c_void,
        reserved_ptr: [*mut c_void; 4],
        reserved64: [u64; 2],
        reserved_size: [usize; 2],
        reserved_enum: [i32; 2],
    }
    #[cfg_attr(target_env = "musl", link(name = "lzma", kind = "static"))]
    #[cfg_attr(all(target_os = "linux", not(target_env = "musl")), link(name = "liblzma.so.5", kind = "dylib", modifiers = "+verbatim"))]
    #[cfg_attr(not(target_os = "linux"), link(name = "lzma"))]
    unsafe extern "C" {
        fn lzma_properties_decode(filter: *mut Filter, alloc: *const c_void, props: *const u8, len: usize) -> i32;
        fn lzma_raw_decoder_memusage(filters: *const Filter) -> u64;
        fn lzma_raw_decoder(stream: *mut Stream, filters: *const Filter) -> i32;
        fn lzma_filters_free(filters: *mut Filter, alloc: *const c_void);
        fn lzma_code(stream: *mut Stream, action: i32) -> i32;
        fn lzma_end(stream: *mut Stream);
    }
    pub(super) fn decode(second: bool, props: &[u8], data: &[u8], len: usize) -> Result<Vec<u8>> {
        let mut out = vec![0; len];
        let mut filters = [
            Filter { id: if second { 0x21 } else { 0x4000000000000001 }, options: std::ptr::null_mut() },
            Filter { id: u64::MAX, options: std::ptr::null_mut() },
        ];
        // SAFETY: ABI of liblzma 5's LZMA_STREAM_INIT, terminated filter
        // array, live disjoint buffers and default allocator throughout.
        unsafe {
            let mut s: Stream = std::mem::zeroed();
            let p = filters.as_mut_ptr();
            ensure!(lzma_properties_decode(p, s.allocator, props.as_ptr(), props.len()) == 0, VARIANT);
            let ok = lzma_raw_decoder_memusage(p) <= 128 << 20 && lzma_raw_decoder(&mut s, p) == 0;
            lzma_filters_free(p, s.allocator);
            if !ok {
                lzma_end(&mut s);
                bail!(VARIANT)
            }
            s.input = data.as_ptr();
            s.avail_in = data.len();
            s.output = out.as_mut_ptr();
            s.avail_out = len;
            let status = lzma_code(&mut s, 0);
            lzma_end(&mut s);
            ensure!(matches!(status, 0 | 1) && s.avail_out == 0, "invalid 7z LZMA header or incorrect password");
        }
        Ok(out)
    }
}
