//! The built-in callouts of `regexec.c`: `(*FAIL)`, `(*MISMATCH)`, `(*MAX)`, `(*ERROR)`,
//! `(*COUNT)`, `(*TOTAL_COUNT)` and `(*CMP)`.

use crate::compile::Regex;
use crate::error::onig_is_error_code_needs_param;
use crate::parse::CalloutValue;
use crate::types::*;

pub(super) const ONIG_CALLOUT_SUCCESS: i32 = 0;
pub(super) const ONIG_CALLOUT_FAIL: i32 = 1;

/// Name ids, one more than the place in the registration order.
const FAIL: i32 = 1;
const MISMATCH: i32 = 2;
const MAX: i32 = 3;
const ERROR: i32 = 4;
const COUNT: i32 = 5;
const TOTAL_COUNT: i32 = 6;
const CMP: i32 = 7;

/// `CalloutData`. The built-ins store only longs; `None` is `ONIG_TYPE_VOID`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CalloutData {
    last_match_at_call_counter: u64,
    slot: [Option<i64>; ONIG_CALLOUT_DATA_SLOT_NUM],
}

pub(super) struct Callouts<'a> {
    pub(super) reg: &'a Regex,
    pub(super) data: &'a mut [CalloutData],
    pub(super) counter: u64,
}

