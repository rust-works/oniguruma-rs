//! The node constructors and the other tree helpers of `regparse.c`.

use crate::bytes::Bytes;

use super::node::*;
use super::{opton_is_ascii_mode_ctype, ParseEnv};
use crate::enc::{onigenc_get_prev_char_head, Encoding};
use crate::types::*;

impl Tree {
    pub(super) fn node_new_cclass(&mut self) -> NodeId {
        self.add(|| NodeKind::CClass(CClassNode::default()))
    }

    pub(super) fn node_new_ctype(
        &mut self,
        ctype: i32,
        not: bool,
        options: OnigOptionType,
    ) -> NodeId {
        self.add(|| {
            NodeKind::Ctype(CtypeNode {
                ctype,
                not,
                ascii_mode: opton_is_ascii_mode_ctype(ctype, options),
            })
        })
    }

    pub(super) fn node_new_anychar(&mut self, options: OnigOptionType) -> NodeId {
        let node = self.node_new_ctype(CTYPE_ANYCHAR, false, options);
        if options & ONIG_OPTION_MULTILINE != 0 {
            self[node].status |= ND_ST_MULTILINE;
        }
        node
    }

    pub(super) fn node_new_no_newline(&mut self) -> NodeId {
        self.node_new_anychar(ONIG_OPTION_NONE)
    }

    pub(super) fn node_new_true_anychar(&mut self) -> NodeId {
        self.node_new_anychar(ONIG_OPTION_MULTILINE)
    }

    pub fn onig_node_new_list(&mut self, left: NodeId, right: Option<NodeId>) -> NodeId {
        self.add(|| {
            NodeKind::List(ConsAltNode {
                car: left,
                cdr: right,
                code_len: None,
            })
        })
    }

    pub fn onig_node_new_alt(&mut self, left: NodeId, right: Option<NodeId>) -> NodeId {
        self.extra_ops = self.extra_ops.saturating_add(2);
        self.add(|| {
            NodeKind::Alt(ConsAltNode {
                car: left,
                cdr: right,
                code_len: None,
            })
        })
    }

    /// `make_list`; `ns` is not empty.
    pub(super) fn make_list(&mut self, ns: &[NodeId]) -> NodeId {
        self.may_reduce = true;
        let mut r = None;
        for &n in ns.iter().rev() {
            r = Some(self.onig_node_new_list(n, r));
        }
        r.expect("make_list of nothing")
    }

    /// `make_alt`; `ns` is not empty.
    pub(super) fn make_alt(&mut self, ns: &[NodeId]) -> NodeId {
        self.may_reduce = true;
        let mut r = None;
        for &n in ns.iter().rev() {
            r = Some(self.onig_node_new_alt(n, r));
        }
        r.expect("make_alt of nothing")
    }

    pub(super) fn node_new_anchor(&mut self, anchor_type: u32) -> NodeId {
        if anchor_type
            & (ANCR_PREC_READ | ANCR_PREC_READ_NOT | ANCR_LOOK_BEHIND | ANCR_LOOK_BEHIND_NOT)
            != 0
        {
            self.extra_ops = self.extra_ops.saturating_add(6);
        }
        self.add(|| {
            NodeKind::Anchor(AnchorNode {
                body: None,
                anchor_type,
                char_min_len: 0,
                char_max_len: INFINITE_LEN,
                ascii_mode: false,
                lead_node: None,
                code_len: None,
            })
        })
    }

    pub(super) fn node_new_anchor_with_options(
        &mut self,
        anchor_type: u32,
        options: OnigOptionType,
    ) -> NodeId {
        let node = self.node_new_anchor(anchor_type);
        let word_ascii = options & (ONIG_OPTION_WORD_IS_ASCII | ONIG_OPTION_POSIX_IS_ASCII) != 0;
        self[node].anchor_mut().ascii_mode = word_ascii && is_word_anchor_type(anchor_type);

        if (anchor_type == ANCR_TEXT_SEGMENT_BOUNDARY
            || anchor_type == ANCR_NO_TEXT_SEGMENT_BOUNDARY)
            && options & ONIG_OPTION_TEXT_SEGMENT_WORD != 0
        {
            self[node].status |= ND_ST_TEXT_SEGMENT_WORD;
        }
        node
    }

    pub(super) fn node_new_quantifier(
        &mut self,
        lower: i32,
        upper: i32,
        by_number: bool,
    ) -> NodeId {
        self.extra_ops = self.extra_ops.saturating_add(4);
        let node = self.add(|| {
            NodeKind::Quant(QuantNode {
                body: None,
                lower,
                upper,
                greedy: true,
                emptiness: BodyEmptyType::IsNotEmpty,
                head_exact: None,
                next_head_exact: None,
                include_referred: 0,
                empty_status_mem: 0,
                code_len: None,
            })
        });
        if by_number {
            self[node].status |= ND_ST_BY_NUMBER;
        }
        node
    }

