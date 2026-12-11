/*
 * SPDX-FileCopyrightText: 2020 Stalwart Labs LLC <hello@stalw.art>
 *
 * SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-SEL
 */

use ahash::AHashMap;
use std::{collections::hash_map::Entry, iter, marker::PhantomData, net::IpAddr, sync::Arc};

const LOW_64: u128 = u64::MAX as u128;
const BLOCK_LEN: usize = 32;

/// Holds the serialized range tables. Only the block index of each table stays on the heap;
/// the starts, row data and AS names are written to an unlinked temporary file and read back
/// with positioned reads, so they live in the page cache, where the kernel can reclaim them.
/// When no temporary file can be written, the bytes are kept on the heap instead.
enum TableStorage {
    #[cfg(unix)]
    File(std::fs::File),
    Memory(Box<[u8]>),
}

impl TableStorage {
    fn new(bytes: Vec<u8>) -> Self {
        #[cfg(unix)]
        if let Some(file) = Self::write_temp_file(&bytes) {
            return TableStorage::File(file);
        }
        TableStorage::Memory(bytes.into_boxed_slice())
    }

    #[cfg(unix)]
    fn write_temp_file(bytes: &[u8]) -> Option<std::fs::File> {
        use std::{
            io::Write,
            sync::atomic::{AtomicU64, Ordering},
        };
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        let path = std::env::temp_dir().join(format!(
            "stalwart-asn-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .ok()?;
        let _ = std::fs::remove_file(&path);
        file.write_all(bytes).ok()?;
        Some(file)
    }

    fn read_at(&self, buf: &mut [u8], offset: usize) -> Option<()> {
        match self {
            #[cfg(unix)]
            TableStorage::File(file) => {
                std::os::unix::fs::FileExt::read_exact_at(file, buf, offset as u64).ok()
            }
            TableStorage::Memory(bytes) => {
                buf.copy_from_slice(bytes.get(offset..offset.checked_add(buf.len())?)?);
                Some(())
            }
        }
    }
}

impl Default for TableStorage {
    fn default() -> Self {
        TableStorage::Memory(Box::default())
    }
}

/// Fixed-size little-endian encoding of the values stored in the tables.
pub(crate) trait Packed: Copy {
    const SIZE: usize;

    fn pack(self, out: &mut Vec<u8>);
    fn unpack(bytes: &[u8]) -> Self;
}

macro_rules! impl_packed {
    ($($ty:ty),*) => {
        $(impl Packed for $ty {
            const SIZE: usize = std::mem::size_of::<$ty>();

            #[inline(always)]
            fn pack(self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }

            #[inline(always)]
            fn unpack(bytes: &[u8]) -> Self {
                let mut value = [0u8; std::mem::size_of::<$ty>()];
                value.copy_from_slice(&bytes[..Self::SIZE]);
                <$ty>::from_le_bytes(value)
            }
        })*
    };
}

impl_packed!(u8, u16, u32, u64, u128);

pub(crate) trait RowIndex: Packed + Eq {
    const NONE: Self;

    fn index(self) -> usize;
}

impl RowIndex for u8 {
    const NONE: Self = u8::MAX;

    #[inline(always)]
    fn index(self) -> usize {
        usize::from(self)
    }
}

impl RowIndex for u16 {
    const NONE: Self = u16::MAX;

    #[inline(always)]
    fn index(self) -> usize {
        usize::from(self)
    }
}

impl RowIndex for u32 {
    const NONE: Self = u32::MAX;

    #[inline(always)]
    fn index(self) -> usize {
        self as usize
    }
}

trait RangeBound: Packed + Ord {
    fn successor(self) -> Option<Self>;
}

impl RangeBound for u32 {
    fn successor(self) -> Option<Self> {
        self.checked_add(1)
    }
}

impl RangeBound for u128 {
    fn successor(self) -> Option<Self> {
        self.checked_add(1)
    }
}

struct Row<B, I> {
    start: B,
    end: B,
    data: I,
}

/// Sorted range starts with the row data of each range, located in a [`TableStorage`].
/// Every `BLOCK_LEN`th start is kept on the heap to find the block to read.
struct Ranges<S, I> {
    block_starts: Box<[S]>,
    len: usize,
    starts_at: usize,
    data_at: usize,
    data: PhantomData<I>,
}

enum V6Ranges<I> {
    Prefix(Ranges<u64, I>),
    Full(Ranges<u128, I>),
}

struct RangeTable<I> {
    v4: Ranges<u32, I>,
    v6: V6Ranges<I>,
}

struct RangeRows<I> {
    v4: Vec<Row<u32, I>>,
    v6: Vec<Row<u128, I>>,
}

pub struct AsnTable {
    ranges: RangeTable<u32>,
    asn_ids: Box<[u32]>,
    name_ends_at: usize,
    names_at: usize,
    storage: TableStorage,
}

pub struct CountryTable {
    ranges: CountryRanges,
    codes: Box<[Arc<str>]>,
    storage: TableStorage,
}

enum CountryRanges {
    Narrow(RangeTable<u8>),
    Wide(RangeTable<u16>),
}

#[derive(Clone, Default, Debug)]
pub struct AsnData {
    pub id: u32,
    pub name: Option<Arc<str>>,
}

pub(crate) struct AsnBuilder {
    rows: RangeRows<u32>,
    index: AHashMap<u32, u32>,
    asns: Vec<AsnData>,
}

pub(crate) struct CountryBuilder {
    rows: RangeRows<u16>,
    index: AHashMap<[u8; 3], u16>,
    codes: Vec<Arc<str>>,
}

impl<S: Packed + Ord, I: RowIndex> Ranges<S, I> {
    fn empty() -> Self {
        Ranges {
            block_starts: Box::default(),
            len: 0,
            starts_at: 0,
            data_at: 0,
            data: PhantomData,
        }
    }

    fn build<B: RangeBound, J: Copy>(
        rows: &[Row<B, J>],
        key: impl Fn(B) -> S,
        map: impl Fn(J) -> I,
        out: &mut Vec<u8>,
    ) -> Self {
        let mut block_starts = Vec::new();
        let mut data = Vec::with_capacity(rows.len());
        let starts_at = out.len();
        let mut push = |start: S, item: I| {
            if data.len() % BLOCK_LEN == 0 {
                block_starts.push(start);
            }
            start.pack(out);
            data.push(item);
        };
        for (row, gap) in with_gaps(rows) {
            push(key(row.start), map(row.data));
            if let Some(gap) = gap {
                push(key(gap), I::NONE);
            }
        }
        let data_at = out.len();
        for item in &data {
            item.pack(out);
        }
        Ranges {
            block_starts: block_starts.into_boxed_slice(),
            len: data.len(),
            starts_at,
            data_at,
            data: PhantomData,
        }
    }

    #[inline(always)]
    fn lookup(&self, storage: &TableStorage, ip: S) -> Option<usize> {
        let block = self
            .block_starts
            .partition_point(|start| *start <= ip)
            .checked_sub(1)?;
        let first = block * BLOCK_LEN;
        let count = BLOCK_LEN.min(self.len.checked_sub(first)?);
        let mut starts = [0u8; BLOCK_LEN * 16];
        let starts = &mut starts[..count * S::SIZE];
        storage.read_at(starts, self.starts_at + first * S::SIZE)?;
        let pos = starts
            .chunks_exact(S::SIZE)
            .take_while(|start| S::unpack(start) <= ip)
            .count();
        let row = first + pos.checked_sub(1)?;
        let mut data = [0u8; 4];
        let data = &mut data[..I::SIZE];
        storage.read_at(data, self.data_at + row * I::SIZE)?;
        let data = I::unpack(data);
        (data != I::NONE).then(|| data.index())
    }
}

impl<I: RowIndex> RangeTable<I> {
    fn empty() -> Self {
        RangeTable {
            v4: Ranges::empty(),
            v6: V6Ranges::Prefix(Ranges::empty()),
        }
    }

    fn build<J: Copy>(rows: &RangeRows<J>, data: impl Fn(J) -> I, out: &mut Vec<u8>) -> Self {
        let v4 = Ranges::build(&rows.v4, |bound| bound, &data, out);
        let v6 = if rows
            .v6
            .iter()
            .all(|row| row.start & LOW_64 == 0 && row.end & LOW_64 == LOW_64)
        {
            V6Ranges::Prefix(Ranges::build(
                &rows.v6,
                |bound| (bound >> 64) as u64,
                &data,
                out,
            ))
        } else {
            V6Ranges::Full(Ranges::build(&rows.v6, |bound| bound, &data, out))
        };
        RangeTable { v4, v6 }
    }

    #[inline(always)]
    fn lookup(&self, storage: &TableStorage, ip: IpAddr) -> Option<usize> {
        match ip {
            IpAddr::V4(ip) => self.v4.lookup(storage, u32::from(ip)),
            IpAddr::V6(ip) => match &self.v6 {
                V6Ranges::Prefix(ranges) => {
                    ranges.lookup(storage, (u128::from(ip) >> 64) as u64)
                }
                V6Ranges::Full(ranges) => ranges.lookup(storage, u128::from(ip)),
            },
        }
    }
}

fn with_gaps<B: RangeBound, J>(
    rows: &[Row<B, J>],
) -> impl Iterator<Item = (&Row<B, J>, Option<B>)> {
    rows.iter()
        .zip(rows.iter().skip(1).map(Some).chain(iter::once(None)))
        .map(|(row, next)| {
            let gap = row
                .end
                .successor()
                .filter(|gap| next.is_none_or(|next| next.start > *gap));
            (row, gap)
        })
}

impl<I> RangeRows<I> {
    fn new() -> Self {
        RangeRows {
            v4: Vec::new(),
            v6: Vec::new(),
        }
    }

    fn insert(&mut self, from_ip: IpAddr, to_ip: IpAddr, data: I) -> bool {
        match (from_ip, to_ip) {
            (IpAddr::V4(from), IpAddr::V4(to)) if from <= to => {
                self.v4.push(Row {
                    start: u32::from(from),
                    end: u32::from(to),
                    data,
                });
                true
            }
            (IpAddr::V6(from), IpAddr::V6(to)) if from <= to => {
                self.v6.push(Row {
                    start: u128::from(from),
                    end: u128::from(to),
                    data,
                });
                true
            }
            _ => false,
        }
    }

    fn sort(&mut self) {
        self.v4.sort_unstable_by_key(|row| row.start);
        self.v6.sort_unstable_by_key(|row| row.start);
    }

    fn is_empty(&self) -> bool {
        self.v4.is_empty() && self.v6.is_empty()
    }
}

impl AsnBuilder {
    pub(crate) fn new() -> Self {
        AsnBuilder {
            rows: RangeRows::new(),
            index: AHashMap::new(),
            asns: Vec::new(),
        }
    }

    pub(crate) fn insert(
        &mut self,
        from_ip: IpAddr,
        to_ip: IpAddr,
        asn: u32,
        name: Option<&str>,
    ) -> bool {
        let data = match self.index.entry(asn) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let Ok(data) = u32::try_from(self.asns.len()) else {
                    return false;
                };
                if data == u32::NONE {
                    return false;
                }
                self.asns.push(AsnData {
                    id: asn,
                    name: name.map(Arc::from),
                });
                *entry.insert(data)
            }
        };
        self.rows.insert(from_ip, to_ip, data)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn build(mut self) -> AsnTable {
        self.rows.sort();
        let mut out = Vec::new();
        let ranges = RangeTable::build(&self.rows, |data| data, &mut out);
        drop(self.rows);
        drop(self.index);

        // AS names, stored as their end offsets followed by the names back to back.
        let name_ends_at = out.len();
        let mut end = 0u32;
        for asn in &self.asns {
            end = end.saturating_add(asn.name.as_ref().map_or(0, |name| name.len() as u32));
            end.pack(&mut out);
        }
        let names_at = out.len();
        for asn in &self.asns {
            if let Some(name) = &asn.name {
                out.extend_from_slice(name.as_bytes());
            }
        }

        AsnTable {
            ranges,
            asn_ids: self.asns.iter().map(|asn| asn.id).collect(),
            name_ends_at,
            names_at,
            storage: TableStorage::new(out),
        }
    }
}

impl CountryBuilder {
    pub(crate) fn new() -> Self {
        CountryBuilder {
            rows: RangeRows::new(),
            index: AHashMap::new(),
            codes: Vec::new(),
        }
    }

