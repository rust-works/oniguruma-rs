//! The named-group table of `regparse.c`. C keeps it in an `st.c` hash table, whose bin order is
//! the order `onig_foreach_name` visits names in, so that table is reproduced here.

use alloc::vec::Vec;

use crate::bytes::{Bytes, Groups};
use crate::types::*;

const ST_DEFAULT_MAX_DENSITY: usize = 5;
/// `new_size(INIT_NAMES_ALLOC_NUM)`.
const INIT_NUM_BINS: usize = 11;

/// The primes of `st.c`.
const PRIMES: [usize; 28] = [
    8 + 3,
    16 + 3,
    32 + 5,
    64 + 3,
    128 + 3,
    256 + 27,
    512 + 9,
    1024 + 9,
    2048 + 5,
    4096 + 3,
    8192 + 27,
    16384 + 43,
    32768 + 3,
    65536 + 45,
    131_072 + 29,
    262_144 + 3,
    524_288 + 21,
    1_048_576 + 7,
    2_097_152 + 17,
    4_194_304 + 15,
    8_388_608 + 9,
    16_777_216 + 43,
    33_554_432 + 35,
    67_108_864 + 15,
    134_217_728 + 29,
    268_435_456 + 3,
    536_870_912 + 11,
    1_073_741_824 + 85,
];

fn new_size(size: usize) -> Option<usize> {
    let mut newsize = 8;
    for &p in &PRIMES {
        if newsize > size {
            return Some(p);
        }
        newsize <<= 1;
    }
    None
}

/// `str_end_hash`.
fn str_end_hash(key: &[u8]) -> u32 {
    let mut val: u32 = 0;
    for &c in key {
        val = val.wrapping_mul(997).wrapping_add(u32::from(c));
    }
    val.wrapping_add(val >> 5)
}

/// `NameEntry`; `back_num` is `back_refs.len()`.
#[derive(Debug, Clone)]
pub struct NameEntry {
    pub name: Bytes,
    pub back_refs: Groups,
    /// The entry after it in its chain, or `NONE`.
    next: u32,
}

#[derive(Debug, Clone)]
enum Bins {
    Inline([u32; INIT_NUM_BINS]),
    Heap(Vec<u32>),
}

impl Bins {
    #[inline]
    fn as_slice(&self) -> &[u32] {
        match self {
            Self::Inline(b) => b,
            Self::Heap(v) => v,
        }
    }

    #[inline]
    fn as_mut_slice(&mut self) -> &mut [u32] {
        match self {
            Self::Inline(b) => b,
            Self::Heap(v) => v,
        }
    }
}

/// `NameTable`.
#[derive(Debug, Clone)]
pub struct NameTable {
    /// In insertion order.
    entries: Vec<NameEntry>,
    /// The first entry of each chain, or `NONE`. Inline for the initial 11 bins (up to 55 names).
    bins: Bins,
}

const NONE: u32 = u32::MAX;

impl NameTable {
    pub(super) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            bins: Bins::Inline([NONE; INIT_NUM_BINS]),
        }
    }

    fn lookup(&self, name: &[u8]) -> Option<usize> {
        if self.entries.is_empty() {
            return None;
        }
        let bins = self.bins.as_slice();
        let bin = str_end_hash(name) as usize % bins.len();
        self.chain(bins[bin])
            .find(|&i| self.entries[i].name[..] == *name)
    }

    /// The entries of the chain that starts with `first`.
    fn chain(&self, first: u32) -> impl Iterator<Item = usize> + '_ {
        let some = |i: u32| (i != NONE).then_some(i as usize);
        core::iter::successors(some(first), move |&i| some(self.entries[i].next))
    }

    /// Puts entry `i` at the head of its chain.
    fn link(&mut self, i: usize) {
        let bins = self.bins.as_mut_slice();
        let bin = str_end_hash(&self.entries[i].name) as usize % bins.len();
        self.entries[i].next = core::mem::replace(&mut bins[bin], i as u32);
    }

    /// `name_find`.
    pub fn name_find(&self, name: &[u8]) -> Option<&NameEntry> {
        self.lookup(name).map(|i| &self.entries[i])
    }

    fn rehash(&mut self) {
        let Some(n) = new_size(self.bins.as_slice().len() + 1) else {
            return;
        };
        let order: Vec<usize> = self
            .bins
            .as_slice()
            .iter()
            .flat_map(|&b| self.chain(b))
            .collect();
        self.bins = Bins::Heap(alloc::vec![NONE; n]);
        for i in order {
            self.link(i);
        }
    }

    /// The entry of `name`, made if there is none.
    pub(super) fn entry(&mut self, name: &[u8]) -> &mut NameEntry {
        let i = match self.lookup(name) {
            Some(i) => i,
            None => {
                if self.entries.len() / self.bins.as_slice().len() > ST_DEFAULT_MAX_DENSITY {
                    self.rehash();
                }
                let i = self.entries.len();
                self.entries.push(NameEntry {
                    name: Bytes::default(),
                    back_refs: Groups::default(),
                    next: NONE,
                });
                // In its place: where it is copied from, it would still be being written.
                self.entries[i].name.extend_from_slice(name);
                self.link(i);
                i
            }
        };
        &mut self.entries[i]
    }

    /// The names in `onig_foreach_name`'s order.
    pub fn iter(&self) -> impl Iterator<Item = &NameEntry> {
        let bins = if self.entries.is_empty() {
            &[]
        } else {
            self.bins.as_slice()
        };
        bins.iter()
            .flat_map(|&b| self.chain(b))
            .map(|i| &self.entries[i])
    }

    /// `onig_number_of_names`.
    pub fn onig_number_of_names(&self) -> i32 {
        self.entries.len() as i32
    }

    /// `onig_name_to_group_numbers`: the groups called `name`, in definition order.
    pub fn onig_name_to_group_numbers(&self, name: &[u8]) -> Result<&[i32], i32> {
        match self.name_find(name) {
            Some(e) => Ok(&e.back_refs),
            None => Err(ONIGERR_UNDEFINED_NAME_REFERENCE),
        }
    }

    /// `onig_renumber_name_table`: `map[old]` is the new number.
    pub fn onig_renumber_name_table(&mut self, map: &[i32]) {
        for e in &mut self.entries {
            for r in e.back_refs.iter_mut() {
                *r = map[*r as usize];
            }
        }
    }
}