    pub fn onig_node_new_bag(&mut self, bag: BagType) -> NodeId {
        self.add(|| {
            NodeKind::Bag(BagNode {
                body: None,
                bag,
                min_len: 0,
                max_len: 0,
                min_char_len: 0,
                max_char_len: 0,
                opt_count: 0,
                code_len: None,
            })
        })
    }

    pub(super) fn node_new_stop_backtrack(&mut self, body: Option<NodeId>) -> NodeId {
        self.extra_ops = self.extra_ops.saturating_add(2);
        let node = self.onig_node_new_bag(BagType::StopBacktrack);
        self[node].set_body(body);
        node
    }

    pub(super) fn node_new_bag_if_else(
        &mut self,
        cond: NodeId,
        then: Option<NodeId>,
        els: Option<NodeId>,
    ) -> NodeId {
        self.extra_ops = self.extra_ops.saturating_add(6);
        let n = self.onig_node_new_bag(BagType::IfElse { then, els });
        self[n].set_body(Some(cond));
        n
    }

    pub(super) fn node_new_memory(&mut self, is_named: bool) -> NodeId {
        let node = self.onig_node_new_bag(BagType::Memory {
            regnum: 0,
            called_addr: -1,
            entry_count: 1,
            called_state: 0,
        });
        if is_named {
            self[node].status |= ND_ST_NAMED_GROUP;
        }
        node
    }

    pub(super) fn node_new_option(&mut self, options: OnigOptionType) -> NodeId {
        self.onig_node_new_bag(BagType::Option { options })
    }

    pub(super) fn node_new_group(&mut self, content: NodeId) -> NodeId {
        self.onig_node_new_list(content, None)
    }

    pub(super) fn node_drop_group(&mut self, group: NodeId) -> NodeId {
        self[group].cons().car
    }

    pub(super) fn node_set_fail(&mut self, node: NodeId) {
        self[node].kind = NodeKind::Gimmick(GimmickNode {
            gimmick: GimmickType::Fail,
            detail_type: 0,
            num: 0,
            id: 0,
        });
    }

    pub(super) fn node_new_fail(&mut self) -> NodeId {
        self.add(|| {
            NodeKind::Gimmick(GimmickNode {
                gimmick: GimmickType::Fail,
                detail_type: 0,
                num: 0,
                id: 0,
            })
        })
    }

    /// Keeps the node's status, as C does.
    pub fn onig_node_reset_fail(&mut self, node: NodeId) {
        self.node_set_fail(node);
    }

    pub fn onig_node_reset_empty(&mut self, node: NodeId) {
        self[node].kind = NodeKind::String(StrNode::default());
    }

    pub fn onig_node_new_str(&mut self, s: &[u8]) -> NodeId {
        let node = self.add(|| {
            NodeKind::String(StrNode {
                s: Bytes::default(),
                flag: 0,
            })
        });
        // In its place: where it is copied from, it would still be being written.
        self[node].str_mut().s.extend_from_slice(s);
        node
    }

    pub(super) fn node_new_str_with_options(
        &mut self,
        s: &[u8],
        options: OnigOptionType,
    ) -> NodeId {
        let node = self.onig_node_new_str(s);
        if options & ONIG_OPTION_IGNORECASE != 0 {
            self[node].status |= ND_ST_IGNORECASE;
        }
        node
    }

    pub(super) fn node_new_str_crude(&mut self, s: &[u8], options: OnigOptionType) -> NodeId {
        let node = self.node_new_str_with_options(s, options);
        self[node].str_mut().flag |= ND_STRING_CRUDE;
        self.may_reduce = true;
        node
    }

    pub(super) fn node_new_empty(&mut self) -> NodeId {
        self.onig_node_new_str(&[])
    }

    pub(super) fn node_new_str_crude_char(&mut self, c: u8, options: OnigOptionType) -> NodeId {
        self.node_new_str_crude(&[c], options)
    }

    /// Appends to a string node.
    pub fn onig_node_str_cat(&mut self, node: NodeId, s: &[u8]) {
        self[node].str_mut().s.extend_from_slice(s);
    }

    pub fn onig_node_str_clear(&mut self, node: NodeId) {
        let sn = self[node].str_mut();
        sn.flag = 0;
        sn.s = Bytes::default();
    }

    pub fn onig_node_str_set(&mut self, node: NodeId, s: &[u8]) {
        self.onig_node_str_clear(node);
        self.onig_node_str_cat(node, s);
    }

    pub(super) fn str_node_split_last_char(
        &mut self,
        node: NodeId,
        enc: Encoding,
    ) -> Option<NodeId> {
        let s = &self[node].str_().s;
        if s.is_empty() {
            return None;
        }
        let p = onigenc_get_prev_char_head(enc, s, 0, s.len())?;
        if p == 0 {
            return None;
        }
        // can be split.
        let tail = s[p..].into();
        let flag = self[node].str_().flag;
        let status = self[node].status;
        let rn = self.add(|| NodeKind::String(StrNode { s: tail, flag }));
        self[rn].status = status;
        self[node].str_mut().s.truncate(p);
        Some(rn)
    }

