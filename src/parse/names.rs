//! The named-group table of `regparse.c`. C keeps it in an `st.c` hash table, whose bin order is
//! the order `onig_foreach_name` visits names in, so that table is reproduced here.

use alloc::vec::Vec;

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
    pub name: Vec<u8>,
    pub back_refs: Vec<i32>,
}

/// `NameTable`.
#[derive(Debug, Clone, Default)]
pub struct NameTable {
    /// In insertion order.
    entries: Vec<NameEntry>,
    /// Chains of indices into `entries`, head first. Empty until the first name.
    bins: Vec<Vec<usize>>,
}

impl NameTable {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bins.clear();
    }

    fn lookup(&self, name: &[u8]) -> Option<usize> {
        if self.bins.is_empty() {
            return None;
        }
        let bin = str_end_hash(name) as usize % self.bins.len();
        self.bins[bin]
            .iter()
            .copied()
            .find(|&i| self.entries[i].name == name)
    }

    /// `name_find`.
    pub fn name_find(&self, name: &[u8]) -> Option<&NameEntry> {
        self.lookup(name).map(|i| &self.entries[i])
    }

    fn rehash(&mut self) {
        let Some(n) = new_size(self.bins.len() + 1) else {
            return;
        };
        let mut new_bins: Vec<Vec<usize>> = (0..n).map(|_| Vec::new()).collect();
        for chain in &self.bins {
            for &i in chain {
                let bin = str_end_hash(&self.entries[i].name) as usize % n;
                new_bins[bin].insert(0, i);
            }
        }
        self.bins = new_bins;
    }

    /// The entry of `name`, made if there is none.
    pub(super) fn entry(&mut self, name: &[u8]) -> &mut NameEntry {
        let i = match self.lookup(name) {
            Some(i) => i,
            None => {
                if self.bins.is_empty() {
                    self.bins = (0..INIT_NUM_BINS).map(|_| Vec::new()).collect();
                }
                if self.entries.len() / self.bins.len() > ST_DEFAULT_MAX_DENSITY {
                    self.rehash();
                }
                let i = self.entries.len();
                self.entries.push(NameEntry {
                    name: name.to_vec(),
                    back_refs: Vec::new(),
                });
                let bin = str_end_hash(name) as usize % self.bins.len();
                self.bins[bin].insert(0, i);
                i
            }
        };
        &mut self.entries[i]
    }

    /// The names in `onig_foreach_name`'s order.
    pub fn iter(&self) -> impl Iterator<Item = &NameEntry> {
        self.bins.iter().flatten().map(|&i| &self.entries[i])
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
            for r in &mut e.back_refs {
                *r = map[*r as usize];
            }
        }
    }
}
