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

/// The entries of a downloaded list. Lists hold up to hundreds of thousands of short keys,
/// so instead of a hash map with one allocation per key, the keys are sorted and stored
/// back to back in a single string and found by binary search. Each entry then costs its
/// own bytes plus a 4 byte offset. Values are only kept when the list has a value column.
#[derive(Debug, Default)]
pub struct HttpEntries {
    keys: Box<str>,
    ends: Box<[u32]>,
    values: Option<Box<[Value<'static>]>>,
}

impl HttpEntries {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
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

    fn key(&self, idx: usize) -> &str {
        let start = idx.checked_sub(1).map_or(0, |prev| self.ends[prev] as usize);
        &self.keys[start..self.ends[idx] as usize]
    }

    fn position(&self, key: &str) -> Option<usize> {
        let (mut low, mut high) = (0, self.ends.len());
        while low < high {
            let mid = low + (high - low) / 2;
            match self.key(mid).cmp(key) {
                Ordering::Less => low = mid + 1,
                Ordering::Greater => high = mid,
                Ordering::Equal => return Some(mid),
            }
        }
        None
    }
}

/// Collects entries in download order, then sorts and packs them into [`HttpEntries`].
#[derive(Default)]
pub(crate) struct HttpEntriesBuilder {
    keys: String,
    spans: Vec<(u32, u32)>,
    values: Vec<Value<'static>>,
}

impl HttpEntriesBuilder {
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn insert(&mut self, key: &str, value: Value<'static>) {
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

    pub fn build(self) -> HttpEntries {
        let key = |idx: u32| {
            let (start, len) = self.spans[idx as usize];
            &self.keys[start as usize..(start + len) as usize]
        };

        // Sort by key, and for a repeated key keep the last one downloaded, like a map insert.
        let mut order = (0..self.spans.len() as u32).collect::<Vec<_>>();
        order.sort_unstable_by(|a, b| key(*a).cmp(key(*b)).then(b.cmp(a)));
        order.dedup_by(|next, kept| key(*next) == key(*kept));

        let mut keys = String::with_capacity(order.iter().map(|idx| key(*idx).len()).sum());
        let mut ends = Vec::with_capacity(order.len());
        for idx in &order {
            keys.push_str(key(*idx));
            ends.push(keys.len() as u32);
        }
        let values = (!self.values.is_empty()).then(|| {
            order
                .iter()
                .map(|idx| {
                    self.values
                        .get(*idx as usize)
                        .cloned()
                        .unwrap_or(Value::Integer(1))
                })
                .collect()
        });

        HttpEntries {
            keys: keys.into_boxed_str(),
            ends: ends.into_boxed_slice(),
            values,
        }
    }
}

#[cfg(stalwart_tests)]
#[rustfmt::skip]
#[path = "../../../../../../stalwart-tests/unit/store/src/backend/http/test_support.rs"]
mod test_support;