    pub(super) fn str_node_can_be_split(&self, node: NodeId, enc: Encoding) -> bool {
        let s = &self[node].str_().s;
        !s.is_empty() && enc.mbc_enc_len(s, 0) < s.len()
    }

    /// Shallow copy of a list, alt or anchor (the caller fixes the links), or a copy of a string,
    /// class or ctype node.
    pub fn onig_node_copy(&mut self, from: NodeId) -> Result<NodeId, i32> {
        match self[from].kind {
            NodeKind::List(_)
            | NodeKind::Alt(_)
            | NodeKind::Anchor(_)
            | NodeKind::String(_)
            | NodeKind::CClass(_)
            | NodeKind::Ctype(_) => {}
            _ => return Err(ONIGERR_TYPE_BUG),
        }
        let copy = self[from].clone();
        let id = NodeId::new(self.nodes.len());
        self.nodes.push(copy);
        Ok(id)
    }
}

impl ParseEnv<'_> {
    pub(super) fn node_new_save_gimmick(&mut self, save_type: i32) -> NodeId {
        let id = self.id_entry();
        self.tree.add(|| {
            NodeKind::Gimmick(GimmickNode {
                gimmick: GimmickType::Save,
                detail_type: save_type,
                num: 0,
                id,
            })
        })
    }

    pub(super) fn node_new_update_var_gimmick(&mut self, update_var_type: i32, id: i32) -> NodeId {
        self.tree.add(|| {
            NodeKind::Gimmick(GimmickNode {
                gimmick: GimmickType::UpdateVar,
                detail_type: update_var_type,
                num: 0,
                id,
            })
        })
    }

    pub(super) fn node_new_keep(&mut self) -> NodeId {
        let node = self.node_new_save_gimmick(SAVE_KEEP);
        self.keep_num += 1;
        node
    }

    pub(super) fn node_new_callout(&mut self, callout_of: u32, num: i32, id: i32) -> NodeId {
        self.tree.add(|| {
            NodeKind::Gimmick(GimmickNode {
                gimmick: GimmickType::Callout,
                detail_type: callout_of as i32,
                num,
                id,
            })
        })
    }

    pub(super) fn node_new_backref(
        &mut self,
        backrefs: &[i32],
        by_name: bool,
        exist_level: bool,
        nest_level: i32,
    ) -> NodeId {
        let mut status = 0;
        if by_name {
            status |= ND_ST_BY_NAME;
        }
        if self.options & ONIG_OPTION_IGNORECASE != 0 {
            status |= ND_ST_IGNORECASE;
        }
        if exist_level {
            status |= ND_ST_NEST_LEVEL;
        }
        for &b in backrefs {
            if b <= self.num_mem
                && self
                    .mem_env
                    .get(b as usize)
                    .is_none_or(|m| m.mem_node.is_none())
            {
                status |= ND_ST_RECURSION; // /...(\1).../
                break;
            }
        }
        let node = self.tree.add(|| {
            NodeKind::BackRef(BackRefNode {
                backs: backrefs.into(),
                nest_level: if exist_level { nest_level } else { 0 },
            })
        });
        self.tree[node].status = status;
        self.backref_num += 1;
        node
    }

    pub(super) fn node_new_backref_checker(
        &mut self,
        backrefs: &[i32],
        by_name: bool,
        exist_level: bool,
        nest_level: i32,
    ) -> NodeId {
        let node = self.node_new_backref(backrefs, by_name, exist_level, nest_level);
        self.tree[node].status |= ND_ST_CHECKER;
        node
    }

    pub(super) fn node_new_general_newline(&mut self) -> Result<NodeId, i32> {
        static GENERAL_NEWLINE_MB: [OnigCodePoint; 5] = [2, 0x85, 0x85, 0x2028, 0x2029];

        // Valid ASCII `\r\n` inside `IfElse` condition: never adjacent to another string in a
        // `List`, so `may_reduce` does not need to be set.
        let crnl = self.tree.onig_node_new_str(b"\r\n");
        self.tree[crnl].str_mut().flag |= ND_STRING_CRUDE;
        let mut cc = CClassNode::default();
        // Code points 0x0a..=0x0d (`\n`, `\x0b`, `\x0c`, `\r`).
        cc.bs[0] = 0b1111 << 0x0a;
        if self.enc.is_unicode_encoding() {
            cc.mbuf.set_static(&GENERAL_NEWLINE_MB);
        }
        let ncc = self.tree.add(|| NodeKind::CClass(cc));

        Ok(self.tree.node_new_bag_if_else(crnl, None, Some(ncc)))
    }
}
