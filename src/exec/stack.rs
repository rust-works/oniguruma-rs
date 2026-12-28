//! The match stack: `StackType` and `stack_double`.

use alloc::vec::Vec;
use core::fmt;

use crate::types::*;

// stack types; the bits are those of C, which the pop loops test.
pub(super) const STK_ALT_FLAG: u32 = 0x0001;
pub(super) const STK_SUPER_ALT: u32 = STK_ALT_FLAG;
pub(super) const STK_ALT: u32 = 0x0002 | STK_ALT_FLAG;
pub(super) const STK_MEM_START: u32 = 0x0010;
pub(super) const STK_MEM_END: u32 = 0x8030;
pub(super) const STK_REPEAT_INC: u32 = 0x0040;
pub(super) const STK_CALLOUT: u32 = 0x0070;
pub(super) const STK_VOID: u32 = 0x0000;
pub(super) const STK_EMPTY_CHECK_START: u32 = 0x3000;
pub(super) const STK_EMPTY_CHECK_END: u32 = 0x5000;
pub(super) const STK_MEM_END_MARK: u32 = 0x8100;
pub(super) const STK_CALL_FRAME: u32 = 0x0400 | STK_MASK_POP_HANDLED;
pub(super) const STK_RETURN: u32 = 0x0500 | STK_MASK_POP_HANDLED;
pub(super) const STK_SAVE_VAL: u32 = 0x0600;
pub(super) const STK_MARK: u32 = 0x0704;

pub(super) const STK_MASK_POP_HANDLED: u32 = 0x0010;
pub(super) const STK_MASK_POP_HANDLED_TIL: u32 = STK_MASK_POP_HANDLED | 0x0004;
pub(super) const STK_MASK_TO_VOID_TARGET: u32 = 0x100e;
pub(super) const STK_MASK_MEM_END_OR_MARK: u32 = 0x8000;

/// No stack index, and no position: `INVALID_STACK_INDEX`.
pub(super) const INVALID: usize = usize::MAX;

/// `StackType`. What `a`, `b` and `c` hold depends on `kind`:
///
/// | kind              | a                  | b          | c        |
/// |-------------------|--------------------|------------|----------|
/// | ALT, SUPER_ALT    | byte code position | string     |          |
/// | MEM_START, END    | string             | prev start | prev end |
/// | REPEAT_INC        | count              |            |          |
/// | EMPTY_CHECK_START | string             |            |          |
/// | CALL_FRAME        | return position    |            |          |
/// | SAVE_VAL          | save type          | value      |          |
/// | MARK              |                    | string     |          |
/// | CALLOUT           | callout number     |            |          |
///
/// `zid` is a group, repeat, check, mark or save id, or the characters a look-behind still has
/// to step back.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Entry {
    pub(super) kind: u32,
    pub(super) zid: u32,
    pub(super) a: usize,
    pub(super) b: usize,
    pub(super) c: usize,
}

/// The stack, and how C would have allocated it: the match-stack limit is only checked when a
/// heap stack is doubled, so what it allows depends on what the stack did before.
///
/// Entries above `top` keep what they held, as in C.
///
/// `buf` is only reserved to the size C would allocate and is filled as the stack gets there,
/// so that, as with C's `realloc`, pages that are never reached are never written.
#[derive(Clone, Default)]
pub(crate) struct Stack {
    pub(super) buf: Vec<Entry>,
    pub(super) top: usize,
    /// `stk_end - stk_base`.
    cap: usize,
    /// `min(cap, buf.len())`: below it a push needs nothing but the write.
    pub(super) lim: usize,
    /// The stack is still the `alloca` one, which is doubled without looking at the limit.
    is_alloca: bool,
    /// `msa->stack_p` and `stack_n`: a stack this search has saved.
    saved: Option<usize>,
    /// `mp->kept_stack_n` and `kept_ptr_num` (patch 0001).
    kept: Option<(usize, usize)>,
}

