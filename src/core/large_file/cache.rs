//! The blocks of large files read last, shared by all tabs: what is on the screen, and what is near
//! it, without reading for each line or cell.
use super::source::Source;
use anyhow::Result;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex};

pub const BLOCK: usize = 1 << 20;
/// Blocks held for all files together.
const HELD: usize = 128;

/// The number of a source, and that of a block of it.
type Key = (u64, u64);

#[derive(Default)]
struct Cache {
    /// Each block with the time it was used last.
    blocks: HashMap<Key, (Arc<Vec<u8>>, u64)>,
    clock: u64,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Cache) -> T) -> T {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(cache.get_or_insert_default())
}

/// Block `no` of `source`; the last one is shorter, and one after the end is empty.
pub fn block(source: &Source, no: u64) -> Result<Arc<Vec<u8>>> {
    let key = (source.id, no);
    let held = with(|cache| {
        cache.clock += 1;
        let clock = cache.clock;
        cache.blocks.get_mut(&key).map(|(block, used)| {
            *used = clock;
            block.clone()
        })
    });
    if let Some(block) = held {
        return Ok(block);
    }
    let at = no.saturating_mul(BLOCK as u64);
    let len = source.len().saturating_sub(at).min(BLOCK as u64);
    let mut bytes = vec![0; len as usize];
    source.read_at(at, &mut bytes)?;
    let block = Arc::new(bytes);
    with(|cache| {
        while cache.blocks.len() >= HELD {
            let oldest = cache.blocks.iter().min_by_key(|(_, (_, used))| *used);
            let Some(oldest) = oldest.map(|(key, _)| *key) else {
                break;
            };
            cache.blocks.remove(&oldest);
        }
        cache.blocks.insert(key, (block.clone(), cache.clock));
    });
    Ok(block)
}

/// The bytes in `range`, as far as the file has them. For short ranges: they are held whole.
pub fn read(source: &Source, range: Range<u64>) -> Result<Vec<u8>> {
    let range = range.start..range.end.min(source.len());
    let mut out = Vec::with_capacity(range.end.saturating_sub(range.start) as usize);
    let mut at = range.start;
    while at < range.end {
        let block = block(source, at / BLOCK as u64)?;
        let from = (at % BLOCK as u64) as usize;
        let part = &block[from..];
        let part = &part[..part.len().min((range.end - at) as usize)];
        out.extend_from_slice(part);
        at += part.len() as u64;
    }
    Ok(out)
}

/// Drops the blocks of a source that is closed or not looked at.
pub fn forget(source: &Source) {
    with(|cache| cache.blocks.retain(|(id, _), _| *id != source.id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_shared_bounded_and_dropped_with_their_file() {
        let bytes: Vec<u8> = (0..3 * BLOCK + 10).map(|i| (i % 251) as u8).collect();
        let source = Source::memory(bytes.clone());
        let across = (BLOCK as u64 - 3)..(2 * BLOCK as u64 + 5);
        let want = &bytes[across.start as usize..across.end as usize];
        assert_eq!(read(&source, across).unwrap(), want);
        assert_eq!(read(&source, 3 * BLOCK as u64..u64::MAX).unwrap().len(), 10);
        assert!(read(&source, u64::MAX - 1..u64::MAX).unwrap().is_empty());
        let again = block(&source, 0).unwrap();
        assert!(Arc::ptr_eq(&again, &block(&source, 0).unwrap()));
        let id = source.id;
        let others = Source::memory(vec![0; 1]);
        for no in 0..2 * HELD as u64 {
            block(&others, no).unwrap();
        }
        with(|cache| assert!(cache.blocks.len() <= HELD));
        drop(source);
        with(|cache| assert!(!cache.blocks.keys().any(|(source, _)| *source == id)));
    }
}
