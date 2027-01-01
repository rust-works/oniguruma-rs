use super::*;
use crate::types::*;
use alloc::vec::Vec;

const U: Encoding = Encoding::Utf8;
const A: Encoding = Encoding::Ascii;
const DEFAULT: OnigCaseFoldType = ONIGENC_CASE_FOLD_MIN;

fn prop(enc: Encoding, name: &[u8]) -> i32 {
    enc.property_name_to_ctype(name, 0, name.len())
}

fn fold(flag: OnigCaseFoldType, s: &str) -> Vec<u8> {
    let mut buf = [0; ONIGENC_MBC_CASE_FOLD_MAXLEN];
    let mut p = 0;
    let n = U.mbc_case_fold(flag, s.as_bytes(), &mut p, s.len(), &mut buf);
    assert_eq!(p, s.chars().next().unwrap().len_utf8());
    buf[..n].to_vec()
}

/// The other spellings of the start of `s`, as `(bytes consumed, code points)`.
fn codes(enc: Encoding, flag: OnigCaseFoldType, s: &str) -> Vec<(usize, Vec<u32>)> {
    let mut items = CaseFoldCodeItems::default();
    let n = enc.get_case_fold_codes_by_str(flag, s.as_bytes(), 0, s.len(), &mut items);
    items[..n]
        .iter()
        .map(|i| {
            (
                usize::from(i.byte_len),
                i.code[..usize::from(i.code_len)].to_vec(),
            )
        })
        .collect()
}

#[test]
fn utf8_round_trips_every_scalar_value() {
    for c in (0..=0x10ffffu32).filter_map(char::from_u32) {
        let mut buf = [0; 7];
        let n = U.code_to_mbc(c.into(), &mut buf) as usize;
        assert_eq!(n, c.len_utf8());
        assert_eq!(U.code_to_mbclen(c.into()) as usize, n);
        assert_eq!(U.mbc_enc_len(&buf, 0), n);
        assert_eq!(U.mbc_to_code(&buf, 0, n), u32::from(c));
    }
    assert_eq!(
        U.code_to_mbclen(0x20_0000),
        ONIGERR_INVALID_CODE_POINT_VALUE
    );
    assert_eq!(
        U.code_to_mbc(0x20_0000, &mut [0; 7]),
        ONIGERR_TOO_BIG_WIDE_CHAR_VALUE
    );
}

#[test]
fn malformed_utf8_is_read_as_c_reads_it() {
    // A stray continuation byte or an impossible lead is one character, its own value.
    for b in [0x80, 0xbf, 0xf5, 0xff] {
        assert_eq!(U.mbc_enc_len(&[b], 0), 1);
        assert_eq!(U.mbc_to_code(&[b], 0, 1), u32::from(b));
    }
    // Cut off by `end`: the mask follows the bytes there are.
    let s = "€".as_bytes(); // e2 82 ac
    assert_eq!(U.mbc_enc_len(s, 0), 3);
    assert_eq!(U.mbc_to_code(s, 0, 2), (0x02 << 6) | 0x02);
    assert_eq!(U.mbc_to_code(s, 0, 1), 0xe2);
    assert!(!U.is_valid_mbc_string(s, 0, 2));
    assert!(U.is_valid_mbc_string(s, 0, 3));
    assert_eq!(onigenc_strlen(U, s, 0, 2), 1);
    assert_eq!(onigenc_step(U, s, 0, 2, 1), None);
    assert_eq!(U.left_adjust_char_head(s, 0, 2), 0);
    assert_eq!(U.left_adjust_char_head(s, 1, 2), 1);
}

