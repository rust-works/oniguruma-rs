use core::arch::x86_64::*;
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// What `level` returns: each has those below it.
const NEITHER: u8 = 1;
pub(super) const SSSE3: u8 = 2;
pub(super) const AVX2: u8 = 3;

/// Which of the above can be used. Remembered, as asking is slow, most of all in a virtual
/// machine; every thread that asks finds the same.
#[inline]
pub(super) fn level() -> u8 {
    static KNOWN: AtomicU8 = AtomicU8::new(0);
    match KNOWN.load(Relaxed) {
        0 => {
            let level = detect();
            KNOWN.store(level, Relaxed);
            level
        }
        level => level,
    }
}

/// CPUID cannot be used in an SGX enclave.
#[cfg(target_env = "sgx")]
fn detect() -> u8 {
    NEITHER
}

// `__cpuid` is a safe function in newer versions of Rust.
#[cfg(not(target_env = "sgx"))]
#[allow(unused_unsafe)]
#[cold]
fn detect() -> u8 {
    const HAS_SSSE3: u32 = 1 << 9;
    const OSXSAVE_AND_AVX: u32 = 1 << 27 | 1 << 28;
    const XMM_AND_YMM: u64 = 0b110;

    // SAFETY: every x86_64 processor has CPUID, and leaf 7 is asked for only if it is there.
    // OSXSAVE says that XGETBV can be used.
    unsafe {
        let features = __cpuid(1).ecx;
        if features & HAS_SSSE3 == 0 {
            NEITHER
        } else if __cpuid(0).eax >= 7
            && features & OSXSAVE_AND_AVX == OSXSAVE_AND_AVX
            && xcr0() & XMM_AND_YMM == XMM_AND_YMM
            && __cpuid_count(7, 0).ebx & 1 << 5 != 0
        {
            AVX2
        } else {
            SSSE3
        }
    }
}

#[allow(unused_unsafe)]
#[target_feature(enable = "xsave")]
fn xcr0() -> u64 {
    // SAFETY: register 0 is there wherever XGETBV is.
    unsafe { _xgetbv(0) }
}
