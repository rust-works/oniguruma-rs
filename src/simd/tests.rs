use super::*;
use crate::types::bitset_set_bit;
use alloc::vec::Vec;

#[test]
fn every_byte_is_looked_up() {
    for c in 0..=255u8 {
        let mut set = BitSet::default();
        bitset_set_bit(&mut set, u32::from(c));
        for d in 0..=255u8 {
            let want = (c == d).then_some(0);
            assert_eq!(find(&set, &[d; 70]), want, "{c:#x} {d:#x}");
            assert_eq!(find(&set, &[d; 20]), want, "{c:#x} {d:#x}");
        }
    }
}

#[test]
fn finds_the_first_place() {
    let lens = if cfg!(miri) { 40 } else { 140 };
    let mut buf = Vec::new();
    for len in 0..lens {
        for start in 0..if cfg!(miri) { 1 } else { 33 } {
            for at in 0..=len {
                // not at `at` alone, and in the bytes around the slice as well
                buf.clear();
                buf.resize(start + len + 40, b'.');
                buf[..start].fill(0xc3);
                buf[start + at..].fill(0xc3);
                let mut set = BitSet::default();
                bitset_set_bit(&mut set, 0xc3);
                let want = (at < len).then_some(at);
                let hay = &buf[start..start + len];
                assert_eq!(find(&set, hay), want, "{len} {start} {at}");
                assert_eq!(find_bytewise(&set, hay), want);
            }
        }
    }
}

#[test]
fn finds_the_last_place() {
    let lens = if cfg!(miri) { 40 } else { 140 };
    for len in 0..lens {
        for start in 0..if cfg!(miri) { 1 } else { 33 } {
            for at in 0..=len {
                // from `at` down, and in the bytes around the slice as well
                let mut buf = alloc::vec![b'.'; start + len + 40];
                buf[..start + at].fill(0x43);
                buf[start + len..].fill(0x43);
                let mut set = BitSet::default();
                bitset_set_bit(&mut set, 0x43);
                let hay = &buf[start..start + len];
                assert_eq!(rfind(&set, hay), at.checked_sub(1), "{len} {start} {at}");
                // the last byte only counts as one that comes after
                let pair = at.min(len.saturating_sub(1)).checked_sub(1);
                assert_eq!(rfind_pair(&set, &[!0; 8], hay), pair, "{len} {start} {at}");
            }
        }
    }
}

#[test]
fn agrees_with_a_byte_at_a_time() {
    let mut x = 7u32;
    let mut next = || {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        x >> 16
    };
    for i in 0..if cfg!(miri) { 50 } else { 20_000 } {
        let mut set = BitSet::default();
        for _ in 0..1 + i % 6 {
            bitset_set_bit(&mut set, next() & 0xff);
        }
        let hay: Vec<u8> = (0..next() % 200).map(|_| next() as u8).collect();
        assert_eq!(find(&set, &hay), find_bytewise(&set, &hay));
        let mut other = BitSet::default();
        for _ in 0..1 + i % 40 {
            bitset_set_bit(&mut other, next() & 0xff);
        }
        let want = find_pair_bytewise(&set, &other, &hay);
        assert_eq!(find_pair(&set, &other, &hay), want);
        let last = rfind_bytewise(&set, &hay);
        assert_eq!(rfind(&set, &hay), last);
        let last_pair = rfind_pair_bytewise(&set, &other, &hay);
        assert_eq!(rfind_pair(&set, &other, &hay), last_pair);
        // which get only what is too short for AVX2 where there is AVX2
        #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
        if x86::level() >= x86::SSSE3 && hay.len() > ssse3::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the processor has SSSE3.
            unsafe {
                assert_eq!(ssse3::rfind(&set, &hay), last);
                assert_eq!(ssse3::rfind_pair(&set, &other, &hay), last_pair);
            }
        }
    }
}

/// `find` gives it only what is too short for AVX2 where there is AVX2.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[test]
fn ssse3_finds_the_first_place_in_long_text_too() {
    if x86::level() < x86::SSSE3 {
        return;
    }
    for c in [0, b'#', 0x7f, 0x80, 0xc3, 0xff] {
        let mut set = BitSet::default();
        bitset_set_bit(&mut set, u32::from(c));
        for len in ssse3::BLOCK..100 {
            for at in 0..=len {
                let mut hay = alloc::vec![c ^ 0x80; len];
                hay[at..].fill(c);
                #[allow(unsafe_code)]
                // SAFETY: the processor has SSSE3.
                let found = unsafe { ssse3::find(&set, &hay) };
                assert_eq!(found, (at < len).then_some(at), "{c:#x} {len} {at}");
            }
        }
    }
}

