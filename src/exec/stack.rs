//! The match stack: `StackType` and `stack_double`.

use alloc::vec::Vec;
use core::fmt;

use crate::types::*;

// stack types; the bits are those of C, which the pop loops test.
pub(super) const STK_ALT_FLAG: u32 = 0x0001;
pub(super) const STK_SUPER_ALT: u32 = STK_ALT_FLAG;
pub(super) const STK_ALT: u32 = 0x0002 | STK_ALT_FLAG;
/// Not one of C's: an `ALT` for each byte from `c` to `b`, the one for `b` at the top. `a` is the
/// loop that left them.
pub(super) const STK_ALT_RUN: u32 = 0x0800 | STK_ALT;
/// The same for places that are the starts of characters, ASCII or well-formed ones of more
/// bytes, of which `b` is the last. `zid` is what `Now::extra` would be with only that one gone
/// and this entry too.
pub(super) const STK_ALT_RUN_CHARS: u32 = 0x1000 | STK_ALT_RUN;
/// Not one of C's: `a` dead `ALT`s that each fail in 1 backtrack with no side effects. `c` is
/// `Now::extra` before this entry.
pub(super) const STK_ALT_DEAD: u32 = 0x2000 | STK_ALT_RUN;
/// Not one of C's: `zid + 1` `ALT`s for `AnyChar(Ml)StarPeekNext` / `PushIfPeekNextLoop`, each at
/// an occurrence of needle byte `(kind >> 16) as u8` in `str[c..b]` (with `Now::extra == 0` below
/// it). `a` is the target bytecode address.
pub(super) const STK_ALT_PEEK: u32 = 0x4000 | STK_ALT_RUN;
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
/// | kind              | a                  | b               | c        |
/// |-------------------|--------------------|-----------------|----------|
/// | ALT, SUPER_ALT    | byte code position | string          | extra    |
/// | ALT_RUN           | byte code position | string          | string   |
/// | ALT_DEAD          | dead ALT count     |                 | extra    |
/// | MEM_START, END    | string             | prev start      | prev end |
/// | REPEAT_INC        | count              |                 |          |
/// | EMPTY_CHECK_START | string             |                 |          |
/// | CALL_FRAME        | return position    | prev call frame |          |
/// | RETURN            | call frame index   |                 |          |
/// | SAVE_VAL          | save type          | value           |          |
/// | MARK              | extra              | string          |          |
/// | CALLOUT           | callout number     |                 |          |
///
/// `zid` is a group, repeat, check, mark or save id, or the characters a look-behind still has
/// to step back.
///
/// `extra` is by how many entries C's stack is higher there, as an `ALT_RUN` below stands for
/// more than one; that of an `ALT_RUN` is in `zid`. Going back to the entry restores it.
#[derive(Debug, Clone, Copy, Default)]
// In this order, so that `b` and `c` of a group are not copied as one: they have often just been
// written one after the other, and a load of both would have to wait until that is through.
#[repr(C)]
pub(crate) struct Entry {
    pub(super) kind: u32,
    pub(super) zid: u32,
    pub(super) b: usize,
    pub(super) a: usize,
    pub(super) c: usize,
}

/// The stack, and how C would have allocated it: the match-stack limit is only checked when a
/// heap stack is doubled, so what it allows depends on what the stack did before.
///
/// Entries above `top` keep what they held, as in C.
///
/// `buf` is filled as the stack gets there, so that, as with C's `realloc`, pages that are never
/// reached are never written.
#[derive(Clone, Default)]
pub(crate) struct Stack {
    pub(super) buf: Vec<Entry>,
    pub(super) top: usize,
    /// `stk_end - stk_base`.
    pub(super) cap: usize,
    /// By how many entries C's stack is higher than `top`.
    pub(super) extra: usize,
    /// Below it a push needs nothing but the write: see `room`.
    pub(super) lim: usize,
    /// The stack is still the `alloca` one, which is doubled without looking at the limit.
    is_alloca: bool,
    /// Whether the search has a stack that it got or saved, `msa->stack_p`, of `cap` entries.
    saved: bool,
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

/// How many entries of the buffer are filled at first. Most searches need no more, and an allocator
/// has room of this size, 1024 bytes, at hand more often than for all that C has on its stack.
const FIRST_FILL: usize = 32;

/// How many are filled at a time after that, at least and at most.
const MIN_FILL_STEP: usize = 1024;
const MAX_FILL_STEP: usize = 16384;

/// Up to where a buffer is filled next of which `n` entries are filled.
fn next_fill(n: usize) -> usize {
    if n < FIRST_FILL {
        FIRST_FILL
    } else {
        n.saturating_add(n.clamp(MIN_FILL_STEP, MAX_FILL_STEP))
    }
}

impl Stack {
    /// `MATCH_ARG_INIT`, and what `STACK_INIT` does the first time.
    pub(super) fn search_start(&mut self, ptr_num: usize) {
        match self.kept {
            Some((n, kept_ptr_num)) if kept_ptr_num == ptr_num => {
                self.kept = None;
                self.saved = true;
                self.is_alloca = false;
                self.cap = n;
            }
            _ => {
                self.saved = false;
                self.is_alloca = ptr_num <= ALLOCA_PTR_NUM_LIMIT;
                self.cap = INIT_MATCH_STACK_SIZE;
            }
        }
    }