impl Callouts<'_> {
    /// The data of callout `num`, cleared if it is left from an earlier match attempt.
    fn current(&mut self, num: i64) -> Result<&mut CalloutData, i32> {
        let counter = self.counter;
        let d = self.dont_clear(num)?;
        if d.last_match_at_call_counter != counter {
            *d = CalloutData {
                last_match_at_call_counter: counter,
                ..CalloutData::default()
            };
        }
        Ok(d)
    }

    fn dont_clear(&mut self, num: i64) -> Result<&mut CalloutData, i32> {
        usize::try_from(num - 1)
            .ok()
            .and_then(|i| self.data.get_mut(i))
            .ok_or(ONIGERR_INVALID_ARGUMENT)
    }

    fn set(&mut self, num: i64, slot: usize, val: i64) -> Result<(), i32> {
        let counter = self.counter;
        let d = self.dont_clear(num)?;
        d.slot[slot] = Some(val);
        d.last_match_at_call_counter = counter;
        Ok(())
    }

    fn arg(&self, num: i32, index: usize) -> &CalloutValue {
        &self.reg.extra.callouts[num as usize - 1].vals[index]
    }

    /// An argument that is a long or the tag of a callout whose value is wanted.
    fn long_arg(&mut self, num: i32, index: usize) -> Result<i64, i32> {
        match *self.arg(num, index) {
            CalloutValue::Tag(tag) => Ok(self.current(i64::from(tag))?.slot[0].unwrap_or(0)),
            CalloutValue::Long(l) => Ok(l),
            CalloutValue::Char(c) => Ok(i64::from(c)),
            _ => Ok(0),
        }
    }

    /// The function of the named callout `num`, with name id `id`: a `ONIG_CALLOUT_*` result,
    /// or an error code.
    #[cold]
    #[inline(never)]
    pub(super) fn call(&mut self, id: i32, num: i32, retraction: bool) -> i32 {
        let r = match id {
            FAIL => Ok(ONIG_CALLOUT_FAIL),
            MISMATCH => Ok(ONIG_MISMATCH),
            MAX => self.max(num, retraction),
            ERROR => Ok(self.error(num)),
            COUNT => self
                .current(i64::from(num))
                .map(drop)
                .and_then(|()| self.total_count(num, retraction)),
            TOTAL_COUNT => self.total_count(num, retraction),
            CMP => self.cmp(num),
            _ => Err(ONIGERR_PARSER_BUG),
        };
        r.unwrap_or_else(|e| e)
    }

    /// `onig_builtin_error`.
    fn error(&self, num: i32) -> i32 {
        let n = match *self.arg(num, 0) {
            CalloutValue::Long(l) => l as i32,
            _ => 0,
        };
        if n >= 0 || onig_is_error_code_needs_param(n) {
            ONIGERR_INVALID_CALLOUT_BODY
        } else {
            n
        }
    }

    fn count_type(&self, num: i32, index: usize) -> Result<u8, i32> {
        match *self.arg(num, index) {
            CalloutValue::Char(c) if c == u32::from(b'>') => Ok(b'>'),
            CalloutValue::Char(c) if c == u32::from(b'X') => Ok(b'X'),
            CalloutValue::Char(c) if c == u32::from(b'<') => Ok(b'<'),
            _ => Err(ONIGERR_INVALID_CALLOUT_ARG),
        }
    }

    /// `onig_builtin_total_count`. Slot 1 counts the calls in progress, slot 2 the retractions.
    fn total_count(&mut self, num: i32, retraction: bool) -> Result<i32, i32> {
        let count_type = self.count_type(num, 0)?;
        let at = i64::from(num);
        let mut val = self.dont_clear(at)?.slot[0].unwrap_or(0);
        let slot = if retraction {
            if count_type == b'<' {
                val = val.wrapping_add(1);
            } else if count_type == b'X' {
                val = val.wrapping_sub(1);
            }
            2
        } else {
            if count_type != b'<' {
                val = val.wrapping_add(1);
            }
            1
        };
        self.set(at, 0, val)?;

        let val = self.dont_clear(at)?.slot[slot].unwrap_or(0);
        self.set(at, slot, val.wrapping_add(1))?;
        Ok(ONIG_CALLOUT_SUCCESS)
    }

    /// `onig_builtin_max`.
    fn max(&mut self, num: i32, retraction: bool) -> Result<i32, i32> {
        let at = i64::from(num);
        let mut val = self.current(at)?.slot[0].unwrap_or(0);
        let max_val = self.long_arg(num, 0)?;
        let count_type = self.count_type(num, 1)?;

        if retraction {
            if count_type == b'<' {
                if val >= max_val {
                    return Ok(ONIG_CALLOUT_FAIL);
                }
                val += 1;
            } else if count_type == b'X' {
                val = val.wrapping_sub(1);
            }
        } else if count_type != b'<' {
            if val >= max_val {
                return Ok(ONIG_CALLOUT_FAIL);
            }
            val += 1;
        }

        self.set(at, 0, val)?;
        Ok(ONIG_CALLOUT_SUCCESS)
    }

    /// `onig_builtin_cmp`.
    fn cmp(&mut self, num: i32) -> Result<i32, i32> {
        const EQ: i64 = 0;
        const NE: i64 = 1;
        const LT: i64 = 2;
        const GT: i64 = 3;
        const LE: i64 = 4;
        const GE: i64 = 5;

        let lv = self.long_arg(num, 0)?;
        let rv = self.long_arg(num, 2)?;
        let at = i64::from(num);
        let op = match self.current(at)?.slot[0] {
            Some(op) => op,
            None => {
                let enc = self.reg.enc;
                let CalloutValue::Str(s) = self.arg(num, 1) else {
                    return Err(ONIGERR_INVALID_CALLOUT_ARG);
                };
                let end = s.len();
                let c1 = enc.mbc_to_code(s, 0, end);
                let mut p = enc.mbc_enc_len(s, 0);
                let mut c2 = 0;
                if p < end {
                    c2 = enc.mbc_to_code(s, p, end);
                    p += enc.mbc_enc_len(s, p);
                    if p != end {
                        return Err(ONIGERR_INVALID_CALLOUT_ARG);
                    }
                }
                let eq = u32::from(b'=');
                let op = match u8::try_from(c1) {
                    Ok(b'=') if c2 == eq => EQ,
                    Ok(b'!') if c2 == eq => NE,
                    Ok(b'<') if c2 == eq => LE,
                    Ok(b'<') if c2 == 0 => LT,
                    Ok(b'>') if c2 == eq => GE,
                    Ok(b'>') if c2 == 0 => GT,
                    _ => return Err(ONIGERR_INVALID_CALLOUT_ARG),
                };
                self.set(at, 0, op)?;
                op
            }
        };

        let r = match op {
            EQ => lv == rv,
            NE => lv != rv,
            LT => lv < rv,
            GT => lv > rv,
            LE => lv <= rv,
            _ => lv >= rv,
        };
        Ok(if r {
            ONIG_CALLOUT_SUCCESS
        } else {
            ONIG_CALLOUT_FAIL
        })
    }
}
