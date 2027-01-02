//! Prints what the port's `onig_compile` makes of each pattern on stdin, in the form of
//! tools/c/compile_dump.c.

use std::fmt::Write as _;
use std::io::{BufRead, Write};

use oniguruma_rs::compile::*;
use oniguruma_rs::enc::Encoding;
use oniguruma_rs::parse::onig_reg_init;
use oniguruma_rs::syntax::ONIG_SYNTAX_PERL_NG;
use oniguruma_rs::types::*;

fn hex(out: &mut String, s: &[u8]) {
    if s.is_empty() {
        out.push('-');
    }
    for b in s {
        write!(out, "{b:02x}").unwrap();
    }
}

fn bits(out: &mut String, bs: &BitSet) {
    out.push(' ');
    for w in bs {
        write!(out, "{w:08x}").unwrap();
    }
}

fn mb(out: &mut String, m: &[u32]) {
    write!(out, " {}", m[0]).unwrap();
    for v in &m[1..] {
        write!(out, ",{v:x}").unwrap();
    }
}

fn list(out: &mut String, ns: &[i32]) {
    out.push(' ');
    let ns: Vec<String> = ns.iter().map(std::string::ToString::to_string).collect();
    out.push_str(&ns.join(","));
}

fn op(out: &mut String, op: &Op) {
    macro_rules! p {
        ($($a:tt)*) => {
            write!(out, $($a)*).unwrap()
        };
    }
    let b = |v: &bool| u8::from(*v);
    match op {
        Op::Finish => p!("finish"),
        Op::End => p!("end"),
        Op::Str { mb_len, n, s, .. } => {
            p!("str {mb_len} {n} ");
            hex(out, s);
        }
        Op::PushLoop { addr, .. }
        | Op::PushPopLoop { addr }
        | Op::PushSet { addr, .. }
        | Op::PushMem { addr, .. }
        | Op::PushStr1 { addr, .. }
        | Op::PushLazy { addr, .. }
        | Op::PushTable { addr, .. } => p!("push {addr}"),
        Op::Str1 { c, .. } => {
            p!("str 1 1 ");
            hex(out, &[*c]);
        }
        Op::Str2 { c, d, mb_len, .. } => {
            p!("str {mb_len} {} ", 2 / u32::from(*mb_len));
            hex(out, &[*c, *d]);
        }
        Op::CClass { bs, .. } => {
            p!("cc");
            bits(out, bs);
        }
        Op::CClassNot { bs, .. } => {
            p!("cc-not");
            bits(out, bs);
        }
        Op::CClassMb { mb: m } => {
            p!("cc-mb");
            mb(out, m);
        }
        Op::CClassMbNot { mb: m } => {
            p!("cc-mb-not");
            mb(out, m);
        }
        Op::CClassMix { bs, mb: m, .. } => {
            p!("cc-mix");
            bits(out, bs);
            mb(out, m);
        }
        Op::CClassMixNot { bs, mb: m } => {
            p!("cc-mix-not");
            bits(out, bs);
            mb(out, m);
        }
        Op::AnyChar => p!("any"),
        Op::AnyCharMl => p!("any-ml"),
        Op::AnyCharStar { .. } => p!("any-star"),
        Op::AnyCharMlStar { .. } => p!("any-ml-star"),
        Op::AnyCharStarPeekNext { c } => p!("any-star-peek {c}"),
        Op::AnyCharMlStarPeekNext { c } => p!("any-ml-star-peek {c}"),
        Op::Word { .. } => p!("word"),
        Op::WordAscii => p!("word-ascii"),
        Op::NoWord => p!("no-word"),
        Op::NoWordAscii => p!("no-word-ascii"),
        Op::WordBoundary { mode } => p!("wb {}", b(mode)),
        Op::NoWordBoundary { mode } => p!("nwb {}", b(mode)),
        Op::WordBegin { mode } => p!("word-begin {}", b(mode)),
        Op::WordEnd { mode } => p!("word-end {}", b(mode)),
        Op::TextSegmentBoundary { kind, not } => p!("segment {} {}", *kind as i32, b(not)),
        Op::BeginBuf => p!("begin-buf"),
        Op::EndBuf => p!("end-buf"),
        Op::BeginLine => p!("begin-line"),
        Op::EndLine => p!("end-line"),
        Op::SemiEndBuf => p!("semi-end-buf"),
        Op::CheckPosition { kind } => p!("check-position {}", *kind as i32),
        Op::Backref1 => p!("br1"),
        Op::Backref2 => p!("br2"),
        Op::BackrefN { n } => p!("br-n {n}"),
        Op::BackrefNIc { n } => p!("br-n-ic {n}"),
        Op::BackrefMulti { ns } => {
            p!("br-multi");
            list(out, ns);
        }
        Op::BackrefMultiIc { ns } => {
            p!("br-multi-ic");
            list(out, ns);
        }
        Op::BackrefWithLevel { ns, level } => {
            p!("br-level {level}");
            list(out, ns);
        }
        Op::BackrefWithLevelIc { ns, level } => {
            p!("br-level-ic {level}");
            list(out, ns);
        }
        Op::BackrefCheck { ns } => {
            p!("br-check");
            list(out, ns);
        }
        Op::BackrefCheckWithLevel { ns, level } => {
            p!("br-check-level {level}");
            list(out, ns);
        }
        Op::MemStart { num } => p!("mem-start {num}"),
        Op::MemStartPush { num } => p!("mem-start-push {num}"),
        Op::MemEndPush { num, .. } => p!("mem-end-push {num}"),
        Op::MemEndPushRec { num } => p!("mem-end-push-rec {num}"),
        Op::MemEnd { num, .. } => p!("mem-end {num}"),
        Op::MemEndRec { num } => p!("mem-end-rec {num}"),
        Op::Fail => p!("fail"),
        Op::Jump { addr } => p!("jump {addr}"),
        Op::Push { addr } => p!("push {addr}"),
        Op::PushSuper { addr } => p!("push-super {addr}"),
        Op::Pop => p!("pop"),
        Op::PopToMark { id } => p!("pop-to-mark {id}"),
        Op::PushOrJumpExact1 { addr, c }
        | Op::PushOrJumpLoop { addr, c, .. }
        | Op::PushOrJumpMem { addr, c, .. } => {
            p!("push-or-jump {addr} {c}");
        }
        Op::PushIfPeekNext { addr, c } | Op::PushIfPeekNextLoop { addr, c, .. } => {
            p!("push-if-peek {addr} {c}");
        }
        Op::Repeat { id, addr } | Op::RepeatOne { id, addr, .. } => p!("repeat {id} {addr}"),
        Op::RepeatNg { id, addr } | Op::RepeatOneNg { id, addr, .. } => {
            p!("repeat-ng {id} {addr}");
        }
        Op::RepeatInc { id } => p!("repeat-inc {id}"),
        Op::RepeatIncNg { id } => p!("repeat-inc-ng {id}"),
        Op::EmptyCheckStart { mem } => p!("empty-start {mem}"),
        Op::EmptyCheckEnd { mem } => p!("empty-end {mem}"),
        Op::EmptyCheckEndMemst {
            mem,
            empty_status_mem,
        } => p!("empty-end-memst {mem} {empty_status_mem}"),
        Op::EmptyCheckEndMemstPush {
            mem,
            empty_status_mem,
        } => p!("empty-end-memst-push {mem} {empty_status_mem}"),
        Op::Move { n } => p!("move {n}"),
        Op::StepBackStart {
            initial,
            remaining,
            addr,
        } => p!("step-back-start {initial} {remaining} {addr}"),
        Op::StepBackNext => p!("step-back-next"),
        Op::CutToMark { id, restore_pos } => p!("cut-to-mark {id} {}", b(restore_pos)),
        Op::Mark { id, save_pos } => p!("mark {id} {}", b(save_pos)),
        Op::SaveVal { kind, id } => p!("save-val {kind} {id}"),
        Op::UpdateVar { kind, id, clear } => p!("update-var {kind} {id} {}", b(clear)),
        Op::Call { addr } => p!("call {addr}"),
        Op::Return => p!("return"),
        Op::CalloutContents { num } => p!("callout-contents {num}"),
        Op::CalloutName { num, id } => p!("callout-name {num} {id}"),
    }
}