    /// `MATCH_ARG_FREE`.
    pub(super) fn search_end(&mut self, ptr_num: usize) {
        if self.saved && self.kept.is_none() && self.cap != 0 {
            self.kept = Some((self.cap, ptr_num));
        }
    }

    /// `stk_end - stk_base` at the start of a search.
    pub(super) fn first_cap(&self, ptr_num: usize) -> usize {
        match self.kept {
            Some((n, kept_ptr_num)) if kept_ptr_num == ptr_num => n,
            _ => INIT_MATCH_STACK_SIZE,
        }
    }

    /// Whether the search starts on C's `alloca` stack (where the first `stack_double` is not
    /// checked against `match_stack_limit`).
    pub(super) fn first_is_alloca(&self, ptr_num: usize) -> bool {
        match self.kept {
            Some((_, kept_ptr_num)) if kept_ptr_num == ptr_num => false,
            _ => ptr_num <= ALLOCA_PTR_NUM_LIMIT,
        }
    }

    /// What is kept for the next search: the size of the stack, and for which `ptr_num`.
    pub(super) fn kept(&self) -> Option<(usize, usize)> {
        self.kept
    }

    /// Whether there is the stack of a search before, which none after that takes the place of.
    pub(super) fn has_kept(&self) -> bool {
        self.kept.is_some()
    }

    /// What a search with one match leaves, if the stack never had to grow: `search_start`,
    /// `match_start`, `match_end` and `search_end`.
    pub(super) fn search_without_growing(&mut self, ptr_num: usize) {
        self.kept.get_or_insert((INIT_MATCH_STACK_SIZE, ptr_num));
    }

    /// What a search leaves when its stack ended at `cap` entries: `search_start`, doubling to
    /// `cap`, and `search_end`.
    pub(super) fn search_with_cap(&mut self, ptr_num: usize, cap: usize) {
        match self.kept {
            None => self.kept = Some((cap, ptr_num)),
            Some((_, kept_ptr_num)) if kept_ptr_num == ptr_num => {
                self.kept = Some((cap, ptr_num));
            }
            Some(_) => {}
        }
    }

    /// What an attempt leaves for which the stack never had to grow.
    pub(super) fn match_without_growing(&mut self) {
        self.match_start();
        self.match_end();
    }

    /// `STACK_INIT`.
    #[inline]
    pub(super) fn match_start(&mut self) {
        self.top = 0;
        self.extra = 0;
        self.lim = self.room(0);
    }

    /// Up to where the stack can go before C would have to double it, and within the buffer.
    #[inline]
    pub(super) fn room(&self, extra: usize) -> usize {
        self.cap.saturating_sub(extra).min(self.buf.len())
    }

    /// `STACK_SAVE`.
    #[inline]
    pub(super) fn match_end(&mut self) {
        self.saved = true;
        self.is_alloca = false;
    }

