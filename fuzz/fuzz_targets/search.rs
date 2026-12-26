//! The port alone: no panic, no overflow, nothing for a sanitizer, and spans inside the subject.
#![no_main]

use libfuzzer_sys::fuzz_target;
use oniguruma_rs::compile::onig_new;
use oniguruma_rs::enc::Encoding;
use oniguruma_rs::exec::{onig_search_with_param, MatchParam, Region};
use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
use oniguruma_rs_fuzz::cases;

fuzz_target!(|data: &[u8]| {
    let mut param = MatchParam::new();
    let mut region = Region::new();
    for case in cases(data) {
        let enc = if case.ascii {
            Encoding::Ascii
        } else {
            Encoding::Utf8
        };
        let re = onig_new(
            &case.pattern,
            case.compile_options,
            enc,
            &ONIG_SYNTAX_PERL_NG,
            case.depth_limit,
        );
        let re = match re {
            Ok(re) => re,
            Err(e) => {
                e.message();
                continue;
            }
        };
        param.match_stack_limit = case.match_stack_limit;
        param.retry_limit_in_match = case.retry_limit_in_match;
        param.retry_limit_in_search = case.retry_limit_in_search;
        // an allocation of exactly the subject, so that a read past it is seen
        let subject = case.subject.into_boxed_slice();
        for s in case.searches {
            let r = onig_search_with_param(
                &re,
                &subject,
                s.start,
                s.range,
                s.region.then_some(&mut region),
                s.options,
                &mut param,
            );
            if let Ok(Some(at)) = r {
                assert!(at <= subject.len());
            }
        }
    }
});