    pub(crate) fn insert(&mut self, from_ip: IpAddr, to_ip: IpAddr, code: &str) -> bool {
        let mut key = [0u8; 3];
        for (key, byte) in key.iter_mut().zip(code.bytes()) {
            *key = byte.to_ascii_uppercase();
        }
        let data = match self.index.entry(key) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let Ok(data) = u16::try_from(self.codes.len()) else {
                    return false;
                };
                if data == u16::NONE {
                    return false;
                }
                self.codes.push(code.to_uppercase().into());
                *entry.insert(data)
            }
        };
        self.rows.insert(from_ip, to_ip, data)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn build(mut self) -> CountryTable {
        self.rows.sort();
        let mut out = Vec::new();
        let ranges = if self.codes.len() < usize::from(u8::NONE) {
            CountryRanges::Narrow(RangeTable::build(
                &self.rows,
                |data| u8::try_from(data).unwrap_or(u8::NONE),
                &mut out,
            ))
        } else {
            CountryRanges::Wide(RangeTable::build(&self.rows, |data| data, &mut out))
        };
        drop(self.rows);
        CountryTable {
            ranges,
            codes: self.codes.into_boxed_slice(),
            storage: TableStorage::new(out),
        }
    }
}

impl AsnTable {
    pub fn lookup(&self, ip: IpAddr) -> Option<AsnData> {
        let idx = self.ranges.lookup(&self.storage, ip)?;
        Some(AsnData {
            id: *self.asn_ids.get(idx)?,
            name: self.name(idx),
        })
    }

