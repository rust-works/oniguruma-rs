use core::arch::x86_64::*;
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// What `level` returns: each has those below it.
const NEITHER: u8 = 1;
pub(super) const SSSE3: u8 = 2;
pub(super) const AVX2: u8 = 3;
pub(super) const AVX512VBMI: u8 = 4;

/// Which of the above can be used. Remembered, as asking is slow, most of all in a virtual
/// machine; every thread that asks finds the same.
#[inline]
pub(super) fn level() -> u8 {
    if cfg!(all(
        target_feature = "avx512f",
        target_feature = "avx512bw",
        target_feature = "avx512vl",
        target_feature = "avx512vbmi",
        target_feature = "popcnt",
        target_feature = "bmi1",
    )) {
        return AVX512VBMI;
    }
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
    const HAS_POPCNT: u32 = 1 << 23;
    const OSXSAVE_AND_AVX: u32 = 1 << 27 | 1 << 28;
    const AVX2_ECX: u32 = HAS_POPCNT | OSXSAVE_AND_AVX;
    const AVX2_EBX: u32 = 1 << 3 | 1 << 5; // BMI1 | AVX2
    const AVX512_EBX: u32 = 1 << 16 | 1 << 30 | 1 << 31; // AVX512F | AVX512BW | AVX512VL
    const AVX512_VBMI_ECX: u32 = 1 << 1;
    const XMM_AND_YMM: u64 = 0x06;
    const XMM_YMM_AND_ZMM: u64 = 0xE6;

    // SAFETY: every x86_64 processor has CPUID, and leaf 7 is asked for only if it is there.
    // OSXSAVE says that XGETBV can be used.
    unsafe {
        let features = __cpuid(1).ecx;
        if features & HAS_SSSE3 == 0 {
            return NEITHER;
        }
        if __cpuid(0).eax >= 7 && features & AVX2_ECX == AVX2_ECX {
            let xcr = xcr0();
            if xcr & XMM_AND_YMM == XMM_AND_YMM {
                let leaf7 = __cpuid_count(7, 0);
                if leaf7.ebx & AVX2_EBX == AVX2_EBX {
                    if xcr & XMM_YMM_AND_ZMM == XMM_YMM_AND_ZMM
                        && leaf7.ebx & AVX512_EBX == AVX512_EBX
                        && leaf7.ecx & AVX512_VBMI_ECX != 0
                    {
                        return AVX512VBMI;
                    }
                    return AVX2;
                }
            }
        }
        SSSE3
    }
}

#[allow(unused_unsafe)]
#[target_feature(enable = "xsave")]
fn xcr0() -> u64 {
    // SAFETY: register 0 is there wherever XGETBV is.
    unsafe { _xgetbv(0) }
}
