//! Slim Teddy multi-literal SIMD prefilter (8 buckets, 2- or 3-byte fingerprints).
//!
//! Each byte position `j` in `0..len` maps a byte `b` to its 8-bit bucket mask via two 16-byte
//! nibble tables: `lo[j][b & 0x0f] & hi[j][b >> 4]`. A position `p` in the haystack is a
//! candidate match iff the bitwise AND across `0..len` is non-zero.

/// 8-bucket Slim Teddy nibble masks for 2- or 3-byte prefixes (97 bytes total).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Teddy {
    pub(crate) len: u8,
    pub(crate) lo: [[u8; 16]; 3],
    pub(crate) hi: [[u8; 16]; 3],
}

const _: () = {
    assert!(core::mem::size_of::<Teddy>() == 97);
};

impl Teddy {
    /// Creates an empty Slim Teddy table for `len`-byte prefixes (`len` in `2..=3`).
    #[inline]
    pub(crate) const fn new(len: u8) -> Self {
        debug_assert!(len == 2 || len == 3);
        Self {
            len,
            lo: [[0; 16]; 3],
            hi: [[0; 16]; 3],
        }
    }

    /// Number of bytes checked per candidate position (`2` or `3`).
    #[inline(always)]
    pub(crate) const fn len(&self) -> usize {
        self.len as usize
    }

    /// Adds `byte` at position `pos` (`0..len`) to `bucket` (`0..8`).
    #[inline]
    pub(crate) fn add_byte(&mut self, pos: usize, byte: u8, bucket: u8) {
        debug_assert!(pos < self.len() && bucket < 8);
        let bit = 1u8 << bucket;
        self.lo[pos][usize::from(byte & 0x0f)] |= bit;
        self.hi[pos][usize::from(byte >> 4)] |= bit;
    }

    /// Whether offset 0 of `hay` (which must have at least `self.len()` bytes) is a candidate.
    #[inline(always)]
    pub(crate) fn matches_at(&self, hay: &[u8]) -> bool {
        let b0 = hay[0];
        let mut m = self.lo[0][usize::from(b0 & 0x0f)] & self.hi[0][usize::from(b0 >> 4)];
        if m == 0 {
            return false;
        }
        let b1 = hay[1];
        m &= self.lo[1][usize::from(b1 & 0x0f)] & self.hi[1][usize::from(b1 >> 4)];
        if self.len == 2 || m == 0 {
            return m != 0;
        }
        let b2 = hay[2];
        (m & self.lo[2][usize::from(b2 & 0x0f)] & self.hi[2][usize::from(b2 >> 4)]) != 0
    }
}

/// Scalar Slim Teddy scan over `hay`.
pub(super) fn find_scalar(teddy: &Teddy, hay: &[u8]) -> Option<usize> {
    let k = teddy.len();
    let places = hay.len().checked_sub(k - 1)?;
    (0..places).find(|&p| teddy.matches_at(&hay[p..]))
}
