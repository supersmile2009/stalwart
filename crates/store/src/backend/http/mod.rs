/*
 * SPDX-FileCopyrightText: 2020 Stalwart Labs LLC <hello@stalw.art>
 *
 * SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-SEL
 */

pub mod config;
pub mod lookup;

use std::{
    cmp::Ordering,
    sync::atomic::{AtomicBool, AtomicU64},
    time::Duration,
};

use arc_swap::ArcSwap;

use crate::Value;

#[derive(Debug, Clone)]
pub struct HttpStoreConfig {
    pub id: String,
    pub url: String,
    pub retry: u64,
    pub refresh_interval: u64,
    pub timeout: Duration,
    pub gzipped: bool,
    pub max_size: usize,
    pub max_entries: usize,
    pub max_entry_size: usize,
    pub format: HttpStoreFormat,
    pub custom_user_agent: bool,
}

#[derive(Debug, Clone)]
pub enum HttpStoreFormat {
    List,
    Csv {
        index_key: u32,
        index_value: Option<u32>,
        separator: char,
        skip_first: bool,
    },
}

#[derive(Debug)]
pub struct HttpStore {
    pub entries: ArcSwap<HttpEntries>,
    pub expires: AtomicU64,
    pub in_flight: AtomicBool,
    pub config: HttpStoreConfig,
    pub client: reqwest::Client,
}

/// Keys per compressed block: larger blocks compress better, and a lookup decompresses one.
const BLOCK_KEYS: usize = 256;
/// zstd level of the blocks: within about 1% of the maximum at a fraction of the build time.
const BLOCK_LEVEL: i32 = 9;

/// The entries of a downloaded list. Lists hold up to hundreds of thousands of keys, so the
/// keys are sorted, cut into blocks of `BLOCK_KEYS`, front-coded (each key keeps only what
/// differs from the previous one) and zstd-compressed. Only the first key of each block stays
/// uncompressed, to find the block of a lookup. Domain lists compress better with their names
/// reversed, which puts shared endings such as `.com` together, so both orders are built and
/// the smaller is kept. Values are only kept when the list has a value column.
#[derive(Debug, Default)]
pub struct HttpEntries {
    first_keys: Box<[Box<str>]>,
    blocks: Box<[Box<[u8]>]>,
    block_sizes: Box<[u32]>,
    reversed: bool,
    len: usize,
    values: Option<Box<[Value<'static>]>>,
}

impl HttpEntries {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.position(key).is_some()
    }

    pub fn get(&self, key: &str) -> Option<Value<'static>> {
        let idx = self.position(key)?;
        Some(
            self.values
                .as_ref()
                .and_then(|values| values.get(idx).cloned())
                .unwrap_or(Value::Integer(1)),
        )
    }

    fn position(&self, key: &str) -> Option<usize> {
        let reversed;
        let key = if self.reversed {
            reversed = key.chars().rev().collect::<String>();
            reversed.as_str()
        } else {
            key
        };
        let block = self
            .first_keys
            .partition_point(|first| first.as_ref() <= key)
            .checked_sub(1)?;
        let raw = zstd::bulk::decompress(&self.blocks[block], self.block_sizes[block] as usize)
            .ok()?;

        let mut current = Vec::with_capacity(key.len());
        let mut rest = raw.as_slice();
        let mut idx = 0;
        while let Some((&shared, tail)) = rest.split_first() {
            let end = tail.iter().position(|&byte| byte == b'\n')?;
            current.truncate(shared as usize);
            current.extend_from_slice(&tail[..end]);
            match current.as_slice().cmp(key.as_bytes()) {
                Ordering::Less => {}
                Ordering::Equal => return Some(block * BLOCK_KEYS + idx),
                Ordering::Greater => return None,
            }
            rest = &tail[end + 1..];
            idx += 1;
        }
        None
    }
}

/// Collects entries in download order, then sorts and compresses them into [`HttpEntries`].
#[derive(Default)]
pub(crate) struct HttpEntriesBuilder {
    keys: String,
    spans: Vec<(u32, u32)>,
    values: Vec<Value<'static>>,
}

struct Blocks {
    first_keys: Vec<Box<str>>,
    blocks: Vec<Box<[u8]>>,
    block_sizes: Vec<u32>,
    order: Vec<u32>,
}