    fn name(&self, idx: usize) -> Option<Arc<str>> {
        let mut ends = [0u8; 8];
        let (start, end) = match idx.checked_sub(1) {
            Some(prev) => {
                self.storage
                    .read_at(&mut ends, self.name_ends_at + prev * u32::SIZE)?;
                (u32::unpack(&ends[..4]), u32::unpack(&ends[4..]))
            }
            None => {
                self.storage
                    .read_at(&mut ends[..4], self.name_ends_at)?;
                (0, u32::unpack(&ends[..4]))
            }
        };
        let mut name = vec![0u8; end.checked_sub(start).filter(|len| *len > 0)? as usize];
        self.storage
            .read_at(&mut name, self.names_at + start as usize)?;
        String::from_utf8(name).ok().map(Arc::from)
    }
}

impl Default for AsnTable {
    fn default() -> Self {
        AsnTable {
            ranges: RangeTable::empty(),
            asn_ids: Box::default(),
            name_ends_at: 0,
            names_at: 0,
            storage: TableStorage::default(),
        }
    }
}

impl CountryTable {
    pub fn lookup(&self, ip: IpAddr) -> Option<Arc<str>> {
        let idx = match &self.ranges {
            CountryRanges::Narrow(ranges) => ranges.lookup(&self.storage, ip),
            CountryRanges::Wide(ranges) => ranges.lookup(&self.storage, ip),
        }?;
        self.codes.get(idx).cloned()
    }
}

impl Default for CountryTable {
    fn default() -> Self {
        CountryTable {
            ranges: CountryRanges::Narrow(RangeTable::empty()),
            codes: Box::default(),
            storage: TableStorage::default(),
        }
    }
}

#[cfg(all(test, stalwart_tests))]
#[rustfmt::skip]
#[path = "../../../../../../stalwart-tests/unit/common/src/network/asn/table/tests.rs"]
mod tests;