#[test]
fn character_types() {
    assert!(U.is_code_ctype(0x41, ONIGENC_CTYPE_UPPER));
    assert!(A.is_code_ctype(0x41, ONIGENC_CTYPE_UPPER));
    // Below 256 the standard types come from the ISO 8859-1 table.
    assert!(U.is_code_ctype(0xe9, ONIGENC_CTYPE_ALPHA));
    assert!(!A.is_code_ctype(0xe9, ONIGENC_CTYPE_ALPHA));
    assert!(U.is_code_word(0x3042));
    assert!(!U.is_code_word(0x3000));
    assert!(U.is_code_ctype(0x3000, ONIGENC_CTYPE_SPACE));
    assert!(U.is_code_ctype(0x0663, ONIGENC_CTYPE_DIGIT));
    let (sb_out, ranges) = U.get_ctype_code_range(ONIGENC_CTYPE_DIGIT).unwrap();
    assert_eq!(sb_out, 0x80);
    assert_eq!(&ranges[..3], &[64, 0x30, 0x39]);
    assert_eq!(
        A.get_ctype_code_range(ONIGENC_CTYPE_DIGIT),
        Err(ONIG_NO_SUPPORT_CONFIG)
    );
}

#[test]
fn every_property_name_in_the_table_is_found() {
    use super::tables::property_names::{POOL, WORDLIST};
    let mut n = 0;
    for &(offset, ctype) in &WORDLIST {
        if offset < 0 {
            continue;
        }
        let name = POOL[offset as usize..].split(|&b| b == 0).next().unwrap();
        assert_eq!(prop(U, name), i32::from(ctype), "{name:?}");
        assert_eq!(prop(U, &name.to_ascii_uppercase()), i32::from(ctype));
        n += 1;
    }
    assert_eq!(n, 854);
}

#[test]
fn property_names() {
    assert_eq!(prop(U, b"Alpha"), ONIGENC_CTYPE_ALPHA as i32);
    // Spaces, hyphens and underscores are dropped, and case is ignored.
    assert_eq!(prop(U, b"-x d_IGIT"), ONIGENC_CTYPE_XDIGIT as i32);
    assert!(prop(U, b"Hiragana") > ONIGENC_MAX_STD_CTYPE as i32);
    for bad in [&b""[..], b"_", b"Nope", "Alphá".as_bytes(), &[b'a'; 200]] {
        assert_eq!(prop(U, bad), ONIGERR_INVALID_CHAR_PROPERTY_NAME, "{bad:?}");
    }
    // ASCII has only the POSIX names, spelled exactly.
    assert_eq!(prop(A, b"Alpha"), ONIGENC_CTYPE_ALPHA as i32);
    assert_eq!(prop(A, b"alpha"), ONIGERR_INVALID_CHAR_PROPERTY_NAME);
}

#[test]
fn case_fold_of_a_character() {
    assert_eq!(fold(DEFAULT, "A"), b"a");
    assert_eq!(fold(DEFAULT, "É"), "é".as_bytes());
    assert_eq!(fold(DEFAULT, "ß"), b"ss");
    assert_eq!(fold(DEFAULT, "ﬃ"), b"ffi");
    assert_eq!(fold(DEFAULT, "\u{212a}"), b"k");
    assert_eq!(fold(DEFAULT, "あ"), "あ".as_bytes());
    let ascii = DEFAULT | ONIGENC_CASE_FOLD_ASCII_ONLY;
    assert_eq!(fold(ascii, "É"), "É".as_bytes());
    assert_eq!(fold(ascii, "\u{212a}"), "\u{212a}".as_bytes());
}

#[test]
fn case_fold_codes() {
    // k also stands for the Kelvin sign.
    assert_eq!(
        codes(U, DEFAULT, "k"),
        [(1, [0x4b].to_vec()), (1, [0x212a].to_vec())]
    );
    // Two characters can stand for one.
    assert_eq!(
        codes(U, DEFAULT, "ss"),
        [
            (2, [0xdf].to_vec()),
            (2, [0x1e9e].to_vec()),
            (2, [0x73, 0x53].to_vec()),
            (2, [0x73, 0x17f].to_vec()),
            (2, [0x53, 0x73].to_vec()),
            (2, [0x53, 0x53].to_vec()),
            (2, [0x53, 0x17f].to_vec()),
            (2, [0x17f, 0x73].to_vec()),
            (2, [0x17f, 0x53].to_vec()),
            (2, [0x17f, 0x17f].to_vec()),
        ]
    );
    assert_eq!(codes(U, 0, "ss")[0], (1, [0x53].to_vec()));
    assert_eq!(codes(A, DEFAULT, "ss"), [(1, [0x53].to_vec())]);
    assert_eq!(codes(U, ONIGENC_CASE_FOLD_ASCII_ONLY, "é"), []);
}