impl Blocks {
    /// Sorted, distinct keys with the index of their entry, as compressed blocks.
    fn compress(entries: &[(&str, u32)]) -> std::io::Result<Self> {
        let mut out = Blocks {
            first_keys: Vec::with_capacity(entries.len().div_ceil(BLOCK_KEYS)),
            blocks: Vec::with_capacity(entries.len().div_ceil(BLOCK_KEYS)),
            block_sizes: Vec::with_capacity(entries.len().div_ceil(BLOCK_KEYS)),
            order: entries.iter().map(|(_, idx)| *idx).collect(),
        };
        let mut raw = Vec::new();
        for chunk in entries.chunks(BLOCK_KEYS) {
            raw.clear();
            let mut previous: &[u8] = &[];
            for (key, _) in chunk {
                let key = key.as_bytes();
                let shared = key
                    .iter()
                    .zip(previous)
                    .take_while(|(a, b)| a == b)
                    .count()
                    .min(u8::MAX as usize);
                raw.push(shared as u8);
                raw.extend_from_slice(&key[shared..]);
                raw.push(b'\n');
                previous = key;
            }
            out.first_keys.push(chunk[0].0.into());
            out.block_sizes
                .push(u32::try_from(raw.len()).map_err(std::io::Error::other)?);
            out.blocks
                .push(zstd::bulk::compress(&raw, BLOCK_LEVEL)?.into_boxed_slice());
        }
        Ok(out)
    }

    fn size(&self) -> usize {
        self.blocks.iter().map(|block| block.len()).sum::<usize>()
            + self.first_keys.iter().map(|key| key.len()).sum::<usize>()
    }
}

impl HttpEntriesBuilder {
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn insert(&mut self, key: &str, value: Value<'static>) {
        // Keys are stored one per line within a block.
        if key.contains('\n') {
            return;
        }
        let (Ok(start), Ok(len)) = (u32::try_from(self.keys.len()), u32::try_from(key.len()))
        else {
            return;
        };
        if start.checked_add(len).is_none() {
            return;
        }
        self.keys.push_str(key);
        self.spans.push((start, len));

        // Plain lists only hold the value 1, so values are stored from the first other one.
        if !self.values.is_empty() || !matches!(value, Value::Integer(1)) {
            self.values.resize(self.spans.len() - 1, Value::Integer(1));
            self.values.push(value);
        }
    }

    pub fn build(self) -> std::io::Result<HttpEntries> {
        let key = |idx: u32| {
            let (start, len) = self.spans[idx as usize];
            &self.keys[start as usize..(start + len) as usize]
        };

        // Sort by key, and for a repeated key keep the last one downloaded, like a map insert.
        let mut order = (0..self.spans.len() as u32).collect::<Vec<_>>();
        order.sort_unstable_by(|a, b| key(*a).cmp(key(*b)).then(b.cmp(a)));
        order.dedup_by(|next, kept| key(*next) == key(*kept));

        let forward = order.iter().map(|idx| (key(*idx), *idx)).collect::<Vec<_>>();
        let reversed_keys = order
            .iter()
            .map(|idx| key(*idx).chars().rev().collect::<String>())
            .collect::<Vec<_>>();
        let mut backward = reversed_keys
            .iter()
            .zip(&order)
            .map(|(key, idx)| (key.as_str(), *idx))
            .collect::<Vec<_>>();
        backward.sort_unstable_by(|a, b| a.0.cmp(b.0));

        let forward = Blocks::compress(&forward)?;
        let backward = Blocks::compress(&backward)?;
        let reversed = backward.size() < forward.size();
        let blocks = if reversed { backward } else { forward };

        let values = (!self.values.is_empty()).then(|| {
            blocks
                .order
                .iter()
                .map(|idx| {
                    self.values
                        .get(*idx as usize)
                        .cloned()
                        .unwrap_or(Value::Integer(1))
                })
                .collect()
        });

        Ok(HttpEntries {
            first_keys: blocks.first_keys.into_boxed_slice(),
            blocks: blocks.blocks.into_boxed_slice(),
            block_sizes: blocks.block_sizes.into_boxed_slice(),
            reversed,
            len: blocks.order.len(),
            values,
        })
    }
}

#[cfg(stalwart_tests)]
#[rustfmt::skip]
#[path = "../../../../../../stalwart-tests/unit/store/src/backend/http/test_support.rs"]
mod test_support;
