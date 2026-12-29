//! How the bytes of a fuzzer become patterns, subjects, options and limits.

/// Pieces of patterns. In token mode each byte of a pattern stands for one of them, as most
/// strings of random bytes are refused at the first group.
#[rustfmt::skip]
const TOKENS: &[&str] = &[
    "a", "b", "c", "ab", "abc", "s", "ss", "k", "é", "ß", "あ", "漢", "\u{212a}", "ﬀ", "İ", " ", "\n", "0", "1", "-",
    "(", "(", "(", "(", ")", ")", ")", ")", ")", ")", "(?:", "(?:", "(?:", "|", "|", "|",
    "*", "+", "?", "*?", "+?", "??", "*+", "++", "?+", "{2}", "{0}", "{2,}", "{,2}", "{1,3}", "{2,3}+", "{2,3}?",
    "{0,}", "{10,}", "{5,9}", "{100}", "{1,1}", "{3,1}", "{,",
    "(?=", "(?!", "(?<=", "(?<!", "(?>", "(?~", "(?~|", "(?~|)", "(?i)", "(?i:", "(?-i:", "(?m:", "(?s)", "(?x:", "(?m)",
    "(?W:", "(?D)", "(?S:", "(?P)", "(?y{g})", "(?y{w})", "(?I)", "(?L)", "(?C)", "(?a:", "(?-a)", "(?#", "#",
    "(?<n>", "(?<n>", "(?<m>", "(?'o'", "(?P<n>", "\\k<n>", "\\k<m>", "\\k<n+0>", "\\k<n-1>", "\\k<m+1>", "\\k<1>", "\\k<-1>",
    "\\k<2+0>", "\\k<1-1>", "\\g<n>", "\\g<m>", "\\g<0>?", "\\g<1>", "\\g<-1>", "\\g<+1>", "(?R)", "(?&n)", "(?1)",
    "\\1", "\\2", "\\3", "\\10", "\\0", "\\01", "(?(1)", "(?(2)", "(?(<n>)", "(?(<m+0>)", "(?(-1)", "(?(?=", "(?(",
    ".", "^", "$", "\\A", "\\z", "\\Z", "\\b", "\\B", "\\G", "\\K", "\\R", "\\N", "\\O", "\\X", "\\y", "\\Y",
    "\\w", "\\W", "\\d", "\\D", "\\s", "\\S", "\\h", "\\H", "\\p{Hiragana}", "\\P{Alpha}", "\\p{^Lu}", "\\p{", "}",
    "[", "[^", "]", "]", "[a-c]", "[^a-c]", "[aあ-ん]", "[^é]", "[[:alpha:]]", "[[:^digit:]]", "[a&&[^b]]", "&&", "[\\w-a]",
    "\\x41", "\\xff", "\\xe3\\x81\\x82", "\\x{100}", "\\x{1F600}", "\\x{41 42}", "\\o{101}", "\\u3042", "\\cA", "\\C-a",
    "\\M-a", "\\Q", "\\E", "\\", "\\.", "\\t", "\\e", "\\v",
    "(*FAIL)", "(*MISMATCH)", "(*MAX{2})", "(*MAX[t]{3,<})", "(*MAX{t})", "(*MAX{1,X})", "(*COUNT[t]{X})", "(*COUNT[u])",
    "(*TOTAL_COUNT[u]{<})", "(*CMP{t,<,u})", "(*CMP{t,==,1})", "(*CMP{1,>=,2})", "(*ERROR)", "(*ERROR{-3})", "(*ERROR{-1})",
    "(?{c})", "(?{c}[t]<)", "(?{{c}}X)", "(*", "(?@", "(?@<h>", "aaaaaaaa", "abcdefgh", "x", "y", "z",
    "\\(", "\\)", "(?<n>\\(\\g<n>?\\))",
    "a++", "a*+", "[a-z]++", "[a-z]*+", "[^,]++", "[^é]*+", "\\w++", "[a-zé]++", "[@#%]", "[é,]", "é|0", "(?i)k",
];

/// Pieces of subjects, for the same mode.
#[rustfmt::skip]
const PIECES: &[&[u8]] = &[
    b"a", b"a", b"a", b"b", b"b", b"c", b"ab", b"abc", b"x", b"y", b"z", b"s", b"S", b"ss", b"k", b"K", b"A", b"B", b"0", b"1", b"-",
    b" ", b"\n", b"\r\n", b"\r", b"\t", b"(", b")", b"\x00", b"\xff", b"\x80", b"\xc3", b"\xe3\x81", b"\xf0\x9f", b"\xc0\x80",
    b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"aaaaaaaa", b"abcdefgh", b"abababab", b"((((((", b"))))))", b"(((((((((((((((((((", b")))))))))))))))))))",
    "é".as_bytes(), "É".as_bytes(), "ß".as_bytes(), "ẞ".as_bytes(), "あ".as_bytes(), "漢".as_bytes(), "ﬀ".as_bytes(),
    "ſ".as_bytes(), "\u{212a}".as_bytes(), "İ".as_bytes(), "ı".as_bytes(), "\u{301}".as_bytes(), "\u{200d}".as_bytes(),
    "\u{1f468}".as_bytes(), "\u{1f1fa}".as_bytes(), "\u{1100}".as_bytes(), "\u{1161}".as_bytes(), "\u{2028}".as_bytes(),
    "\u{85}".as_bytes(), "\u{5d0}".as_bytes(), "\"".as_bytes(),
    &[b'a'; 15], &[b'a'; 16], &[b'a'; 17], &[b'a'; 33], &[b'z'; 40], &[b'.'; 31], &[b'.'; 64], &[0xc3; 5], b",", b"@", b"\xf0", b"\xe3",
];

pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn u8(&mut self) -> u8 {
        let Some((&b, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        b
    }

    pub fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.u8(), self.u8(), self.u8(), self.u8()])
    }

    fn take(&mut self, n: usize) -> &'a [u8] {
        let (a, b) = self.0.split_at(n.min(self.0.len()));
        self.0 = b;
        a
    }

    fn pattern(&mut self, tokens: bool) -> Vec<u8> {
        let n = usize::from(self.u8() % 64);
        let raw = self.take(n);
        if !tokens {
            return raw.to_vec();
        }
        raw.iter()
            .flat_map(|&b| TOKENS[usize::from(b) % TOKENS.len()].bytes())
            .collect()
    }

    fn subject(&mut self, tokens: bool) -> Vec<u8> {
        let n = usize::from(self.u8() % 48);
        let raw = self.take(n);
        if !tokens {
            return raw.to_vec();
        }
        raw.iter()
            .flat_map(|&b| PIECES[usize::from(b) % PIECES.len()])
            .copied()
            .collect()
    }
}

/// One compilation and its searches.
#[derive(Debug)]
pub struct Case {
    pub ascii: bool,
    pub pattern: Vec<u8>,
    pub compile_options: u32,
    pub depth_limit: u32,
    pub match_stack_limit: u32,
    pub retry_limit_in_match: u64,
    pub retry_limit_in_search: u64,
    pub subject: Vec<u8>,
    pub searches: Vec<Search>,
}

#[derive(Debug)]
pub struct Search {
    pub start: usize,
    pub range: usize,
    pub options: u32,
    pub region: bool,
}

const CAPTURE_GROUP: u32 = 1 << 8;

/// The cases of one input, which are to share one match parameter.
pub fn cases(data: &[u8]) -> Vec<Case> {
    let mut b = Bytes(data);
    let mut all = Vec::new();
    while !b.0.is_empty() && all.len() < 3 {
        let mode = b.u8();
        let compile_options = match mode & 3 {
            0 => CAPTURE_GROUP,
            1 => CAPTURE_GROUP | u32::from(b.u8() & 0x3f),
            2 => u32::from(b.u8()) | u32::from(b.u8()) << 15,
            _ => b.u32(),
        };
        // Here and in the searches a zero is the plain case, as one is read for all that an input does
        // not have. Only a plain search comes to the light matcher.
        let limits = b.u8();
        let match_stack_limit = match limits & 7 {
            7 => u32::from(b.u8()),
            6 => u32::from(b.u8()) * 8,
            _ => 0,
        };
        // Never without a limit, which is not a finding. With a low one the light matcher leaves an
        // attempt early, and does not look for the longest match at all.
        let retry_limit_in_match = match limits >> 3 & 3 {
            3 => u64::from(b.u8()),
            2 if limits & 0x80 != 0 => 100_000,
            _ => 5_000,
        };
        // Mostly none, which the limit for a match makes up for: with one, whatever it is, the light
        // matcher and all that skips attempts are left out.
        let retry_limit_in_search = match limits >> 5 & 3 {
            3 => u64::from(b.u8()) + 1,
            _ => 0,
        };
        let depth_limit = if mode & 0x80 != 0 && mode & 0x40 != 0 {
            u32::from(b.u8() % 32)
        } else {
            1024
        };
        let pattern = b.pattern(mode & 4 != 0);
        let subject = b.subject(mode & 8 != 0);
        let len = subject.len();
        let mut searches = Vec::new();
        for i in 0..4 {
            let how = b.u8();
            let start = if i == 0 {
                0
            } else {
                let start = usize::from(b.u8()) % (len + 1);
                // The first search of a short text only notes that the pattern is in use. So that
                // the light matcher also comes to where that one starts:
                if how & 0x80 != 0 {
                    0
                } else {
                    start
                }
            };
            let range = match how & 7 {
                5 => usize::from(b.u8()) % (len + 1),
                6 => 0,
                7 => start,
                _ => len,
            };
            let options = if how & 0x30 == 0x30 { b.u32() } else { 0 };
            searches.push(Search {
                start,
                range,
                options,
                region: how & 0x40 == 0,
            });
        }
        all.push(Case {
            ascii: mode & 0x30 == 0x30,
            pattern,
            compile_options,
            depth_limit,
            match_stack_limit,
            retry_limit_in_match,
            retry_limit_in_search,
            subject,
            searches,
        });
    }
    all
}

#[test]
fn a_byte_reaches_every_token() {
    assert!(TOKENS.len() <= 256 && PIECES.len() <= 256);
}