#[test]
fn byte_scanners_agree_with_bytewise() {
    let mut x = 19u32;
    let mut next = || {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        x >> 16
    };
    for c in [0u8, b'\n', b'a', 0x7f, 0x80, 0xbf, 0xc0, 0xe6, 0xf4, 0xff] {
        for len in 0..if cfg!(miri) { 40 } else { 80 } {
            let mut hay = alloc::vec![c ^ 0x55; len];
            assert_eq!(find_byte(c, &hay), None);
            assert_eq!(rfind_byte(c, &hay), None);
            assert_eq!(count_and_last_byte(c, &hay), (0, None));
            if len > 0 {
                for at in [0, len / 2, len - 1] {
                    hay.fill(c ^ 0x55);
                    hay[at] = c;
                    assert_eq!(find_byte(c, &hay), Some(at));
                    assert_eq!(rfind_byte(c, &hay), Some(at));
                    assert_eq!(count_and_last_byte(c, &hay), (1, Some(at)));
                }
            }
        }
    }
    // Exercises NEON's 255-block accumulator flush as well (> 4080 bytes).
    if !cfg!(miri) {
        let mut big = alloc::vec![b'x'; 5000];
        for i in (0..big.len()).step_by(3) {
            big[i] = 0xe6;
        }
        assert_eq!(
            count_and_last_byte(0xe6, &big),
            count_and_last_byte_bytewise(0xe6, &big)
        );
    }
    for _ in 0..if cfg!(miri) { 50 } else { 5_000 } {
        let c = next() as u8;
        let hay: Vec<u8> = (0..next() % 200).map(|_| next() as u8).collect();
        assert_eq!(find_byte(c, &hay), hay.iter().position(|&d| d == c));
        assert_eq!(rfind_byte(c, &hay), hay.iter().rposition(|&d| d == c));
        assert_eq!(
            count_and_last_byte(c, &hay),
            count_and_last_byte_bytewise(c, &hay)
        );
    }
}

#[test]
fn utf8_scanners_agree_with_scalar() {
    fn check(hay: &[u8], c: u8, ml: bool) {
        let stop = if ml { None } else { Some(b'\n') };
        let (done, n) = scan_utf8_any(hay, stop);
        assert!(done <= hay.len());
        let mut p = 0;
        let mut chars = 0;
        while p < done {
            let b = hay[p];
            if b < 0x80 {
                assert_ne!(Some(b), stop, "stopped byte in prefix at {p}");
                p += 1;
            } else {
                let len = match hay[p..done] {
                    [0xc0..=0xdf, 0x80..=0xbf, ..] => 2,
                    [0xe0..=0xef, 0x80..=0xbf, 0x80..=0xbf, ..] => 3,
                    [0xf0..=0xf4, 0x80..=0xbf, 0x80..=0xbf, 0x80..=0xbf, ..] => 4,
                    _ => panic!("non-clean utf8 in prefix at {p}: {:?}", &hay[p..done]),
                };
                p += len;
            }
            chars += 1;
        }
        assert_eq!(p, done);
        assert_eq!(n, chars);

        if c & 0xc0 != 0x80 {
            let (p_done, p_count, p_last) = scan_utf8_peek(hay, c, stop);
            assert_eq!(p_done, done);
            let (want_count, want_last) = count_and_last_byte_bytewise(c, &hay[..p_done]);
            assert_eq!((p_count, p_last), (want_count, want_last));
            #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
            if hay.len() >= sse2::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the target has SSE2.
                let (s_done, s_n) = unsafe { sse2::scan_utf8_any(hay, stop) };
                assert!(s_done <= hay.len());
                assert_eq!(
                    s_n,
                    hay[..s_done].iter().filter(|&&b| b & 0xc0 != 0x80).count()
                );
                #[allow(unsafe_code)]
                // SAFETY: the target has SSE2.
                let (sp_done, sp_count, sp_last) = unsafe { sse2::scan_utf8_peek(hay, c, stop) };
                assert_eq!(sp_done, s_done);
                let (w_count, w_last) = count_and_last_byte_bytewise(c, &hay[..sp_done]);
                assert_eq!((sp_count, sp_last), (w_count, w_last));
            }
        }
    }

    // Straddling 2/3/4-byte chars at every offset around 16- and 32-byte boundaries,
    // including when the straddling char's lead byte equals `c`.
    let samples: &[&[u8]] = &[
        b"a",
        "é".as_bytes(),
        "漢".as_bytes(),
        "😀".as_bytes(),
        &[0xc0, 0x80],
        &[0xed, 0xa0, 0x80],
    ];
    let trailers: &[&[u8]] = &[
        b"",
        b"\n",
        b"a",
        &[0x80],
        &[0xe6],
        &[0xe6, 0x80],
        &[0xe6, b'a', b'b'],
        &[0xf5, 0x80, 0x80, 0x80],
        &[0xff],
    ];
    for lead in 0..=if cfg!(miri) { 20 } else { 36 } {
        for &mid in samples {
            for &tail in trailers {
                let mut buf = alloc::vec![b'a'; lead];
                buf.extend_from_slice(mid);
                buf.extend_from_slice(tail);
                for &c in &[b'a', b'\n', 0xc3, 0xe6, 0xf0, 0xff] {
                    check(&buf, c, false);
                    check(&buf, c, true);
                }
                // Also with a second matching char before the straddling char.
                if lead >= 4 {
                    buf[0..3].copy_from_slice("漢".as_bytes());
                    check(&buf, 0xe6, false);
                    check(&buf, 0xe6, true);
                }
            }
        }
    }

    // Long valid UTF-8 (> 255 * 16 bytes) to exercise accumulator flushes.
    if !cfg!(miri) {
        let long: Vec<u8> = "あ漢é😀x\n".repeat(400).into_bytes();
        for &c in &[b'x', 0xc3, 0xe3, 0xe6, 0xf0] {
            check(&long, c, false);
            check(&long, c, true);
        }
        let long_no_nl: Vec<u8> = "あ漢é😀x".repeat(500).into_bytes();
        for &c in &[b'x', 0xc3, 0xe3, 0xe6, 0xf0] {
            check(&long_no_nl, c, false);
            check(&long_no_nl, c, true);
        }
    }
}