#[test]
fn case_fold_codes_fit_their_array() {
    // Every code point, and every multi-character folding as a string; the array is indexed
    // directly, so an overflow would panic.
    let mut strings: Vec<Vec<u32>> = Vec::new();
    U.apply_all_case_fold(DEFAULT, |from, to| {
        strings.push([from].to_vec());
        strings.push(to.to_vec());
        0
    });
    assert!(strings.len() > 3000);
    for codes_in in strings {
        let s: alloc::string::String = codes_in
            .iter()
            .map(|&c| char::from_u32(c).unwrap())
            .collect();
        let _ = codes(U, DEFAULT, &s);
    }
}

#[test]
fn apply_all_case_fold_stops_on_request() {
    let mut n = 0;
    let r = U.apply_all_case_fold(DEFAULT, |_, _| {
        n += 1;
        if n == 3 {
            7
        } else {
            0
        }
    });
    assert_eq!((r, n), (7, 3));
}

#[test]
fn segment_boundaries() {
    type IsBreak = fn(Encoding, &[u8], usize, Option<usize>, usize, usize) -> bool;
    let breaks = |f: IsBreak, s: &str| {
        (0..=s.len())
            .filter(|&p| s.is_char_boundary(p) && f(U, s.as_bytes(), p, None, 0, s.len()))
            .collect::<Vec<_>>()
    };
    let egcb = onigenc_egcb_is_break_position;
    let wb = onigenc_wb_is_break_position;
    assert_eq!(breaks(egcb, "e\u{301}x"), [0, 3, 4]);
    assert_eq!(breaks(egcb, "\r\n"), [0, 2]);
    // Flags pair up.
    assert_eq!(breaks(egcb, "\u{1f1e6}\u{1f1fa}\u{1f1e6}"), [0, 8, 12]);
    // A ZWJ sequence of pictographs.
    assert_eq!(breaks(egcb, "\u{1f468}\u{200d}\u{1f469}"), [0, 11]);
    assert_eq!(breaks(wb, "can't 3.14"), [0, 5, 6, 10]);
}

#[test]
fn word_table_is_the_ctype() {
    for code in (0..if cfg!(miri) { 0x800 } else { 0x20000 }).chain([!0]) {
        assert_eq!(
            U.is_code_word(code),
            U.is_code_ctype(code, ONIGENC_CTYPE_WORD)
        );
    }
}

#[test]
fn ranges_find_what_a_search_does_whatever_came_before() {
    let list = [4, 5, 7, 10, 10, 20, 30, 31, 31];
    let ranges = Ranges::from(&list[..]);
    for a in 0..40 {
        for b in 0..40 {
            assert_eq!(ranges.contains(a), onig_is_in_code_range(&list, a));
            assert_eq!(ranges.contains(b), onig_is_in_code_range(&list, b));
        }
    }
    let none = Ranges::from(&[0][..]);
    assert!(!none.contains(0) && !none.contains(9));
}

#[test]
fn lead_bytes_are_those_of_members() {
    let classes: [&[OnigCodePoint]; 5] = [
        &[1, 0xe9, 0xfc],
        &[2, 0x3b1, 0x3c9, 0x4e00, 0x9fff],
        &[1, 0x1f600, 0x1f64f],
        &[1, 0x80, 0x7fff_ffff],
        &[2, 0x80, 0xff, 0x10_ffff, 0x10_ffff],
    ];
    for class in classes {
        let ranges = Ranges::from(class);
        let leads = ranges.lead_bytes();
        for lead in 0x80..=0xffu8 {
            let is_lead = leads[usize::from(lead - 0x80) / 32] >> (lead % 32) & 1 != 0;
            let n = U.mbc_enc_len(&[lead], 0);
            // all characters with it that have their bytes, well-formed or not
            let step = if cfg!(miri) { 4097 } else { 1 };
            let has_member = (0..1u32 << (6 * (n - 1))).step_by(step).any(|i| {
                let trail = |k: usize| (i >> (6 * k)) as u8 & 0x3f | 0x80;
                let text = [&[lead][..], &[trail(2), trail(1), trail(0)][4 - n..]].concat();
                n > 1 && ranges.contains(U.mbc_to_code(&text, 0, n))
            });
            assert!(is_lead || !has_member, "{lead:#x} {class:?}");
        }
    }
}