/// Without the entries, which hold addresses.
impl fmt::Debug for Stack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stack")
            .field("filled", &self.buf.len())
            .finish_non_exhaustive()
    }
}

/// `ALLOCA_PTR_NUM_LIMIT`.
const ALLOCA_PTR_NUM_LIMIT: usize = 50;

/// How many entries of the buffer are filled at a time.
const FILL_STEP: usize = 1024;

impl Stack {
    /// `MATCH_ARG_INIT`.
    pub(super) fn search_start(&mut self, ptr_num: usize) {
        self.saved = None;
        if let Some((n, kept_ptr_num)) = self.kept {
            if kept_ptr_num == ptr_num {
                self.saved = Some(n);
                self.kept = None;
            }
        }
    }

    /// `MATCH_ARG_FREE`.
    pub(super) fn search_end(&mut self, ptr_num: usize) {
        if let Some(n) = self.saved.take() {
            if self.kept.is_none() {
                self.kept = Some((n, ptr_num));
            }
        }
    }

    /// What a search with one match leaves, if the stack never had to grow: `search_start`,
    /// `match_start`, `match_end` and `search_end`.
    pub(super) fn search_without_growing(&mut self, ptr_num: usize) {
        self.kept.get_or_insert((INIT_MATCH_STACK_SIZE, ptr_num));
    }

    /// `STACK_INIT`.
    pub(super) fn match_start(&mut self, ptr_num: usize) -> Result<(), i32> {
        self.top = 0;
        match self.saved {
            Some(n) => {
                self.is_alloca = false;
                self.cap = n;
            }
            None => {
                self.is_alloca = ptr_num <= ALLOCA_PTR_NUM_LIMIT;
                self.cap = INIT_MATCH_STACK_SIZE;
            }
        }
        self.lim = self.cap.min(self.buf.len());
        self.reserve(self.cap)
    }

    /// `STACK_SAVE`.
    pub(super) fn match_end(&mut self) {
        self.saved = Some(self.cap);
    }

    fn reserve(&mut self, n: usize) -> Result<(), i32> {
        if n > self.buf.capacity() {
            self.buf
                .try_reserve_exact(n - self.buf.len())
                .map_err(|_| ONIGERR_MEMORY)?;
        }
        Ok(())
    }

    /// Makes `buf[top]` writable: doubles the stack if it is full, as C does, and fills more of
    /// the buffer.
    #[cold]
    #[inline(never)]
    pub(super) fn grow(&mut self, limit: u32) -> Result<(), i32> {
        if self.top >= self.cap {
            self.double(limit)?;
        }
        if self.top >= self.buf.len() {
            // Where the limit left `cap` below `top`, C lets this one push through.
            let end = self.cap.max(self.top + 1);
            let n = end.min(self.top + FILL_STEP);
            self.reserve(n)?;
            self.buf.resize(n, Entry::default());
        }
        self.lim = self.cap.min(self.buf.len());
        Ok(())
    }

    /// `stack_double`. Where the limit cuts the new size below what is in use, C has still
    /// allocated the doubled one and lets the one push that asked through.
    fn double(&mut self, limit: u32) -> Result<(), i32> {
        // C counts in `unsigned int`; a stack of 2^31 entries is out of memory first.
        let mut n = self.cap.checked_mul(2).ok_or(ONIGERR_MEMORY)?;
        if n > u32::MAX as usize {
            return Err(ONIGERR_MEMORY);
        }
        let size = n;
        if self.is_alloca {
            self.is_alloca = false;
        } else if limit != 0 && n > limit as usize {
            if self.cap == limit as usize {
                self.match_end();
                return Err(ONIGERR_MATCH_STACK_LIMIT_OVER);
            }
            n = limit as usize;
        }
        if let Err(e) = self.reserve(size.max(self.top + 1)) {
            self.match_end();
            return Err(e);
        }
        self.cap = n;
        Ok(())
    }
}
