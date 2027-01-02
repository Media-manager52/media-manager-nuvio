use super::rar_crypto::{self, Cipher};
use super::reader::Unsupported;
use anyhow::{Context, Result, bail, ensure};

#[derive(Debug)]
pub struct Truncated;
impl std::fmt::Display for Truncated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("truncated RAR header")
    }
}
impl std::error::Error for Truncated {}

pub struct Part {
    pub stored: bool,
    pub cipher: Option<Cipher>,
    pub name: String,
    pub offset: u64,
    pub packed: u64,
    pub size: u64,
    pub before: bool,
    pub after: bool,
}
struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or(Truncated)?;
        self.0 = b;
        Ok(a)
    }
    fn int(&mut self, n: usize) -> Result<u64> {
        let mut buf = [0; 8];
        buf[..n].copy_from_slice(self.take(n)?);
        Ok(u64::from_le_bytes(buf))
    }
    fn vint(&mut self) -> Result<u64> {
        let mut v = 0;
        for i in 0..10 {
            let b = self.int(1)?;
            ensure!(i < 9 || b <= 1, "RAR5 integer overflow");
            v |= (b & 127) << (7 * i);
            if b < 128 {
                return Ok(v);
            }
        }
        bail!("invalid RAR5 integer")
    }
}

static CRYPTO_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Debug)]
struct NeedsCrypto;
impl std::fmt::Display for NeedsCrypto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("missing RAR password in NZB")
    }
}
impl std::error::Error for NeedsCrypto {}

fn encryption(h: &mut Cursor, password: Option<&str>, file: bool, headers_encrypted: bool) -> Result<Cipher> {
    let password = password.ok_or(NeedsCrypto)?;
    ensure!(h.vint()? == 0, Unsupported("unsupported RAR5 encryption version"));
    let flags = h.vint()?;
    let count = h.int(1)? as u8;
    let salt = h.take(16)?;
    let iv = if file { h.take(16)?.try_into()? } else { [0; 16] };
    let check = if flags & 1 != 0 { Some(h.take(12)?) } else { None };
    ensure!(!file || check.is_some() || headers_encrypted, "cannot verify RAR5 password without password check");
    Ok(Cipher { legacy: false, key: rar_crypto::derive(password, count, salt, check)?, iv })
}

fn header(c: &mut Cursor, key: Option<&Cipher>) -> Result<Vec<u8>> {
    // Each encrypted header has its own clear IV. Even the CRC and length
    // are encrypted, so decode the first block before consuming the rest.
    let mut raw = if let Some(key) = key {
        let iv = c.take(16)?.try_into()?;
        let first = c.take(16)?;
        let mut bytes = rar_crypto::decrypt(key, iv, first)?;
        let mut prefix = Cursor(&bytes[4..]);
        let len = prefix.vint().context("incorrect RAR5 password or invalid header length")?;
        ensure!(len <= 2 * 1024 * 1024, "incorrect RAR5 password or oversized header");
        let end = 16 - prefix.0.len() + len as usize;
        if end > 16 {
            bytes.extend(rar_crypto::decrypt(key, first.try_into()?, c.take(end.next_multiple_of(16) - 16)?)?);
        }
        bytes.truncate(end);
        bytes
    } else {
        let start = c.0;
        c.take(4)?;
        let len = usize::try_from(c.vint()?)?;
        c.take(len)?;
        start[..start.len() - c.0.len()].to_vec()
    };
    let mut prefix = Cursor(&raw);
    let crc = prefix.int(4)?;
    ensure!(crc32fast::hash(prefix.0) as u64 == crc, "bad RAR5 header CRC or incorrect password");
    prefix.vint()?;
    raw.drain(..raw.len() - prefix.0.len());
    Ok(raw)
}

#[derive(Default)]
pub struct Scanner {
    five: Option<bool>,
    main: bool,
    header_key: Option<Cipher>,
    legacy_encrypted: bool,
}

pub enum Block {
    Skip(u64, u64),
    File(Part),
    End,
}