/// Whatever ranges there are, in order: the same as from one lead byte at a time.
#[test]
fn lead_bytes_are_those_found_one_by_one() {
    let one_by_one = |ranges: &[OnigCodePoint]| {
        let mut leads = [0u32; 4];
        for r in ranges[1..].as_chunks::<2>().0 {
            for (first, n, shift) in [(0xc0, 32, 6), (0xe0, 16, 12), (0xf0, 5, 18)] {
                for lead in (0..n).filter(|&i| r[0] >> shift <= i && i <= r[1] >> shift) {
                    let bit = first - 0x80 + lead;
                    leads[bit as usize / 32] |= 1 << (bit % 32);
                }
            }
        }
        leads
    };
    let ends = [
        0u32, 0x3f, 0x40, 0x7f, 0x80, 0x7bf, 0x7ff, 0x800, 0xfff, 0x1000, 0x1fff, 0x2000,
    ]
    .into_iter()
    .chain([
        0xf000, 0xffff, 0x1_0000, 0x3_ffff, 0x4_0000, 0x13_ffff, 0x14_0000,
    ])
    .chain([0x7fff_ffff, u32::MAX]);
    let all: Vec<[u32; 2]> = ends
        .clone()
        .flat_map(|a| ends.clone().map(move |b| [a, b]))
        .filter(|[a, b]| a <= b)
        .collect();
    let step = if cfg!(miri) { 17 } else { 1 };
    for a in all.iter().step_by(step) {
        for b in all.iter().filter(|b| a[1] < b[0]).step_by(step) {
            let list = [2, a[0], a[1], b[0], b[1]];
            assert_eq!(
                Ranges::from(&list[..]).lead_bytes(),
                one_by_one(&list),
                "{list:x?}"
            );
        }
    }
    // more of them, many with the same lead bytes
    let mut x = 1u32;
    let mut random = |n: u32| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x >> 4) % n
    };
    for i in 0..if cfg!(miri) { 20 } else { 50_000 } {
        let most = [3, 40, 700, 5000, 70_000][i % 5];
        let mut list = [0].to_vec();
        let mut from = [0, 0x700, 0xe000, 0x3_f000][random(4) as usize] + random(most);
        for _ in 0..random(60) {
            let to = from + random(most);
            list.extend([from, to]);
            from = to + 1 + random(most);
        }
        list[0] = list.len() as u32 / 2;
        assert_eq!(
            Ranges::from(&list[..]).lead_bytes(),
            one_by_one(&list),
            "{list:x?}"
        );
    }
}

#[test]
fn case_fold_codes_handles_long_s_and_overlong_utf8() {
    // 's' followed by U+017F (long s) folds to "ss" (FOLDS2).
    let long_s = "s\u{017f}";
    let res = codes(U, DEFAULT, long_s);
    assert!(res.contains(&(3, [0xdf].to_vec())), "{res:?}");
    assert!(res.contains(&(3, [0x73, 0x73].to_vec())), "{res:?}");

    // Overlong UTF-8 for 'A' ([0xc1, 0x81]) must still report byte_len == 2.
    let mut items = CaseFoldCodeItems::default();
    let overlong_a = [0xc1, 0x81];
    let n = U.get_case_fold_codes_by_str(DEFAULT, &overlong_a, 0, overlong_a.len(), &mut items);
    assert_eq!(n, 1);
    assert_eq!(items[0].byte_len, 2);
    assert_eq!(items[0].code[0], u32::from(b'a'));
}

