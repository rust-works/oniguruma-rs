//! `\X` and the absent operator `(?~...)`.

use super::node::*;
use super::Parser;
use crate::types::*;

impl Parser<'_, '_> {
    /// `\X == (?>\O(?:\Y\O)*)`
    pub(super) fn make_text_segment(&mut self) -> NodeId {
        let options = self.env.options;
        let tree = &mut self.env.tree;
        let boundary = tree.node_new_anchor_with_options(ANCR_NO_TEXT_SEGMENT_BOUNDARY, options);
        let any = tree.node_new_true_anychar();
        let any_cell = tree.onig_node_new_list(any, None);
        let body = tree.onig_node_new_list(boundary, Some(any_cell));
        let repeat = tree.node_new_quantifier(0, INFINITE_REPEAT, true);
        tree[repeat].set_body(Some(body));
        let first = tree.node_new_true_anychar();
        let repeat_cell = tree.onig_node_new_list(repeat, None);
        let list = tree.onig_node_new_list(first, Some(repeat_cell));
        tree.node_new_stop_backtrack(Some(list))
    }

    fn gimmick_id(&self, node: NodeId) -> i32 {
        self.env.tree[node].gimmick().id
    }

    fn update_var(&mut self, update_var_type: i32, id: i32) -> NodeId {
        self.env.node_new_update_var_gimmick(update_var_type, id)
    }

    #[allow(clippy::too_many_arguments)]
    fn make_absent_engine(
        &mut self,
        pre_save_right_id: i32,
        absent: NodeId,
        step_one: NodeId,
        lower: i32,
        upper: i32,
        possessive: bool,
        is_range_cutter: bool,
    ) -> NodeId {
        let save = self.env.node_new_save_gimmick(SAVE_S);
        let id = self.gimmick_id(save);
        let update = self.update_var(UPDATE_VAR_RIGHT_RANGE_FROM_S_STACK, id);
        if is_range_cutter {
            self.env.tree[update].status |= ND_ST_ABSENT_WITH_SIDE_EFFECTS;
        }
        let fail = self.env.tree.node_new_fail();

        let x = self.env.tree.make_list(&[save, absent, update, fail]);
        let x = self.env.tree.make_alt(&[x, step_one]);
        let mut first = self.env.tree.node_new_quantifier(lower, upper, false);
        self.env.tree[first].set_body(Some(x));
        if possessive {
            first = self.env.tree.node_new_stop_backtrack(Some(first));
        }

        let restore = self.update_var(UPDATE_VAR_RIGHT_RANGE_FROM_STACK, pre_save_right_id);
        let fail = self.env.tree.node_new_fail();
        let x = self.env.tree.make_list(&[restore, fail]);
        let x = self.env.tree.make_alt(&[first, x]);
        if is_range_cutter {
            self.env.tree[x].status |= ND_ST_SUPER;
        }
        x
    }

    fn make_absent_tail(&mut self, pre_save_right_id: i32) -> (NodeId, NodeId) {
        let save = self.env.node_new_save_gimmick(SAVE_RIGHT_RANGE);
        let id = self.gimmick_id(save);
        let update = self.update_var(UPDATE_VAR_RIGHT_RANGE_FROM_STACK, id);
        let fail = self.env.tree.node_new_fail();
        let x = self.env.tree.make_list(&[update, fail]);
        let restore = self.update_var(UPDATE_VAR_RIGHT_RANGE_FROM_STACK, pre_save_right_id);
        (save, self.env.tree.make_alt(&[restore, x]))
    }

