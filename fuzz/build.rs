//! Builds reference/src for the `diff` target, with tools/c/config.h as tools/build_reference.sh
//! does. It is not instrumented: C that reads past a buffer is no finding here.

fn main() {
    let src = "../reference/src";
    let mut c = cc::Build::new();
    for f in [
        "ascii",
        "regcomp",
        "regenc",
        "regerror",
        "regexec",
        "regparse",
        "regsyntax",
        "regtrav",
        "regversion",
        "st",
        "utf8",
        "unicode",
        "unicode_fold1_key",
        "unicode_fold2_key",
        "unicode_fold3_key",
        "unicode_unfold_key",
    ] {
        c.file(format!("{src}/{f}.c"));
    }
    c.include("../tools/c")
        .include(src)
        .std("gnu17")
        .opt_level(1)
        .warnings(false)
        .compile("onig");
    println!("cargo:rerun-if-changed={src}");
    println!("cargo:rerun-if-changed=../tools/c/config.h");
}