#[test]
fn property_names_preserve_overlong_utf8_and_embedded_nul() {
    // Overlong UTF-8 for 'A' ([0xc1, 0x81]) in "Alpha" decodes to 'A' in C.
    assert_eq!(
        prop(U, &[0xc1, 0x81, b'l', b'p', b'h', b'a']),
        ONIGENC_CTYPE_ALPHA as i32
    );
    // Overlong UTF-8 for space ([0xc0, 0xa0]) is stripped like ASCII space.
    assert_eq!(
        prop(U, &[0xc0, 0xa0, b'A', b'l', b'p', b'h', b'a']),
        ONIGENC_CTYPE_ALPHA as i32
    );
}

#[test]
fn is_valid_mbc_string_swar_edge_cases() {
    // Pure ASCII across all lengths 0..32
    for len in 0..32 {
        let s = alloc::vec![b'a'; len];
        assert!(U.is_valid_mbc_string(&s, 0, len));
    }
    // Mixed ASCII + multibyte at all alignments
    for prefix in 0..16 {
        let mut s = alloc::vec![b'x'; prefix];
        s.extend_from_slice("é€😀".as_bytes());
        s.extend_from_slice(&alloc::vec![b'y'; 17]);
        assert!(U.is_valid_mbc_string(&s, 0, s.len()));
        // Stray continuation byte anywhere is invalid
        let mut bad = s.clone();
        bad[prefix] = 0x80;
        assert!(!U.is_valid_mbc_string(&bad, 0, bad.len()));
    }
    // Overlong UTF-8 and 0xf5..=0xff are accepted as in Oniguruma C
    assert!(U.is_valid_mbc_string(&[0xc0, 0x80], 0, 2));
    assert!(U.is_valid_mbc_string(&[0xf5, 0xff], 0, 2));
    // Truncated 4-byte sequence is invalid
    assert!(!U.is_valid_mbc_string(&[0xf0, 0x9f, 0x98], 0, 3));
}

#[test]
fn step_and_strlen_edge_cases() {
    let s = "aé€😀b".as_bytes();
    assert_eq!(onigenc_strlen(U, s, 0, s.len()), 5);
    assert_eq!(onigenc_strlen(A, b"abcdef", 1, 5), 4);
    assert_eq!(onigenc_step(A, b"abcdef", 1, 5, 4), Some(5));
    assert_eq!(onigenc_step(A, b"abcdef", 1, 5, 5), None);
    assert_eq!(onigenc_step(A, b"abcdef", 1, 5, 0), Some(1));
    assert_eq!(onigenc_step_back(A, b"abcdef", 1, 5, 4), Some(1));
    assert_eq!(onigenc_step_back(A, b"abcdef", 1, 5, 5), None);
    assert_eq!(onigenc_step_back(A, b"abcdef", 1, 5, 0), Some(5));
    assert_eq!(onigenc_step_back(U, s, 0, s.len(), 5), Some(0));
    assert_eq!(onigenc_step_back(U, s, 0, s.len(), 6), None);
    assert_eq!(onigenc_step(U, s, 0, s.len(), 5), Some(s.len()));
    assert_eq!(onigenc_step(U, s, 0, s.len(), 6), None);
}

#[test]
fn ranges_contains_large_and_static() {
    // n > 8 triggers the AtomicU32 cache path
    let mut big = alloc::vec![20u32];
    for i in 0..20u32 {
        big.push(i * 10 + 1);
        big.push(i * 10 + 5);
    }
    let ranges = Ranges::from(&big[..]);
    for a in 0..210u32 {
        assert_eq!(ranges.contains(a), onig_is_in_code_range(&big, a), "{a}");
    }
    // Static Ranges
    let digit = Ranges::from_static(unicode::ctype_mb_static(ONIGENC_CTYPE_DIGIT).unwrap());
    assert!(digit.contains(0x0660));
    assert!(!digit.contains(0x0030));
    assert!(!digit.contains(0x065f));
}