impl Scanner {
    pub fn is_five(&self) -> bool {
        self.five == Some(true)
    }
    pub async fn next(&mut self, data: &bytes::Bytes, password: Option<&str>) -> Result<(Block, u64)> {
        if self.header_key.is_none() && !self.legacy_encrypted {
            // Clear headers may still contain an encryption record. Retry only
            // those headers with access to the password on a blocking thread.
            match self.parse(data, None) {
                Err(e) if e.is::<NeedsCrypto>() => (),
                result => return result,
            }
        }
        let password = password.ok_or(NeedsCrypto)?.to_owned();
        let permit = CRYPTO_SLOTS.acquire().await?;
        let data = data.clone();
        let mut scanner = std::mem::take(self);
        let (state, result) = tokio::task::spawn_blocking(move || {
            // Hold the permit until the CPU work finishes, even on cancellation.
            let _permit = permit;
            let result = scanner.parse(&data, Some(&password));
            (scanner, result)
        })
        .await?;
        *self = state;
        result
    }

    // Commit state only after a complete header so callers can retry on Truncated.
    fn parse(&mut self, data: &[u8], password: Option<&str>) -> Result<(Block, u64)> {
        let mut c = Cursor(data);
        let Some(five) = self.five else {
            ensure!(c.take(6)? == b"Rar!\x1a\x07", Unsupported("unknown RAR signature"));
            self.five = Some(match c.int(1)? {
                0 => false,
                1 if c.int(1)? == 0 => true,
                _ => bail!(Unsupported("unknown RAR format")),
            });
            return Ok((Block::Skip(0, 0), (data.len() - c.0.len()) as u64));
        };
        let block = self.block(&mut c, password, five)?;
        Ok((block, (data.len() - c.0.len()) as u64))
    }

