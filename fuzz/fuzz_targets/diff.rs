//! The port beside reference/src: the same error and message, groups and names from the
//! compiler, and the same result and spans from each search, with one match parameter for all.
#![no_main]

use std::ffi::{c_int, c_uint, c_ulong, c_void};
use std::ptr::null_mut;
use std::slice;
use std::sync::Once;

use libfuzzer_sys::fuzz_target;
use oniguruma_rs::compile::onig_new;
use oniguruma_rs::enc::Encoding;
use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
use oniguruma_rs_fuzz::cases;

mod c {
    use super::*;

    #[repr(C)]
    pub struct Opaque([u8; 0]);

    #[repr(C)]
    pub struct ErrorInfo {
        pub enc: *mut c_void,
        pub par: *mut u8,
        pub par_end: *mut u8,
    }

    #[repr(C)]
    pub struct Region {
        pub allocated: c_int,
        pub num_regs: c_int,
        pub beg: *mut c_int,
        pub end: *mut c_int,
        pub history_root: *mut c_void,
    }

    pub type NameFn =
        extern "C" fn(*const u8, *const u8, c_int, *mut c_int, *mut Opaque, *mut c_void) -> c_int;

    extern "C" {
        pub static mut OnigEncodingUTF8: Opaque;
        pub static mut OnigEncodingASCII: Opaque;
        pub static mut OnigSyntaxPerl_NG: Opaque;
        pub fn onig_initialize(encodings: *mut *mut Opaque, n: c_int) -> c_int;
        pub fn onig_set_parse_depth_limit(depth: c_uint) -> c_int;
        pub fn onig_new(
            reg: *mut *mut Opaque,
            pattern: *const u8,
            pattern_end: *const u8,
            option: c_uint,
            enc: *mut Opaque,
            syntax: *mut Opaque,
            einfo: *mut ErrorInfo,
        ) -> c_int;
        pub fn onig_free(reg: *mut Opaque);
        pub fn onig_error_code_to_str(s: *mut u8, code: c_int, ...) -> c_int;
        pub fn onig_number_of_captures(reg: *mut Opaque) -> c_int;
        pub fn onig_foreach_name(reg: *mut Opaque, f: NameFn, arg: *mut c_void) -> c_int;
        pub fn onig_region_new() -> *mut Region;
        pub fn onig_region_free(r: *mut Region, free_self: c_int);
        pub fn onig_new_match_param() -> *mut Opaque;
        pub fn onig_free_match_param(p: *mut Opaque);
        pub fn onig_set_match_stack_limit_size_of_match_param(p: *mut Opaque, n: c_uint) -> c_int;
        pub fn onig_set_retry_limit_in_match_of_match_param(p: *mut Opaque, n: c_ulong) -> c_int;
        pub fn onig_set_retry_limit_in_search_of_match_param(p: *mut Opaque, n: c_ulong) -> c_int;
        pub fn onig_search_with_param(
            reg: *mut Opaque,
            str: *const u8,
            end: *const u8,
            start: *const u8,
            range: *const u8,
            region: *mut Region,
            option: c_uint,
            mp: *mut Opaque,
        ) -> c_int;
    }
}

type Names = Vec<(Vec<u8>, Vec<i32>)>;

extern "C" fn collect_name(
    name: *const u8,
    end: *const u8,
    n: c_int,
    nums: *mut c_int,
    _: *mut c::Opaque,
    arg: *mut c_void,
) -> c_int {
    unsafe {
        let len = end.offset_from(name) as usize;
        (*arg.cast::<Names>()).push((
            slice::from_raw_parts(name, len).to_vec(),
            slice::from_raw_parts(nums, n as usize).to_vec(),
        ));
    }
    0
}

/// `s` with zeros after it, which is what the port reads past the end.
fn padded(s: &[u8]) -> Vec<u8> {
    let mut v = s.to_vec();
    v.resize(s.len() + 64, 0);
    v
}

/// `ONIG_OPTION_POSIX_REGION`: the C would take the region for another struct.
const POSIX_REGION: u32 = 1 << 11;

