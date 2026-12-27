//! Anonymous, authenticated, append-only spill. Plaintext keys, comparison
//! tuples and row numbers never reach a temporary file. Descriptors stay in
//! memory. Input and output stores have independent single-use random keys.
use super::*;
use aes_gcm::{aead::AeadInPlace, Aes256Gcm, KeyInit, Nonce};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use zeroize::Zeroizing;

const CHUNK: usize = 16 * 1024;
const MAX_RECORD: usize = 4 * 1024 * 1024;
const AUTH: &str = "无法验证比对缓存，请重新比对";

#[derive(Debug)]
pub(super) struct Capacity;
impl std::fmt::Display for Capacity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("比对缓存空间不足")
    }
}
impl std::error::Error for Capacity {}

#[derive(Clone, Copy)]
struct Page {
    offset: u64,
    bytes: usize,
}

pub(in crate::engine::result) struct Store {
    file: File,
    key: Zeroizing<[u8; 32]>,
    end: u64,
}

impl Store {
    pub fn new() -> Fallible<Self> {
        let file = tempfile::tempfile().map_err(|_| Capacity)?;
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(|_| Capacity)?;
        Ok(Self { file, key, end: 0 })
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new((&*self.key).into())
    }

    // The file is strictly append-only and never reopened or resumed. Each
    // page has a distinct offset under this store's fresh random key.
    fn nonce(offset: u64) -> Nonce<aes_gcm::aead::consts::U12> {
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&offset.to_le_bytes());
        nonce.into()
    }

    fn append(&mut self, plain: &mut Vec<u8>) -> Fallible<Page> {
        // Keep page descriptors and temporary storage bounded, including on
        // pathological inputs. Low disk space falls back to in-memory windows.
        let offset = self.end;
        if offset >= 4 * 1024 * 1024 * 1024
            || (offset == 0 || offset >> 25 != (offset + plain.len() as u64 + 16) >> 25)
                && fs2::available_space(std::env::temp_dir())
                    .is_ok_and(|bytes| bytes < 512 * 1024 * 1024)
        {
            return Err(Capacity.into());
        }
        self.cipher()
            .encrypt_in_place(&Self::nonce(offset), b"eqs-compare", plain)
            .map_err(|_| AUTH)?;
        self.file.write_all(plain).map_err(|_| Capacity)?;
        let bytes = plain.len();
        self.end += bytes as u64;
        plain.clear();
        Ok(Page { offset, bytes })
    }

    fn read(&mut self, page: Page, buf: &mut Vec<u8>) -> Fallible<()> {
        buf.resize(page.bytes, 0);
        self.file.seek(SeekFrom::Start(page.offset))?;
        self.file.read_exact(buf)?;
        self.cipher()
            .decrypt_in_place(&Self::nonce(page.offset), b"eqs-compare", buf)
            .map_err(|_| AUTH)?;
        Ok(())
    }
}

#[derive(Default)]
pub(in crate::engine::result) struct Batch {
    pages: Vec<Page>,
    buffer: Vec<u8>,
}

/// A forward-only reader for a finished run. Authenticated descriptors
/// stay private to this module. Hold only one decrypted page per reader.
pub(in crate::engine::result) struct Forward {
    pages: std::vec::IntoIter<Page>,
}
impl Forward {
    pub fn advance(&mut self, store: &mut Store, data: &mut Vec<u8>) -> Fallible<bool> {
        let Some(page) = self.pages.next() else {
            return Ok(false);
        };
        store.read(page, data)?;
        Ok(true)
    }
}

impl Batch {
    pub fn into_reader(mut self, store: &mut Store) -> Fallible<Forward> {
        self.finish(store)?;
        Ok(Forward {
            pages: self.pages.into_iter(),
        })
    }