#[test]
fn rfind_exact_agrees_with_naive() {
    let mut x = 98765u32;
    let mut next = |n: usize| {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (x >> 16) as usize % n
    };
    let bytes = [b'a', b'b', b'c', 0x00, 0x01, 0x7f, 0x80, 0xff];
    for _ in 0..if cfg!(miri) { 100 } else { 40_000 } {
        let kinds = 1 + next(bytes.len());
        let hay: Vec<u8> = (0..next(160)).map(|_| bytes[next(kinds)]).collect();
        let target: Vec<u8> = (0..1 + next(8)).map(|_| bytes[next(kinds)]).collect();
        let i = next(target.len());
        let j = i + next(target.len() - i);
        let pair = (i as u8, j as u8);
        let want = hay
            .len()
            .checked_sub(target.len())
            .and_then(|max_p| (0..=max_p).rev().find(|&p| hay[p..].starts_with(&target)));
        assert_eq!(
            rfind_exact(&target, pair, &hay),
            want,
            "{target:?} {pair:?} {hay:?}"
        );
        if let Some(places) = (hay.len() + 1).checked_sub(target.len()) {
            let (at_a, at_b) = (&hay[i..i + places], &hay[j..j + places]);
            let is_at = |p: usize| starts_with(&hay[p..], &target);
            let by_words = rfind_two_by_words(target[i], target[j], at_a, at_b, is_at);
            assert_eq!(by_words, want, "words {target:?} {pair:?} {hay:?}");
            #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
            if places >= sse2::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the target has SSE2.
                let by_sse2 = unsafe { sse2::rfind_two(target[i], target[j], at_a, at_b, is_at) };
                assert_eq!(by_sse2, want, "sse2 {target:?} {pair:?} {hay:?}");
            }
        }
    }
}

#[test]
fn find_not_byte_agrees_with_bytewise() {
    let lens = if cfg!(miri) { 40 } else { 140 };
    let starts = if cfg!(miri) { 1 } else { 17 };
    let mut buf = Vec::new();
    for c in [0u8, b'a', 0x7f, 0x80, 0xff] {
        for len in 0..lens {
            for start in 0..starts {
                buf.clear();
                buf.resize(start + len + 40, c ^ 0x55);
                buf[start..start + len].fill(c);
                let hay = &buf[start..start + len];
                assert_eq!(find_not_byte(c, hay), None, "{c:#x} {len} {start}");
                for at in [0, len / 2, len.saturating_sub(1)] {
                    if at < len {
                        buf[start..start + len].fill(c);
                        buf[start + at] = c ^ 0x55;
                        let hay = &buf[start..start + len];
                        assert_eq!(find_not_byte(c, hay), Some(at), "{c:#x} {len} {start} {at}");
                        assert_eq!(find_byte(c ^ 0x55, hay), Some(at));
                    }
                }
            }
        }
    }
}

