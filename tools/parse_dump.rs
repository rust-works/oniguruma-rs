//! Prints what the port's `onig_parse_tree` makes of each pattern on stdin, in the form of
//! tools/c/parse_dump.c.

use std::fmt::Write as _;
use std::io::{BufRead, Write};

use oniguruma_rs::enc::Encoding;
use oniguruma_rs::error::onig_error_code_to_str;
use oniguruma_rs::parse::*;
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

fn opt(out: &mut String, env: &ParseEnv, n: Option<NodeId>) {
    match n {
        Some(n) => node(out, env, n),
        None => out.push('-'),
    }
}

fn node(out: &mut String, env: &ParseEnv, id: NodeId) {
    let n = &env.tree[id];
    let st = n.status;
    match &n.kind {
        NodeKind::String(s) => {
            write!(out, "(str {st} {} ", s.flag).unwrap();
            hex(out, &s.s);
            out.push(')');
        }
        NodeKind::CClass(cc) => {
            write!(
                out,
                "(cc {st} {} ",
                if cc.is_not() { FLAG_NCCLASS_NOT } else { 0 }
            )
            .unwrap();
            for w in &cc.bs {
                write!(out, "{w:08x}").unwrap();
            }
            out.push(' ');
            match cc.mbuf.as_deref() {
                None => out.push('-'),
                Some(m) => {
                    write!(out, "{}", m[0]).unwrap();
                    for v in &m[1..1 + 2 * m[0] as usize] {
                        write!(out, ",{v:x}").unwrap();
                    }
                }
            }
            out.push(')');
        }
        NodeKind::Ctype(c) => write!(
            out,
            "(ctype {st} {} {} {})",
            c.ctype,
            u8::from(c.not),
            u8::from(c.ascii_mode)
        )
        .unwrap(),
        NodeKind::BackRef(b) => {
            write!(out, "(br {st} {} ", b.nest_level).unwrap();
            let backs: Vec<String> = b
                .backs
                .iter()
                .map(std::string::ToString::to_string)
                .collect();
            write!(out, "{})", backs.join(",")).unwrap();
        }
        NodeKind::Quant(q) => {
            write!(
                out,
                "(quant {st} {} {} {} {} {} ",
                q.lower,
                q.upper,
                u8::from(q.greedy),
                q.emptiness as i32,
                q.include_referred
            )
            .unwrap();
            opt(out, env, q.body);
            out.push(')');
        }
        NodeKind::Bag(b) => {
            write!(out, "(bag {st} ").unwrap();
            match b.bag {
                BagType::Memory {
                    regnum,
                    called_addr,
                    entry_count,
                    called_state,
                } => write!(
                    out,
                    "mem {regnum} {called_addr} {entry_count} {called_state} "
                )
                .unwrap(),
                BagType::Option { options } => write!(out, "opt {options} ").unwrap(),
                BagType::StopBacktrack => out.push_str("stop "),
                BagType::IfElse { then, els } => {
                    out.push_str("if ");
                    opt(out, env, then);
                    out.push(' ');
                    opt(out, env, els);
                    out.push(' ');
                }
            }
            opt(out, env, b.body);
            out.push(')');
        }
        NodeKind::Anchor(a) => {
            write!(
                out,
                "(anchor {st} {} {} {} {} ",
                a.anchor_type,
                a.char_min_len,
                a.char_max_len,
                u8::from(a.ascii_mode)
            )
            .unwrap();
            opt(out, env, a.body);
            out.push(')');
        }
        NodeKind::List(_) | NodeKind::Alt(_) => {
            out.push_str(if n.is_list() { "(list" } else { "(alt" });
            let mut next = Some(id);
            while let Some(cell) = next {
                let c = env.tree[cell].cons();
                write!(out, " {}:", env.tree[cell].status).unwrap();
                node(out, env, c.car);
                next = c.cdr;
            }
            out.push(')');
        }
        NodeKind::Call(c) => {
            write!(
                out,
                "(call {st} {} {} ",
                u8::from(c.by_number),
                c.called_gnum
            )
            .unwrap();
            hex(out, &env.pattern[c.name..c.name_end]);
            write!(out, " {})", c.entry_count).unwrap();
        }
        NodeKind::Gimmick(g) => {
            let fail = g.gimmick == GimmickType::Fail;
            write!(
                out,
                "(gim {st} {} {} {} {})",
                g.gimmick as i32,
                if fail { 0 } else { g.detail_type },
                if g.gimmick == GimmickType::Callout {
                    g.num
                } else {
                    0
                },
                if fail { 0 } else { g.id }
            )
            .unwrap();
        }
    }
}

fn callouts(out: &mut String, reg: &ParseReg, env: &ParseEnv) {
    for e in &reg.extra.callouts {
        write!(
            out,
            " [{} {} {} {} {} ",
            e.of, e.in_, e.name_id, e.callout_type, e.flag
        )
        .unwrap();
        match e.tag {
            None => out.push('-'),
            Some((s, t)) => hex(out, &env.pattern[s..t]),
        }
        if e.of == ONIG_CALLOUT_OF_CONTENTS {
            out.push(' ');
            hex(out, &e.content);
        } else {
            write!(out, " {} {}", e.arg_num, e.passed_num).unwrap();
            for j in 0..e.arg_num {
                write!(out, " {}:", e.types[j]).unwrap();
                match &e.vals[j] {
                    CalloutValue::Long(l) => write!(out, "{l}").unwrap(),
                    CalloutValue::Char(c) => write!(out, "{c:x}").unwrap(),
                    CalloutValue::Tag(n) => write!(out, "{n}").unwrap(),
                    CalloutValue::Str(s) => {
                        let text = s.iter().position(|&b| b == 0).unwrap_or(s.len());
                        hex(out, &s[..text]);
                        write!(out, "/{}", s.len()).unwrap();
                    }
                    CalloutValue::TagName { .. } | CalloutValue::None => out.push('?'),
                }
            }
        }
        out.push(']');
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
    let mut env = ParseEnv::new(pattern, depth);
    let root = match onig_parse_tree(&mut reg, &mut env) {
        Ok(root) => root,
        Err(r) => {
            write!(out, "E {r} par=").unwrap();
            match env.error {
                Some((s, e)) if s <= e => hex(out, &env.pattern[s..e]),
                _ => out.push('-'),
            }
            out.push_str(" msg=");
            hex(out, &onig_error_code_to_str(r, Some(&env.error_info())));
            out.push('\n');
            return;
        }
    };

    write!(
        out,
        "T opts={} cf={} ro={} rcf={} hist={} mem={}/{} named={} call={} br={} keep={} id={} \
         flags={} names:",
        env.options,
        env.case_fold_flag,
        reg.options,
        reg.case_fold_flag,
        env.cap_history,
        env.num_mem,
        reg.num_mem,
        env.num_named,
        env.num_call,
        env.backref_num,
        env.keep_num,
        env.id_num,
        env.flags
    )
    .unwrap();
    for e in reg.extra.names.iter() {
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
    callouts(out, &reg, &env);
    out.push_str(" tree:");
    node(out, &env, root);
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