fn run(out: &mut String, enc: Encoding, options: u32, depth: u32, pattern: &[u8]) {
    let mut reg = match onig_reg_init(
        options,
        ONIGENC_CASE_FOLD_DEFAULT,
        enc,
        &ONIG_SYNTAX_PERL_NG,
    ) {
        Ok(reg) => reg,
        Err(r) => return writeln!(out, "R {r}").unwrap(),
    };
    let re = match onig_compile(&mut reg, pattern, depth) {
        Ok(re) => re,
        Err(e) => {
            write!(out, "E {} par=", e.code).unwrap();
            if e.info.par.is_empty() {
                out.push('-');
            } else {
                hex(out, &e.info.par);
            }
            out.push_str(" msg=");
            hex(out, &e.message());
            out.push('\n');
            return;
        }
    };

    write!(
        out,
        "T mem={}/{} rep={} empty={} call={} hist={} push={}/{} pop={} opt={} cf={}",
        re.num_mem(),
        onig_number_of_captures(&re),
        re.num_repeat,
        re.num_empty_check,
        re.num_call,
        re.capture_history,
        re.push_mem_start,
        re.push_mem_end,
        re.stack_pop_level as i32,
        re.options,
        re.case_fold_flag
    )
    .unwrap();
    write!(
        out,
        " optimize={} threshold={} anchor={} anc={},{} sub={} exact=",
        re.optimize as i32,
        re.threshold_len,
        re.anchor,
        re.anc_dist_min,
        re.anc_dist_max,
        re.sub_anchor
    )
    .unwrap();
    hex(out, &re.exact);
    out.push_str(" map=");
    let (map, map_offset) = re.map();
    for b in map {
        write!(out, "{b:02x}").unwrap();
    }
    write!(
        out,
        " off={} dist={},{} names:",
        map_offset, re.dist_min, re.dist_max
    )
    .unwrap();
    for e in re.names() {
        out.push(' ');
        hex(out, &e.name);
        out.push('=');
        let groups: Vec<String> = e
            .back_refs
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        out.push_str(&groups.join(","));
    }

    out.push_str(" callouts:");
    for (i, e) in re.extra.callouts.iter().enumerate() {
        write!(out, " {}/{}/{}", e.of, e.callout_type, e.name_id).unwrap();
        if let Some((tag, _)) = re.extra.callout_tags.iter().find(|t| t.1 == i as i32 + 1) {
            out.push('/');
            hex(out, tag);
        }
    }

    out.push_str(" ranges:");
    for r in re.repeat_range() {
        write!(out, " {},{},{}", r.lower, r.upper, r.pcode).unwrap();
    }

    out.push_str(" ops:");
    let ops = re.ops();
    let ops = ops.strip_suffix(&[Op::Finish]).unwrap_or(ops);
    for o in ops {
        out.push_str(" (");
        op(out, o);
        out.push(')');
    }
    out.push('\n');
}

fn main() {
    // Deep patterns recurse; give them the room the C has.
    std::thread::Builder::new()
        .stack_size(1 << 28)
        .spawn(dump)
        .unwrap()
        .join()
        .unwrap();
}

fn dump() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line.unwrap();
        let f: Vec<&str> = line.split_whitespace().collect();
        let [enc, options, depth, pattern] = f[..] else {
            continue;
        };
        let enc = if enc == "ascii" {
            Encoding::Ascii
        } else {
            Encoding::Utf8
        };
        let pattern: Vec<u8> = if pattern == "-" {
            Vec::new()
        } else {
            (0..pattern.len() / 2)
                .map(|i| u8::from_str_radix(&pattern[2 * i..2 * i + 2], 16).unwrap())
                .collect()
        };

        let mut out = String::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(
                &mut out,
                enc,
                options.parse().unwrap(),
                depth.parse().unwrap(),
                &pattern,
            );
        }));
        if result.is_err() {
            out = String::from("PANIC\n");
        }
        stdout.write_all(out.as_bytes()).unwrap();
        stdout.flush().unwrap();
    }
}