    fn block(&mut self, c: &mut Cursor, password: Option<&str>, five: bool) -> Result<Block> {
        let mut cipher = None;
        let stored;
        let (name, packed, size, before, after) = if five {
            let bytes = header(c, self.header_key.as_ref())?;
            let mut h = Cursor(&bytes);
            let kind = h.vint()?;
            let flags = h.vint()?;
            let extra = if flags & 1 != 0 { usize::try_from(h.vint()?)? } else { 0 };
            let packed = if flags & 2 != 0 { h.vint()? } else { 0 };
            // The extra area occupies the end of the header, never the data area.
            let boundary = h.0.len().checked_sub(extra).context("invalid RAR5 extra size")?;
            let mut extras = Cursor(&h.0[boundary..]);
            h.0 = &h.0[..boundary];
            match kind {
                1 => {
                    ensure!(!self.main && packed == 0, "invalid RAR5 main header");
                    h.vint()?;
                    self.main = true;
                    return Ok(Block::Skip(kind, 0));
                }
                4 => {
                    ensure!(!self.main && self.header_key.is_none() && packed == 0, "invalid RAR5 encryption header");
                    self.header_key = Some(encryption(&mut h, password, false, false)?);
                    return Ok(Block::Skip(kind, 0));
                }
                2 => (),
                5 => return Ok(Block::End),
                3 => return Ok(Block::Skip(kind, packed)),
                _ if flags & 4 != 0 => return Ok(Block::Skip(kind, packed)),
                _ => bail!(Unsupported("unsupported RAR5 block")),
            }
            let attr = h.vint()?;
            if attr & 1 != 0 {
                return Ok(Block::Skip(kind, packed));
            }
            let size = h.vint()?;
            h.vint()?;
            if attr & 2 != 0 {
                h.take(4)?;
            }
            if attr & 4 != 0 {
                h.take(4)?;
            }
            stored = h.vint()? & 0x380 == 0 && attr & 8 == 0;
            h.vint()?;
            let n = usize::try_from(h.vint()?)?;
            let name = std::str::from_utf8(h.take(n)?)?;
            while !extras.0.is_empty() {
                let n = usize::try_from(extras.vint()?)?;
                let mut record = Cursor(extras.take(n)?);
                match record.vint()? {
                    1 => {
                        ensure!(cipher.is_none(), "duplicate RAR5 encryption record");
                        cipher = Some(encryption(&mut record, password, true, self.header_key.is_some())?);
                    }
                    5 => return Ok(Block::Skip(kind, packed)),
                    _ => (),
                }
            }
            ensure!(h.0.is_empty(), "unexpected RAR5 header fields");
            (name.to_owned(), packed, size, flags & 8 != 0, flags & 16 != 0)
        } else {
            let clear;
            let raw_header = if self.legacy_encrypted {
                let key = rar_crypto::legacy(password, c.take(8)?)?;
                let first = c.take(16)?;
                let mut bytes = rar_crypto::decrypt(&key, &key.iv, first)?;
                let len = u16::from_le_bytes([bytes[5], bytes[6]]) as usize;
                if len > 16 {
                    bytes.extend(rar_crypto::decrypt(&key, first.try_into()?, c.take(len.next_multiple_of(16) - 16)?)?);
                }
                clear = bytes;
                &clear[..]
            } else {
                let mut prefix = Cursor(c.0);
                prefix.take(5)?;
                let len = prefix.int(2)? as usize;
                ensure!(len >= 7, "bad RAR4 header length");
                c.take(len)?
            };
            let mut c = Cursor(raw_header);
            let crc = c.int(2)?;
            let raw = c.0;
            let kind = c.int(1)?;
            let flags = c.int(2)?;
            let len = c.int(2)? as usize;
            let mut h = Cursor(c.take(len.checked_sub(7).context("bad RAR4 header length")?)?);
            ensure!(crc32fast::hash(&raw[..len - 2]) as u64 & 65535 == crc, "bad RAR4 header CRC");
            if kind == 0x73 {
                ensure!(!self.main, "duplicate RAR main header");
                h.take(6)?;
                self.legacy_encrypted = flags & 128 != 0;
                self.main = true;
                return Ok(Block::Skip(kind, 0));
            }
            if kind == 0x7b {
                return Ok(Block::End);
            }
            if kind != 0x74 {
                // LONG_BLOCK places ADD_SIZE directly after HEAD_SIZE, before
                // type-specific fields. New subblocks use the file header layout.
                let mut packed = 0;
                if flags & 0x8000 != 0 {
                    ensure!(len >= 11, "missing RAR4 ADD_SIZE");
                    packed = h.int(4)?;
                    if kind == 0x7a && flags & 0x100 != 0 {
                        ensure!(len >= 40, "short RAR4 large subblock");
                        h.take(21)?;
                        packed |= h.int(4)? << 32;
                    }
                }
                return Ok(Block::Skip(kind, packed));
            }
            let mut packed = h.int(4)?;
            let mut size = h.int(4)?;
            h.take(10)?;
            stored = h.int(1)? == 0x30;
            let n = h.int(2)? as usize;
            h.take(4)?;
            if flags & 256 != 0 {
                packed |= h.int(4)? << 32;
                size |= h.int(4)? << 32;
            }
            if flags & 0xe0 == 0xe0 {
                return Ok(Block::Skip(kind, packed));
            }
            let name = String::from_utf8_lossy(h.take(n)?.split(|&b| b == 0).next().unwrap()).into_owned();
            if flags & 4 != 0 {
                password.ok_or(NeedsCrypto)?;
                cipher = Some(rar_crypto::legacy(password, if flags & 0x400 != 0 { h.take(8)? } else { &[] })?);
            }
            (name, packed, size, flags & 1 != 0, flags & 2 != 0)
        };
        ensure!(self.main && !name.is_empty(), "missing RAR main header or invalid file");
        Ok(Block::File(Part { stored, cipher, name, offset: 0, packed, size, before, after }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    #[tokio::test]
    async fn only_crypto_waits_for_global_slots_and_high_counts_fail() {
        let permits = CRYPTO_SLOTS.acquire_many(2).await.unwrap();
        let mut scanner = Scanner::default();
        let password = Some("fixture");
        let signature = Bytes::from_static(b"Rar!\x1a\x07\x01\x00");
        assert!(futures::poll!(Box::pin(scanner.next(&signature, password))).is_ready());
        assert!(scanner.is_five());
        let mut raw = vec![21, 4, 0, 0, 0, 21];
        raw.extend([0; 16]);
        let header = Bytes::from([&crc32fast::hash(&raw).to_le_bytes()[..], &raw].concat());
        let mut pending = std::pin::pin!(scanner.next(&header, password));
        assert!(futures::poll!(&mut pending).is_pending());
        drop(permits);
        assert!(pending.await.err().unwrap().to_string().contains("KDF count"));
    }
}
