//! Lists that are mostly short: a string of bytes, and numbers of groups.

use alloc::vec::Vec;
use core::ops::{Deref, DerefMut};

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
                // most are of one, which is not worth a call
                if let (&[c], Some(to)) = (more, s.get_mut(n)) {
                    *to = c;
                    *len += 1;
                } else if let Some(to) = s.get_mut(n..n + more.len()) {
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
        Self(Repr::Short(0, [0; SHORT]))
    }
}

impl From<&[u8]> for Bytes {
    fn from(s: &[u8]) -> Self {
        let mut b = Self::default();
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

/// Numbers of groups: mostly one, which C keeps in place as well (`back_ref1`, `back_static`).
#[derive(Clone)]
pub struct Groups(Numbers);

const FEW: usize = 3;

#[derive(Clone)]
enum Numbers {
    /// The first of them.
    Few(u8, [i32; FEW]),
    Many(Vec<i32>),
}

impl Groups {
    pub fn push(&mut self, num: i32) {
        match &mut self.0 {
            Numbers::Few(len, s) => match s.get_mut(usize::from(*len)) {
                Some(to) => {
                    *to = num;
                    *len += 1;
                }
                None => {
                    let mut v = Vec::with_capacity(2 * FEW + 2);
                    v.extend_from_slice(s);
                    v.push(num);
                    self.0 = Numbers::Many(v);
                }
            },
            Numbers::Many(v) => v.push(num),
        }
    }

    pub fn truncate(&mut self, n: usize) {
        match &mut self.0 {
            Numbers::Few(len, _) => *len = usize::from(*len).min(n) as u8,
            Numbers::Many(v) => v.truncate(n),
        }
    }
}

impl Default for Groups {
    fn default() -> Self {
        Self(Numbers::Few(0, [0; FEW]))
    }
}

impl From<i32> for Groups {
    fn from(num: i32) -> Self {
        Self(Numbers::Few(1, [num, 0, 0]))
    }
}

impl From<&[i32]> for Groups {
    fn from(nums: &[i32]) -> Self {
        let mut g = Self::default();
        for &n in nums {
            g.push(n);
        }
        g
    }
}

impl Deref for Groups {
    type Target = [i32];

    #[inline]
    fn deref(&self) -> &[i32] {
        match &self.0 {
            Numbers::Few(len, s) => &s[..usize::from(*len).min(FEW)],
            Numbers::Many(v) => v,
        }
    }
}

impl DerefMut for Groups {
    #[inline]
    fn deref_mut(&mut self) -> &mut [i32] {
        match &mut self.0 {
            Numbers::Few(len, s) => &mut s[..usize::from(*len).min(FEW)],
            Numbers::Many(v) => v,
        }
    }
}

impl core::fmt::Debug for Groups {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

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

    #[test]
    fn groups_grow_and_shrink_like_a_vec() {
        let (mut g, mut v) = (Groups::default(), Vec::new());
        for n in 0..10 {
            assert_eq!(*g, *v);
            assert_eq!(*Groups::from(&v[..]), *v);
            g.push(n);
            v.push(n);
            g[n as usize] += 1;
            v[n as usize] += 1;
        }
        for n in [11, 10, 4, 3, 1, 0] {
            g.truncate(n);
            v.truncate(n);
            assert_eq!(*g, *v);
        }
        assert_eq!(*Groups::from(7), [7]);
    }
}