fuzz_target!(|data: &[u8]| {
    static INIT: Once = Once::new();
    let utf8 = &raw mut c::OnigEncodingUTF8;
    let ascii = &raw mut c::OnigEncodingASCII;
    INIT.call_once(|| {
        let mut encs = [utf8, ascii];
        assert_eq!(unsafe { c::onig_initialize(encs.as_mut_ptr(), 2) }, 0);
    });

    let c_param = unsafe { c::onig_new_match_param() };
    let c_region = unsafe { c::onig_region_new() };
    let mut param = MatchParam::new();
    let mut region = Region::new();

    for case in cases(data) {
        let options = case.compile_options & !POSIX_REGION;
        let (enc, c_enc) = if case.ascii {
            (Encoding::Ascii, ascii)
        } else {
            (Encoding::Utf8, utf8)
        };
        let ours = onig_new(
            &case.pattern,
            options,
            enc,
            &ONIG_SYNTAX_PERL_NG,
            case.depth_limit,
        );

        let pat = padded(&case.pattern);
        let mut c_reg = null_mut();
        let mut einfo = c::ErrorInfo {
            enc: null_mut(),
            par: null_mut(),
            par_end: null_mut(),
        };
        let r = unsafe {
            c::onig_set_parse_depth_limit(case.depth_limit);
            c::onig_new(
                &mut c_reg,
                pat.as_ptr(),
                pat.as_ptr().add(case.pattern.len()),
                options,
                c_enc,
                &raw mut c::OnigSyntaxPerl_NG,
                &mut einfo,
            )
        };
        let re = match ours {
            Err(e) => {
                assert_eq!(e.code, r, "compile: port, C\n{case:?}");
                let mut buf = [0u8; 256];
                let n = unsafe { c::onig_error_code_to_str(buf.as_mut_ptr(), r, &mut einfo) };
                assert_eq!(
                    e.message(),
                    &buf[..n as usize],
                    "message: port, C\n{case:?}"
                );
                continue;
            }
            Ok(re) => re,
        };
        assert_eq!(0, r, "compile: port, C\n{case:?}");
        assert_eq!(re.num_mem(), unsafe { c::onig_number_of_captures(c_reg) });
        let mut c_names = Names::new();
        unsafe { c::onig_foreach_name(c_reg, collect_name, (&raw mut c_names).cast()) };
        let names: Names = re
            .names()
            .map(|e| (e.name.to_vec(), e.back_refs.to_vec()))
            .collect();
        assert_eq!(names, c_names, "names: port, C\n{case:?}");

        param.match_stack_limit = case.match_stack_limit;
        param.retry_limit_in_match = case.retry_limit_in_match;
        param.retry_limit_in_search = case.retry_limit_in_search;
        unsafe {
            c::onig_set_match_stack_limit_size_of_match_param(c_param, case.match_stack_limit);
            c::onig_set_retry_limit_in_match_of_match_param(c_param, case.retry_limit_in_match);
            c::onig_set_retry_limit_in_search_of_match_param(c_param, case.retry_limit_in_search);
        }
        let str = padded(&case.subject);
        let len = case.subject.len();
        for s in &case.searches {
            let option = s.options & !POSIX_REGION;
            let ours = onig_search_with_param(
                &re,
                &case.subject,
                s.start,
                s.range,
                s.region.then_some(&mut region),
                option,
                &mut param,
            );
            let ours = match ours {
                Ok(Some(at)) => at as i32,
                Ok(None) => -1,
                Err(e) => e,
            };
            let theirs = unsafe {
                let p = str.as_ptr();
                c::onig_search_with_param(
                    c_reg,
                    p,
                    p.add(len),
                    p.add(s.start),
                    p.add(s.range),
                    if s.region { c_region } else { null_mut() },
                    option,
                    c_param,
                )
            };
            assert_eq!(ours, theirs, "search: port, C\n{s:?}\n{case:?}");
            if s.region && ours >= -1 {
                let spans = |p: *mut c_int| unsafe {
                    slice::from_raw_parts(p, (*c_region).num_regs as usize)
                        .iter()
                        .map(|&x| x as isize)
                        .collect::<Vec<_>>()
                };
                let (beg, end) = unsafe { (spans((*c_region).beg), spans((*c_region).end)) };
                assert_eq!(region.beg, beg, "starts: port, C\n{s:?}\n{case:?}");
                assert_eq!(region.end, end, "ends: port, C\n{s:?}\n{case:?}");
            }
        }
        unsafe { c::onig_free(c_reg) };
    }
    unsafe {
        c::onig_region_free(c_region, 1);
        c::onig_free_match_param(c_param);
    }
});