    pub fn reserve(&mut self, store: &mut Store, size: usize) -> Fallible<&mut Vec<u8>> {
        if size > MAX_RECORD {
            return Err(Capacity.into());
        }
        if size + self.buffer.len() > CHUNK {
            self.flush(store)?;
        }
        if self.buffer.capacity() == 0 {
            self.buffer.reserve_exact(CHUNK.max(size) + 16);
        }
        Ok(&mut self.buffer)
    }

    pub fn flush(&mut self, store: &mut Store) -> Fallible<()> {
        if !self.buffer.is_empty() {
            self.pages.push(store.append(&mut self.buffer)?);
        }
        if self.buffer.capacity() > 2 * CHUNK {
            self.buffer = Vec::new();
        }
        Ok(())
    }

    pub fn finish(&mut self, store: &mut Store) -> Fallible<()> {
        self.flush(store)?;
        self.buffer = Vec::new();
        Ok(())
    }

    pub fn visit(
        &self,
        store: &mut Store,
        task: u64,
        mut emit: impl FnMut(&[u8]) -> Fallible<()>,
    ) -> Fallible<()> {
        let mut buf = vec![];
        for &page in &self.pages {
            check(task)?;
            store.read(page, &mut buf)?;
            emit(&buf)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Span {
    pub start: u32,
    pub len: u32,
}

#[derive(Default)]
pub(super) struct Positions {
    words: Batch,
    size: u32,
    // Alternating ordinal and physical lookups should not repeatedly
    // decrypt the same pages. Keep just two recently used pages.
    cache: [(Option<usize>, Vec<u8>); 2],
}

impl Positions {
    pub fn add(&mut self, store: &mut Store, rows: &[u32], task: u64) -> Fallible<Span> {
        let len = rows.len() as u32;
        if len <= 1 {
            return Ok(Span {
                start: rows.first().copied().unwrap_or(0),
                len,
            });
        }
        let start = self.size;
        self.size = start.checked_add(len).ok_or(Capacity)?;
        for chunk in rows.chunks(4096) {
            check(task)?;
            for row in chunk {
                self.words
                    .reserve(store, 4)?
                    .extend_from_slice(&row.to_le_bytes());
            }
        }
        Ok(Span { start, len })
    }

    pub fn finish(&mut self, store: &mut Store) -> Fallible<()> {
        self.words.finish(store)
    }

    pub fn get(&mut self, store: &mut Store, range: Span, index: u32) -> Fallible<u32> {
        if index >= range.len {
            return Err(AUTH.into());
        }
        if range.len == 1 {
            return Ok(range.start);
        }
        let byte = (range.start + index) as usize * 4;
        let (page, pos) = (byte / CHUNK, byte % CHUNK);
        if self.cache[0].0 != Some(page) {
            self.cache.swap(0, 1);
            if self.cache[0].0 != Some(page) {
                self.cache[0].0 = None;
                store.read(self.words.pages[page], &mut self.cache[0].1)?;
                self.cache[0].0 = Some(page);
            }
        }
        Ok(u32::from_le_bytes(
            self.cache[0].1[pos..pos + 4].try_into()?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_pages_are_bound_to_their_positions_and_detect_damage() -> Fallible<()> {
        let mut s = Store::new()?;
        let clear = b"OP-000123 / sensitive example";
        let a = s.append(&mut clear.to_vec())?;
        let b = s.append(&mut clear.to_vec())?;
        let mut raw = vec![];
        s.file.rewind()?;
        s.file.read_to_end(&mut raw)?;
        assert!(!raw.windows(clear.len()).any(|w| w == clear));
        assert_ne!(raw[..a.bytes], raw[a.bytes..]);
        let mut buf = vec![];
        s.read(b, &mut buf)?;
        assert_eq!(buf, clear);
        s.file.rewind()?;
        s.file.write_all(&raw[a.bytes..])?;
        assert!(s.read(a, &mut buf).is_err());
        s.file.seek(SeekFrom::Start(b.offset))?;
        s.file.write_all(&[raw[a.bytes] ^ 1])?;
        assert!(s.read(b, &mut buf).is_err());
        Ok(())
    }
}