    /// Makes `buf[top]` writable, and the stack large enough for `n` more entries: doubles it
    /// each time that it is full, as C does, and fills more of the buffer.
    #[cold]
    #[inline(never)]
    pub(super) fn grow(&mut self, n: usize, limit: u32) -> Result<(), i32> {
        let before = (self.cap, self.is_alloca);
        let mut at = self.top + self.extra;
        // not more than there can be, which `double` refuses
        let end = at.saturating_add(n);
        while at < end {
            if at >= self.cap {
                self.double(limit)?;
                // Where the limit left `cap` below `at`, C lets this one push through.
                at += 1;
            } else {
                at = end.min(self.cap);
            }
        }
        if self.top >= self.buf.len() {
            let n = self.cap.clamp(self.top + 1, next_fill(self.top));
            if self.buf.try_reserve(n - self.buf.len()).is_err() {
                self.without_memory(before);
                return Err(ONIGERR_MEMORY);
            }
            self.buf.resize(n, Entry::default());
        }
        self.lim = self.room(self.extra);
        Ok(())
    }

    /// What C leaves of a stack that had `cap` entries when the memory for more was refused: that one. If
    /// it was the `alloca` one, it is copied to where it can stay, and nothing is left if there is no
    /// memory for that either.
    fn without_memory(&mut self, (cap, was_alloca): (usize, bool)) {
        let has_doubled = self.cap != cap;
        let is_left = if was_alloca {
            // else it is the copy after an attempt that was refused, as the stack itself needs none
            let mut copy = Vec::<Entry>::new();
            // which the compiler would leave out, and take for granted
            has_doubled
                && core::hint::black_box(&mut copy)
                    .try_reserve_exact(cap)
                    .is_ok()
        } else {
            // else it is the first one of the search, and has not been doubled yet
            has_doubled || self.saved || cap != INIT_MATCH_STACK_SIZE
        };
        // `search_end` keeps none of 0 entries
        self.cap = if is_left { cap } else { 0 };
        self.match_end();
    }

    /// `stack_double`. Where the limit cuts the new size below what is in use, C has still
    /// allocated the doubled one and lets the one push that asked through.
    fn double(&mut self, limit: u32) -> Result<(), i32> {
        // C counts in `unsigned int`; a stack of 2^31 entries is out of memory first.
        let mut n = self.cap.checked_mul(2).ok_or(ONIGERR_MEMORY)?;
        if n > u32::MAX as usize {
            return Err(ONIGERR_MEMORY);
        }
        if self.is_alloca {
            self.is_alloca = false;
        } else if limit != 0 && n > limit as usize {
            if self.cap == limit as usize {
                self.match_end();
                return Err(ONIGERR_MATCH_STACK_LIMIT_OVER);
            }
            n = limit as usize;
        }
        self.cap = n;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_entries_than_there_can_be_are_an_error() {
        for (limit, error) in [(0, ONIGERR_MEMORY), (1000, ONIGERR_MATCH_STACK_LIMIT_OVER)] {
            let mut stack = Stack::default();
            stack.search_start(0);
            stack.match_start();
            assert_eq!(stack.grow(1, limit), Ok(()));
            stack.top = 1;
            assert_eq!(stack.grow(usize::MAX, limit), Err(error));
        }
    }

    /// The matcher writes `buf[top]` unasked after `grow`, and below `lim` without calling it.
    #[test]
    fn grow_makes_room_for_the_next_entry_and_leaves_the_size_to_c() {
        for limit in [0, 7, 100, 161, 5000] {
            for ptr_num in [0, ALLOCA_PTR_NUM_LIMIT + 1] {
                let mut stack = Stack::default();
                stack.search_start(ptr_num);
                stack.match_start();
                assert_eq!(stack.lim, 0);
                // C's stack of the same history, which has all its entries from the start
                let mut c = stack.clone();
                for top in 0..3000 {
                    stack.top = top;
                    c.top = top;
                    let full = top >= c.cap;
                    let of_c = if full { c.double(limit) } else { Ok(()) };
                    if top >= stack.lim {
                        assert_eq!(stack.grow(1, limit), of_c, "limit {limit}, top {top}");
                    } else {
                        assert!(!full, "limit {limit}, top {top}");
                    }
                    assert_eq!(stack.cap, c.cap, "limit {limit}, top {top}");
                    if of_c.is_err() {
                        break;
                    }
                    assert!(top < stack.buf.len(), "limit {limit}, top {top}");
                    assert!(stack.lim <= stack.buf.len(), "limit {limit}, top {top}");
                    assert!(stack.buf.len() <= stack.cap.max(top + 1));
                }
                stack.match_end();
                stack.search_end(ptr_num);
                assert_eq!(stack.kept(), Some((c.cap, ptr_num)));
            }
        }
    }
}
