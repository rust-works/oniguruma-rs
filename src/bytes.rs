//! A string of bytes that is mostly short.

use alloc::vec::Vec;
use core::ops::Deref;

/// Bytes, held in place while there are few: most strings of patterns are, and allocating each
/// takes longer than what is done with it.
#[derive(Clone)]
pub struct Bytes(Repr);

const SHORT: usize = 30;

#[derive(Clone)]
enum Repr {
    /// The first of the bytes.
    Short(u8, [u8; SHORT]),
    Long(Vec<u8>),
}

impl Bytes {
    pub fn extend_from_slice(&mut self, more: &[u8]) {
        match &mut self.0 {
            Repr::Short(len, s) => {
                let n = usize::from(*len);
                if let Some(to) = s.get_mut(n..n + more.len()) {
                    to.copy_from_slice(more);
                    *len += more.len() as u8;
                } else {
                    let mut v = Vec::with_capacity((n + more.len()) * 2);
                    v.extend_from_slice(&s[..n]);
                    v.extend_from_slice(more);
                    self.0 = Repr::Long(v);
                }
            }
            Repr::Long(v) => v.extend_from_slice(more),
        }
    }

    pub fn truncate(&mut self, n: usize) {
        match &mut self.0 {
            Repr::Short(len, _) => *len = usize::from(*len).min(n) as u8,
            Repr::Long(v) => v.truncate(n),
        }
    }
}

impl Default for Bytes {
    fn default() -> Self {
        Bytes(Repr::Short(0, [0; SHORT]))
    }
}

impl From<&[u8]> for Bytes {
    fn from(s: &[u8]) -> Self {
        let mut b = Bytes::default();
        b.extend_from_slice(s);
        b
    }
}

impl Deref for Bytes {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        match &self.0 {
            Repr::Short(len, s) => &s[..usize::from(*len).min(SHORT)],
            Repr::Long(v) => v,
        }
    }
}

impl core::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

impl PartialEq for Bytes {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Bytes {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_and_shrinks_like_a_vec() {
        for step in [1, 7, 29, 30, 31, 100] {
            let more: Vec<u8> = (0..step).map(|i| i as u8).collect();
            let (mut b, mut v) = (Bytes::default(), Vec::new());
            for _ in 0..5 {
                b.extend_from_slice(&more);
                v.extend_from_slice(&more);
                assert_eq!(*b, *v);
                assert_eq!(b, Bytes::from(&v[..]));
            }
            for n in [v.len() + 1, v.len(), v.len() / 2, 1, 0] {
                b.truncate(n);
                v.truncate(n);
                assert_eq!(*b, *v);
            }
        }
    }
}