#[test]
fn find_non_ascii_or_bytes_agrees_with_bytewise() {
    let lens = if cfg!(miri) { 40 } else { 140 };
    let starts = if cfg!(miri) { 1 } else { 17 };
    let mut buf = Vec::new();
    let pairs = [
        (None, None),
        (Some(b'\n'), None),
        (None, Some(b'z')),
        (Some(b'('), Some(b')')),
        (Some(b'a'), Some(b'a')),
        (Some(0x80), Some(b'z')),
        (Some(0xff), Some(0xfe)),
    ];
    for (c1, c2) in pairs {
        for len in 0..lens {
            for start in 0..starts {
                buf.clear();
                buf.resize(start + len + 40, 0xc3);
                buf[start..start + len].fill(b'x');
                let hay = &buf[start..start + len];
                let want = find_non_ascii_or_bytes_bytewise(c1, c2, hay);
                assert_eq!(find_non_ascii_or_bytes(c1, c2, hay), want);
                for &needle in &[0x80u8, 0xe6, b'\n', b'z', b'(', b')', b'a'] {
                    for at in [0, 15, 16, 31, 32, 63, 64, len.saturating_sub(1)] {
                        if at < len {
                            buf[start..start + len].fill(b'x');
                            buf[start + at] = needle;
                            let hay = &buf[start..start + len];
                            let want = find_non_ascii_or_bytes_bytewise(c1, c2, hay);
                            assert_eq!(
                                find_non_ascii_or_bytes(c1, c2, hay),
                                want,
                                "{c1:?} {c2:?} {needle:#x} {len} {start} {at}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn find_pair_all_b_fast_path_agrees() {
    let mut set = BitSet::default();
    bitset_set_bit(&mut set, u32::from(b'a'));
    bitset_set_bit(&mut set, 0xe6);
    let all = [!0; 8];
    for len in 0..if cfg!(miri) { 40 } else { 140 } {
        let mut hay = alloc::vec![b'x'; len];
        assert_eq!(
            find_pair(&set, &all, &hay),
            find_pair_bytewise(&set, &all, &hay)
        );
        assert_eq!(
            rfind_pair(&set, &all, &hay),
            rfind_pair_bytewise(&set, &all, &hay)
        );
        if len > 0 {
            // Match only at the very last byte must still return None!
            hay[len - 1] = b'a';
            assert_eq!(find_pair(&set, &all, &hay), None, "last byte len={len}");
            assert_eq!(rfind_pair(&set, &all, &hay), None, "last byte len={len}");
            hay[len - 1] = 0xe6;
            assert_eq!(
                find_pair(&set, &all, &hay),
                None,
                "last non-ascii len={len}"
            );
            assert_eq!(
                rfind_pair(&set, &all, &hay),
                None,
                "last non-ascii len={len}"
            );
        }
        if len >= 2 {
            hay.fill(b'x');
            hay[len - 2] = b'a';
            assert_eq!(find_pair(&set, &all, &hay), Some(len - 2));
            assert_eq!(rfind_pair(&set, &all, &hay), Some(len - 2));
        }
    }
}

#[test]
fn scan_utf8_set_and_peek_stop_agree_with_scalar() {
    fn check_set(hay: &[u8], stop: &BitSet) {
        let (done, n) = scan_utf8_set(hay, stop);
        assert!(done <= hay.len());
        let mut p = 0;
        let mut chars = 0;
        while p < done {
            let b = hay[p];
            assert!(
                !bitset_at(stop, u32::from(b)),
                "stop byte {b:#x} at char start {p}"
            );
            if b < 0x80 {
                p += 1;
            } else {
                let len = match hay[p..done] {
                    [0xc0..=0xdf, 0x80..=0xbf, ..] => 2,
                    [0xe0..=0xef, 0x80..=0xbf, 0x80..=0xbf, ..] => 3,
                    [0xf0..=0xf4, 0x80..=0xbf, 0x80..=0xbf, 0x80..=0xbf, ..] => 4,
                    _ => panic!("non-clean utf8 at {p}: {:?}", &hay[p..done]),
                };
                p += len;
            }
            chars += 1;
        }
        assert_eq!(p, done);
        assert_eq!(n, chars);
    }

    // 0, 1, 2, 3, and many stop bytes, plus continuation bytes in `stop`.
    let mut s0 = BitSet::default();
    let mut s1 = BitSet::default();
    bitset_set_bit(&mut s1, u32::from(b'z'));
    let mut s2 = s1;
    bitset_set_bit(&mut s2, 0xe6);
    let mut s3 = s2;
    bitset_set_bit(&mut s3, u32::from(b'\n'));
    let mut s_cont = s3;
    // Setting continuation bytes must not break char-start semantics.
    for b in 0x80..=0xbf {
        bitset_set_bit(&mut s_cont, b);
    }
    // Only continuation bytes set -> behaves as 0 active stops.
    let mut s_only_cont = BitSet::default();
    for b in 0x80..=0xbf {
        bitset_set_bit(&mut s_only_cont, b);
    }
    let sets = [s0, s1, s2, s3, s_cont, s_only_cont];

    let base = "あé😀abc123あé😀".repeat(6);
    for len in 0..=if cfg!(miri) { 40 } else { base.len() } {
        let slice = &base.as_bytes()[..len];
        for set in &sets {
            check_set(slice, set);
        }
        let (pd, pc, pl) = scan_utf8_peek(slice, 0xe3, Some(b'z'));
        assert!(pd <= slice.len());
        assert_eq!((pc, pl), count_and_last_byte_bytewise(0xe3, &slice[..pd]));
    }

    // Insert stop bytes and malformed bytes at various offsets around 16/32/64 boundaries.
    for at in [0usize, 1, 15, 16, 17, 31, 32, 33, 63, 64, 65] {
        for &bad in &[b'z', b'\n', 0xe6, 0x80, 0xf5, 0xff] {
            let mut buf = "あéx".repeat(30).into_bytes();
            if at < buf.len() {
                buf[at] = bad;
                for set in &sets {
                    check_set(&buf, set);
                }
                let (pd, pc, pl) = scan_utf8_peek(&buf, 0xe3, Some(b'z'));
                assert!(!buf[..pd].contains(&b'z'));
                assert_eq!((pc, pl), count_and_last_byte_bytewise(0xe3, &buf[..pd]));
            }
        }
    }

    // Long input (> 255 * 16 bytes) for NEON 255-block flush.
    if !cfg!(miri) {
        let long = "あé😀abc".repeat(600).into_bytes();
        for set in &sets {
            check_set(&long, set);
        }
        let (done, chars) = scan_utf8_set(&long, &s3);
        assert!(done >= long.len() - 67);
        assert_eq!(
            chars,
            core::str::from_utf8(&long[..done]).unwrap().chars().count()
        );
    }

    // `up_to_two_ascii`
    assert_eq!(up_to_two_ascii(&[0; 4]), Some((None, None)));
    s0[0] = 1 << b'\n';
    assert_eq!(
        up_to_two_ascii(&[s0[0], 0, 0, 0]),
        Some((Some(b'\n'), None))
    );
    s0[3] = 1 << (b'z' - 96);
    assert_eq!(
        up_to_two_ascii(&[s0[0], 0, 0, s0[3]]),
        Some((Some(b'\n'), Some(b'z')))
    );
    s0[1] = 1;
    assert_eq!(up_to_two_ascii(&[s0[0], s0[1], 0, s0[3]]), None);
}

#[test]
fn find_special_sets_and_unroll_boundaries() {
    // ASCII-only (`set[4..8] == [0; 4]`), all-non-ASCII (`set[4..8] == [!0; 4]`), and mixed.
    let mut ascii_only = BitSet::default();
    for &b in b"az09\x00\x7f" {
        bitset_set_bit(&mut ascii_only, u32::from(b));
    }
    let mut all_non_ascii = ascii_only;
    all_non_ascii[4..8].fill(!0);
    let mut mixed = ascii_only;
    bitset_set_bit(&mut mixed, 0xc3);
    bitset_set_bit(&mut mixed, 0xff);

    let sets = [ascii_only, all_non_ascii, mixed];
    let lens: &[usize] = if cfg!(miri) {
        &[0, 1, 7, 8, 15, 16, 17, 32]
    } else {
        &[
            0, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 79, 80, 81, 127, 128, 129, 159, 160,
            161, 200,
        ]
    };
    for set in &sets {
        for &len in lens {
            let mut hay = alloc::vec![b'x'; len];
            assert_eq!(find(set, &hay), find_bytewise(set, &hay));
            for &needle in &[0x00u8, b'a', 0x7f, 0x80, 0xc3, 0xe6, 0xff] {
                for &at in &[
                    0,
                    1,
                    7,
                    8,
                    15,
                    16,
                    31,
                    32,
                    63,
                    64,
                    79,
                    80,
                    127,
                    128,
                    159,
                    160,
                    len.saturating_sub(1),
                ] {
                    if at < len {
                        hay.fill(b'x');
                        hay[at] = needle;
                        let want = find_bytewise(set, &hay);
                        assert_eq!(
                            find(set, &hay),
                            want,
                            "len={len} at={at} needle={needle:#x}"
                        );
                        #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
                        if x86::level() >= x86::SSSE3 && hay.len() >= ssse3::BLOCK {
                            #[allow(unsafe_code)]
                            // SAFETY: the processor has SSSE3.
                            let got = unsafe { ssse3::find(set, &hay) };
                            assert_eq!(got, want, "ssse3 len={len} at={at} needle={needle:#x}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn swar_and_eq_same_len_and_sad_flushes() {
    // 8..16 byte SWAR paths for `find_byte`, `find_not_byte`, `find_non_ascii_or_bytes`.
    for len in 8..16 {
        for &c in &[0u8, b'a', 0x7f, 0x80, 0xff] {
            let mut hay = alloc::vec![c ^ 0x55; len];
            assert_eq!(find_byte(c, &hay), None);
            assert_eq!(find_byte_swar(c, &hay), None);
            for at in 0..len {
                hay.fill(c ^ 0x55);
                hay[at] = c;
                assert_eq!(find_byte(c, &hay), Some(at));
                assert_eq!(find_byte_swar(c, &hay), Some(at));
            }
            hay.fill(c);
            assert_eq!(find_not_byte(c, &hay), None);
            assert_eq!(find_not_byte_swar(c, &hay), None);
            for at in 0..len {
                hay.fill(c);
                hay[at] = c ^ 0x55;
                assert_eq!(find_not_byte(c, &hay), Some(at));
                assert_eq!(find_not_byte_swar(c, &hay), Some(at));
            }
        }
        for (c1, c2) in [(None, None), (Some(0), None), (Some(b'\n'), Some(0x7f))] {
            let mut hay = alloc::vec![b'x'; len];
            assert_eq!(find_non_ascii_or_bytes(c1, c2, &hay), None);
            for &needle in &[0u8, b'\n', 0x7f, 0x80, 0xff] {
                for at in 0..len {
                    hay.fill(b'x');
                    hay[at] = needle;
                    let want = find_non_ascii_or_bytes_bytewise(c1, c2, &hay);
                    assert_eq!(find_non_ascii_or_bytes(c1, c2, &hay), want);
                    assert_eq!(find_non_ascii_or_bytes_swar(c1, c2, &hay), want);
                }
            }
        }
    }

    // `eq_same_len` for lengths 0..=40.
    for len in 0..=40 {
        let a: Vec<u8> = (0..len).map(|i| (i * 37 + 1) as u8).collect();
        let mut b = a.clone();
        assert!(eq_same_len(&a, &b));
        for i in 0..len {
            b[i] ^= 1;
            assert!(!eq_same_len(&a, &b), "len={len} i={i}");
            b[i] ^= 1;
        }
    }

    // > 8160-byte inputs to force 255-block SAD accumulator flushes on SSE2, SSSE3, AVX2, NEON.
    if !cfg!(miri) {
        let mut big = "あ漢é😀x".repeat(1200).into_bytes();
        assert!(big.len() > 255 * 32 + 100);
        let (n, last) = count_and_last_byte(0xe6, &big);
        assert_eq!((n, last), count_and_last_byte_bytewise(0xe6, &big));
        let (done, chars) = scan_utf8_any(&big, Some(b'\n'));
        assert!(done > 8160);
        assert_eq!(
            chars,
            core::str::from_utf8(&big[..done]).unwrap().chars().count()
        );
        let mut s3 = BitSet::default();
        for &b in b"\nzq" {
            bitset_set_bit(&mut s3, u32::from(b));
        }
        let (sdone, schars) = scan_utf8_set(&big, &s3);
        assert_eq!((sdone, schars), (done, chars));
        let (pdone, pcnt, plast) = scan_utf8_peek(&big, 0xe6, Some(b'\n'));
        assert_eq!(pdone, done);
        assert_eq!(
            (pcnt, plast),
            count_and_last_byte_bytewise(0xe6, &big[..pdone])
        );

        // Early break inside the second 255-block group after flush.
        big[8500] = b'\n';
        let (done2, chars2) = scan_utf8_any(&big, Some(b'\n'));
        assert!(done2 <= 8500 && done2 > 8160);
        assert_eq!(
            chars2,
            core::str::from_utf8(&big[..done2]).unwrap().chars().count()
        );
        let (pdone2, pcnt2, plast2) = scan_utf8_peek(&big, 0xe6, Some(b'\n'));
        assert_eq!(pdone2, done2);
        assert_eq!(
            (pcnt2, plast2),
            count_and_last_byte_bytewise(0xe6, &big[..pdone2])
        );
        let (sdone2, schars2) = scan_utf8_set(&big, &s3);
        assert_eq!((sdone2, schars2), (done2, chars2));

        // Explicit `find_exact` across block-0, quad, tail, and last_chunk boundaries.
        let target = b"needle12";
        for &at in &[0usize, 1, 15, 16, 31, 32, 63, 64, 127, 128, 160, 190] {
            let mut hay = alloc::vec![b'.'; 200];
            hay[at..at + target.len()].copy_from_slice(target);
            assert_eq!(find_exact(target, (0, 7), &hay), Some(at), "at={at}");
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[test]
fn avx512_agrees_with_avx2_and_scalar() {
    if x86::level() < x86::AVX512VBMI {
        return;
    }
    // Exhaustively check `vpermb` table lookup for all 256 byte values in both even and odd
    // 16-bit lane positions with varying adjacent bytes (testing bit-5 carry from `srli_epi16`).
    for c in 0..=255u8 {
        let mut set = BitSet::default();
        bitset_set_bit(&mut set, u32::from(c));
        for adj in [0x00u8, 0x01, 0x07, 0x80, 0xff] {
            if adj == c {
                continue;
            }
            for at in [0usize, 1, 62, 63, 64, 65] {
                let mut hay = alloc::vec![adj; 70];
                hay[at] = c;
                #[allow(unsafe_code)]
                // SAFETY: x86::level() >= AVX512VBMI was verified above.
                let got = unsafe { avx512::find(&set, &hay) };
                assert_eq!(got, Some(at), "c={c:#x} adj={adj:#x} at={at}");
            }
        }
    }

    let mut set_a = BitSet::default();
    for &b in &[0x00u8, b'a', b'\n', 0x7f, 0x80, 0xc3, 0xe6, 0xff] {
        bitset_set_bit(&mut set_a, u32::from(b));
    }
    let mut set_b = BitSet::default();
    for &b in &[b'b', b'z', 0x40, 0xa9] {
        bitset_set_bit(&mut set_b, u32::from(b));
    }

    let lens = [
        0usize, 1, 15, 16, 31, 32, 63, 64, 65, 66, 127, 128, 129, 191, 192, 193, 255, 256, 257,
        319, 320, 321, 383, 384, 385, 511, 512, 513, 575, 576, 599, 600,
    ];
    for &len in &lens {
        let mut hay = alloc::vec![b'x'; len];
        assert_eq!(find(&set_a, &hay), None);
        assert_eq!(rfind(&set_a, &hay), None);
        assert_eq!(find_pair(&set_a, &set_b, &hay), None);
        assert_eq!(rfind_pair(&set_a, &set_b, &hay), None);
        assert_eq!(find_byte(b'a', &hay), None);
        assert_eq!(rfind_byte(b'a', &hay), None);
        assert_eq!(find_not_byte(b'x', &hay), None);
        assert_eq!(find_non_ascii_or_bytes(Some(b'a'), Some(b'\n'), &hay), None);
        assert_eq!(count_and_last_byte(b'a', &hay), (0, None));

        if len >= avx512::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: x86::level() >= AVX512VBMI and len >= avx512::BLOCK.
            unsafe {
                assert_eq!(avx512::find(&set_a, &hay), avx2::find(&set_a, &hay));
                assert_eq!(avx512::rfind(&set_a, &hay), avx2::rfind(&set_a, &hay));
                assert_eq!(
                    avx512::count_and_last_byte(b'a', &hay),
                    avx2::count_and_last_byte(b'a', &hay)
                );
                if len > avx512::BLOCK {
                    assert_eq!(
                        avx512::find_pair(&set_a, &set_b, &hay),
                        avx2::find_pair(&set_a, &set_b, &hay)
                    );
                    assert_eq!(
                        avx512::rfind_pair(&set_a, &set_b, &hay),
                        avx2::rfind_pair(&set_a, &set_b, &hay)
                    );
                }
            }
        }

        for &at in &[
            0usize,
            1,
            31,
            32,
            63,
            64,
            65,
            127,
            128,
            191,
            192,
            255,
            256,
            257,
            319,
            320,
            321,
            511,
            512,
            len.saturating_sub(2),
            len.saturating_sub(1),
        ] {
            if at >= len {
                continue;
            }
            for &needle in &[b'a', b'\n', 0xc3, 0xff] {
                hay.fill(b'x');
                hay[at] = needle;
                if at + 1 < len {
                    hay[at + 1] = b'b';
                }
                let want_f = find_bytewise(&set_a, &hay);
                let want_r = rfind_bytewise(&set_a, &hay);
                let want_fp = find_pair_bytewise(&set_a, &set_b, &hay);
                let want_rp = rfind_pair_bytewise(&set_a, &set_b, &hay);
                assert_eq!(find(&set_a, &hay), want_f);
                assert_eq!(rfind(&set_a, &hay), want_r);
                assert_eq!(find_pair(&set_a, &set_b, &hay), want_fp);
                assert_eq!(rfind_pair(&set_a, &set_b, &hay), want_rp);
                assert_eq!(find_byte(needle, &hay), Some(at));
                assert_eq!(rfind_byte(needle, &hay), Some(at));
                assert_eq!(find_not_byte(b'x', &hay), Some(at));
                assert_eq!(count_and_last_byte(needle, &hay), (1, Some(at)));
                if len >= avx512::BLOCK {
                    #[allow(unsafe_code)]
                    // SAFETY: x86::level() >= AVX512VBMI and len >= avx512::BLOCK.
                    unsafe {
                        assert_eq!(avx512::find(&set_a, &hay), want_f);
                        assert_eq!(avx512::rfind(&set_a, &hay), want_r);
                        assert_eq!(
                            avx512::count_and_last_byte(needle, &hay),
                            count_and_last_byte_bytewise(needle, &hay)
                        );
                        if len > avx512::BLOCK {
                            assert_eq!(avx512::find_pair(&set_a, &set_b, &hay), want_fp);
                            assert_eq!(avx512::rfind_pair(&set_a, &set_b, &hay), want_rp);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
#[test]
fn avx512_utf8_scanners_straddling_boundaries() {
    if x86::level() < x86::AVX512VBMI {
        return;
    }
    fn verify_clean_prefix(hay: &[u8], done: usize, chars: usize, stop: &BitSet) {
        assert!(done <= hay.len());
        let mut p = 0;
        let mut n = 0;
        while p < done {
            let b = hay[p];
            assert!(!bitset_at(stop, u32::from(b)), "stop {b:#x} at {p}");
            p += if b < 0x80 {
                1
            } else {
                match hay[p..done] {
                    [0xc0..=0xdf, 0x80..=0xbf, ..] => 2,
                    [0xe0..=0xef, 0x80..=0xbf, 0x80..=0xbf, ..] => 3,
                    [0xf0..=0xf4, 0x80..=0xbf, 0x80..=0xbf, 0x80..=0xbf, ..] => 4,
                    _ => panic!("non-clean utf8 at {p}: {:?}", &hay[p..done]),
                }
            };
            n += 1;
        }
        assert_eq!((p, n), (done, chars));
    }

    let mut stop_nl = BitSet::default();
    bitset_set_bit(&mut stop_nl, u32::from(b'\n'));
    let mut stop_two = stop_nl;
    bitset_set_bit(&mut stop_two, u32::from(b'z'));
    let mut stop_set = stop_two;
    bitset_set_bit(&mut stop_set, 0xc3);
    // Include continuation bytes in `stop_set` to verify char-start masking.
    for b in 0x80..=0xbf {
        bitset_set_bit(&mut stop_set, b);
    }

    let samples: &[&[u8]] = &[
        "é".as_bytes(),
        "漢".as_bytes(),
        "😀".as_bytes(),
        &[0xc0, 0x80],
        &[0xed, 0xa0, 0x80],
    ];
    let trailers: &[&[u8]] = &[
        b"",
        b"\n",
        b"z",
        b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        &[0x80],
        &[0xe6],
        &[0xe6, 0x80],
        &[0xe6, b'a', b'b'],
        &[0xf5, 0x80, 0x80, 0x80],
        &[0xff],
    ];
    // Straddle 64, 128, and 256-byte block boundaries.
    for base in [64usize, 128, 256] {
        for lead in base - 4..=base + 3 {
            for &mid in samples {
                for &tail in trailers {
                    let mut buf = alloc::vec![b'a'; lead];
                    buf.extend_from_slice(mid);
                    buf.extend_from_slice(tail);
                    if buf.len() < avx512::BLOCK {
                        continue;
                    }
                    #[allow(unsafe_code)]
                    // SAFETY: x86::level() >= AVX512VBMI and buf.len() >= avx512::BLOCK.
                    unsafe {
                        let (d, n) = avx512::scan_utf8_any(&buf, Some(b'\n'));
                        verify_clean_prefix(&buf, d, n, &stop_nl);
                        let (d0, n0) = avx512::scan_utf8_any(&buf, None);
                        verify_clean_prefix(&buf, d0, n0, &BitSet::default());
                        let (d2, n2) = avx512::scan_utf8_any2(&buf, b'\n', b'z');
                        verify_clean_prefix(&buf, d2, n2, &stop_two);
                        let (ds, ns) = avx512::scan_utf8_set(&buf, &stop_set);
                        verify_clean_prefix(&buf, ds, ns, &stop_set);
                        for &c in &[b'a', 0xc3, 0xe6, 0xf0] {
                            let (pd, pc, pl) = avx512::scan_utf8_peek(&buf, c, Some(b'\n'));
                            assert_eq!(pd, d);
                            assert_eq!((pc, pl), count_and_last_byte_bytewise(c, &buf[..pd]));
                        }
                        // Second matching char before a straddling char whose lead is 0xe6.
                        buf[0..3].copy_from_slice("漢".as_bytes());
                        let (pd, pc, pl) = avx512::scan_utf8_peek(&buf, 0xe6, Some(b'\n'));
                        verify_clean_prefix(
                            &buf,
                            pd,
                            buf[..pd].iter().filter(|&&b| b & 0xc0 != 0x80).count(),
                            &stop_nl,
                        );
                        assert_eq!((pc, pl), count_and_last_byte_bytewise(0xe6, &buf[..pd]));
                    }
                }
            }
        }
    }

    // Clean multi-block UTF-8 up to 600 bytes: AVX-512 and AVX2 must agree identically on
    // multiples of 64 bytes.
    let mut stop_set_no_hit = stop_two;
    bitset_set_bit(&mut stop_set_no_hit, u32::from(b'q'));
    for b in 0x80..=0xbf {
        bitset_set_bit(&mut stop_set_no_hit, b);
    }
    let clean = "あ漢é😀abc".repeat(60).into_bytes();
    for &len in &[64usize, 128, 192, 256, 320, 384, 512, 576] {
        let slice = &clean[..len];
        #[allow(unsafe_code)]
        // SAFETY: x86::level() >= AVX512VBMI and slice.len() >= avx512::BLOCK.
        unsafe {
            assert_eq!(
                avx512::scan_utf8_any(slice, Some(b'\n')),
                avx2::scan_utf8_any(slice, Some(b'\n'))
            );
            assert_eq!(
                avx512::scan_utf8_any2(slice, b'\n', b'z'),
                avx2::scan_utf8_any2(slice, b'\n', b'z')
            );
            let (ds, ns) = avx512::scan_utf8_set(slice, &stop_set_no_hit);
            assert_eq!((ds, ns), avx2::scan_utf8_set(slice, &stop_set_no_hit));
            assert!(ds >= len - 3);
            assert_eq!(
                avx512::scan_utf8_peek(slice, 0xe6, Some(b'\n')),
                avx2::scan_utf8_peek(slice, 0xe6, Some(b'\n'))
            );
        }
    }
}

#[test]
fn teddy_kernels_agree_with_scalar_across_lengths_and_edges() {
    fn check_all_kernels(teddy: &Teddy, hay: &[u8]) {
        let want = teddy::find_scalar(teddy, hay);
        assert_eq!(find_teddy(teddy, hay), want, "dispatch len={}", hay.len());
        #[cfg(any(
            all(
                target_arch = "aarch64",
                target_endian = "little",
                target_feature = "neon",
                not(miri)
            ),
            all(target_arch = "x86_64", target_feature = "sse2", not(miri))
        ))]
        let places = hay.len().saturating_sub(teddy.len() - 1);
        #[cfg(all(
            target_arch = "aarch64",
            target_endian = "little",
            target_feature = "neon",
            not(miri)
        ))]
        if places >= neon::BLOCK {
            #[allow(unsafe_code)]
            // SAFETY: the target has NEON.
            let got = unsafe { neon::find_teddy(teddy, hay) };
            assert_eq!(got, want, "neon k={} len={}", teddy.len(), hay.len());
        }
        #[cfg(all(target_arch = "x86_64", target_feature = "sse2", not(miri)))]
        {
            let level = x86::level();
            if level >= x86::SSSE3 && places >= ssse3::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the processor has SSSE3.
                let got = unsafe { ssse3::find_teddy(teddy, hay) };
                assert_eq!(got, want, "ssse3 k={} len={}", teddy.len(), hay.len());
            }
            if level >= x86::AVX2 && places >= avx2::BLOCK {
                #[allow(unsafe_code)]
                // SAFETY: the processor has AVX2 and the system saves its registers.
                let got = unsafe { avx2::find_teddy(teddy, hay) };
                assert_eq!(got, want, "avx2 k={} len={}", teddy.len(), hay.len());
            }
        }
    }

    // Exercise every bucket bit `0..8` (especially bit 0 = 0x01 and bit 7 = 0x80) for k=2 and k=3.
    for k in [2u8, 3] {
        let mut teddy = Teddy::new(k);
        let needles: [&[u8]; 8] = [
            b"abc",
            b"def",
            b"ghi",
            b"jkl",
            b"mno",
            b"pqr",
            b"\x00\x7f\x80",
            b"\xc3\xbf\xff",
        ];
        for (bucket, needle) in needles.iter().enumerate() {
            for pos in 0..usize::from(k) {
                teddy.add_byte(pos, needle[pos], bucket as u8);
            }
        }

        let max_len = if cfg!(miri) { 48 } else { 300 };
        for len in 0..=max_len {
            let mut hay = alloc::vec![b'.'; len];
            check_all_kernels(&teddy, &hay);
            let k_usize = usize::from(k);
            // Partial match at the very end must return None.
            if len >= 1 {
                hay.fill(b'.');
                let n = (k_usize - 1).min(len);
                hay[len - n..].copy_from_slice(&needles[0][..n]);
                check_all_kernels(&teddy, &hay);
            }
            if len >= k_usize {
                let last = len - k_usize;
                for &at in &[
                    0, 1, 14, 15, 16, 17, 30, 31, 32, 33, 62, 63, 64, 65, 79, 80, 127, 128, 159,
                    160, last,
                ] {
                    if at <= last {
                        let needle = needles[(at + len) % needles.len()];
                        hay.fill(b'.');
                        hay[at..at + k_usize].copy_from_slice(&needle[..k_usize]);
                        check_all_kernels(&teddy, &hay);
                    }
                }
            }
        }

        // Case-insensitive nibble sets across multiple buckets (including high bit 7).
        let mut ci_table = Teddy::new(k);
        for pos in 0..usize::from(k) {
            ci_table.add_byte(pos, b"quu"[pos], 0);
            ci_table.add_byte(pos, b"QUU"[pos], 0);
            ci_table.add_byte(pos, b"cor"[pos], 7);
            ci_table.add_byte(pos, b"COR"[pos], 7);
        }
        for &len in &[0usize, 1, 2, 3, 16, 17, 18, 32, 33, 34, 80, 165] {
            let mut hay = alloc::vec![b'x'; len];
            check_all_kernels(&ci_table, &hay);
            if len >= usize::from(k) {
                let at = len - usize::from(k);
                hay[at] = b'c';
                hay[at + 1] = b'O';
                if k == 3 {
                    hay[at + 2] = b'r';
                }
                check_all_kernels(&ci_table, &hay);
            }
        }
    }

    // Randomized comparison against scalar.
    let mut x = 24681u32;
    let mut next = || {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        x >> 16
    };
    for iter in 0..if cfg!(miri) { 40 } else { 4_000 } {
        let k = if iter % 2 == 0 { 2u8 } else { 3u8 };
        let mut teddy = Teddy::new(k);
        let n_buckets = 1 + (next() as usize % 8);
        for b in 0..n_buckets {
            for pos in 0..usize::from(k) {
                teddy.add_byte(pos, next() as u8, b as u8);
            }
        }
        let len = next() as usize % if cfg!(miri) { 48 } else { 220 };
        let hay: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        check_all_kernels(&teddy, &hay);
    }
}