    /// `(?~|)`
    pub(super) fn make_range_clear(&mut self) -> NodeId {
        let save = self.env.node_new_save_gimmick(SAVE_RIGHT_RANGE);
        let id = self.gimmick_id(save);
        let update = self.update_var(UPDATE_VAR_RIGHT_RANGE_FROM_STACK, id);
        let fail = self.env.tree.node_new_fail();
        let x = self.env.tree.make_list(&[update, fail]);
        let init = self.update_var(UPDATE_VAR_RIGHT_RANGE_INIT, 0);
        self.env.tree[init].status |= ND_ST_ABSENT_WITH_SIDE_EFFECTS;
        let x = self.env.tree.make_alt(&[init, x]);
        self.env.tree[x].status |= ND_ST_SUPER;
        self.env.tree.make_list(&[save, x])
    }

    /// The quantifier, its body and whether it is possessive.
    fn is_simple_one_char_repeat(&self, node: NodeId) -> Option<(NodeId, NodeId, bool)> {
        let tree = &self.env.tree;
        let (quant, possessive) = match &tree[node].kind {
            NodeKind::Quant(_) => (node, false),
            NodeKind::Bag(en) if matches!(en.bag, BagType::StopBacktrack) => {
                let quant = en.body?;
                if !matches!(tree[quant].kind, NodeKind::Quant(_)) {
                    return None;
                }
                (quant, true)
            }
            _ => return None,
        };

        if !tree[quant].quant().greedy {
            return None;
        }

        let body = tree[quant].body()?;
        match &tree[body].kind {
            NodeKind::String(sn) => {
                if crate::enc::onigenc_strlen(self.env.enc, &sn.s, 0, sn.s.len()) != 1 {
                    return None;
                }
            }
            NodeKind::CClass(_) => {}
            _ => return None,
        }

        Some((quant, body, possessive))
    }

    fn make_absent_tree_for_simple_one_char_repeat(
        &mut self,
        absent: NodeId,
        lower: i32,
        upper: i32,
        body: NodeId,
        possessive: bool,
    ) -> NodeId {
        let save = self.env.node_new_save_gimmick(SAVE_RIGHT_RANGE);
        let id1 = self.gimmick_id(save);
        let engine = self.make_absent_engine(id1, absent, body, lower, upper, possessive, false);
        let update = self.update_var(UPDATE_VAR_RIGHT_RANGE_FROM_STACK, id1);
        self.env.tree.make_list(&[save, engine, update])
    }

    pub(super) fn make_absent_tree(
        &mut self,
        absent: NodeId,
        expr: Option<NodeId>,
        is_range_cutter: bool,
    ) -> NodeId {
        if !is_range_cutter {
            match expr {
                None => {
                    // default expr \O*
                    let body = self.env.tree.node_new_true_anychar();
                    return self.make_absent_tree_for_simple_one_char_repeat(
                        absent,
                        0,
                        INFINITE_REPEAT,
                        body,
                        false,
                    );
                }
                Some(expr) => {
                    if let Some((quant, body, possessive)) = self.is_simple_one_char_repeat(expr) {
                        let q = self.env.tree[quant].quant();
                        let (lower, upper) = (q.lower, q.upper);
                        self.env.tree[quant].set_body(None);
                        return self.make_absent_tree_for_simple_one_char_repeat(
                            absent, lower, upper, body, possessive,
                        );
                    }
                }
            }
        }

        let save_right = self.env.node_new_save_gimmick(SAVE_RIGHT_RANGE);
        let id1 = self.gimmick_id(save_right);
        let save_s = self.env.node_new_save_gimmick(SAVE_S);
        let id2 = self.gimmick_id(save_s);
        let any = self.env.tree.node_new_true_anychar();
        let engine =
            self.make_absent_engine(id1, absent, any, 0, INFINITE_REPEAT, true, is_range_cutter);
        let update_s = self.update_var(UPDATE_VAR_S_FROM_STACK, id2);

        let mut ns = alloc::vec![save_right, save_s, engine, update_s];
        if !is_range_cutter {
            let (tail1, tail2) = self.make_absent_tail(id1);
            // C's list ends at a missing expression, which there cannot be here.
            ns.extend(expr);
            ns.push(tail1);
            ns.push(tail2);
        }
        self.env.tree.make_list(&ns)
    }
}
