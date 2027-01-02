//! The tree passes of `regcomp.c` that run before tuning, and those for subexp calls and empty
//! repeats.
//!
//! The functions recurse as deeply as the tree; each arm that needs locals is its own function
//! so that a level costs little stack.

use alloc::vec::Vec;

use super::Tuner;
use crate::parse::*;
use crate::syntax::*;
use crate::types::*;

pub(super) const IN_ALT: i32 = 1 << 0;
pub(super) const IN_NOT: i32 = 1 << 1;
pub(super) const IN_REAL_REPEAT: i32 = 1 << 2;
pub(super) const IN_VAR_REPEAT: i32 = 1 << 3;
pub(super) const IN_ZERO_REPEAT: i32 = 1 << 4;
pub(super) const IN_MULTI_ENTRY: i32 = 1 << 5;
pub(super) const IN_PREC_READ: i32 = 1 << 6;
pub(super) const IN_LOOK_BEHIND: i32 = 1 << 7;
pub(super) const IN_PEEK: i32 = 1 << 8;

const RECURSION_EXIST: i32 = 1 << 0;
const RECURSION_MUST: i32 = 1 << 1;
const RECURSION_INFINITE: i32 = 1 << 2;

const IN_RECURSION: i32 = 1 << 0;
const FOUND_CALLED_NODE: i32 = 1;

/// The `Then` and `Else` of an if-else bag.
pub(super) fn if_else_parts(n: &Node) -> Option<(Option<NodeId>, Option<NodeId>)> {
    match &n.kind {
        NodeKind::Bag(BagNode {
            bag: BagType::IfElse { then, els },
            ..
        }) => Some((*then, *els)),
        _ => None,
    }
}

/// `m.regnum`, if the node is a capture group.
pub(super) fn memory_regnum(n: &Node) -> Option<i32> {
    match &n.kind {
        NodeKind::Bag(BagNode {
            bag: BagType::Memory { regnum, .. },
            ..
        }) => Some(*regnum),
        _ => None,
    }
}

impl Tuner<'_, '_> {
    /// The body of a node that has one by construction.
    pub(super) fn body(&self, node: NodeId) -> Result<NodeId, i32> {
        self.env.tree[node].body().ok_or(ONIGERR_PARSER_BUG)
    }

    /// `PARSEENV_MEMENV(env)[num].mem_node`.
    pub(super) fn mem_node(&self, num: i32) -> Result<NodeId, i32> {
        self.env
            .mem_env
            .get(num as usize)
            .and_then(|m| m.mem_node)
            .ok_or(ONIGERR_PARSER_BUG)
    }

    /// `check_whole_options_position`.
    pub(super) fn check_whole_options_position(&self, mut node: NodeId) -> Result<(), i32> {
        let mut is_list = false;
        loop {
            let n = &self.env.tree[node];
            match &n.kind {
                NodeKind::List(c) => {
                    if c.cdr.is_some() {
                        is_list = true;
                    }
                    node = c.car;
                }
                NodeKind::Bag(b) => {
                    if matches!(b.bag, BagType::Option { .. })
                        && n.has_status(ND_ST_WHOLE_OPTIONS)
                        && !(is_list && b.body.is_some())
                    {
                        return Ok(());
                    }
                    break;
                }
                _ => break,
            }
        }
        Err(ONIGERR_INVALID_GROUP_OPTION)
    }

    fn check_valid_string(&self, node: NodeId) -> Result<(), i32> {
        let s = &self.env.tree[node].str_().s;
        if !self.reg.enc.is_valid_mbc_string(s, 0, s.len()) {
            return Err(ONIGERR_INVALID_WIDE_CHAR_VALUE);
        }
        Ok(())
    }

    /// `reduce_string_list`: joins the adjacent strings of each list.
    pub(super) fn reduce_string_list(&mut self, node: NodeId) -> Result<(), i32> {
        match &self.env.tree[node].kind {
            NodeKind::List(_) => self.reduce_string_list_list(node),
            NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    self.reduce_string_list(c.car)?;
                    next = c.cdr;
                }
                Ok(())
            }
            NodeKind::String(_) => self.check_valid_string(node),
            NodeKind::Anchor(a) => match a.body {
                Some(b) => self.reduce_string_list(b),
                None => Ok(()),
            },
            NodeKind::Quant(_) => {
                let b = self.body(node)?;
                self.reduce_string_list(b)
            }
            NodeKind::Bag(_) => {
                let b = self.body(node)?;
                self.reduce_string_list(b)?;
                if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                    if let Some(then) = then {
                        self.reduce_string_list(then)?;
                    }
                    if let Some(els) = els {
                        self.reduce_string_list(els)?;
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Whether `reduce_string_list` changes nothing, for debug builds.
    pub(super) fn is_reduced(&mut self, root: NodeId) -> bool {
        // the strings, and the lists, as an empty one is joined without a change to either
        let parts = |tree: &Tree| -> Vec<_> {
            let string = |n: &Node| n.is_string().then(|| n.str_().s.to_vec());
            let next = |n: &Node| n.is_list().then(|| n.cons().cdr);
            tree.nodes.iter().map(|n| (string(n), next(n))).collect()
        };
        let before = parts(&self.env.tree);
        self.reduce_string_list(root).is_ok() && parts(&self.env.tree) == before
    }

    fn reduce_string_list_list(&mut self, node: NodeId) -> Result<(), i32> {
        let mut prev: Option<NodeId> = None;
        let mut prev_node = node;
        let mut next = Some(node);
        while let Some(cell) = next {
            let c = self.env.tree[cell].cons();
            next = c.cdr;
            let curr = c.car;
            if matches!(self.env.tree[curr].kind, NodeKind::String(_)) {
                match prev {
                    Some(p)
                        if self.env.tree[curr].str_().flag == self.env.tree[p].str_().flag
                            && self.env.tree[curr].status == self.env.tree[p].status =>
                    {
                        // node_str_node_cat and remove_from_list
                        let s = core::mem::take(&mut self.env.tree[curr].str_mut().s);
                        self.env.tree.onig_node_str_cat(p, &s);
                        if self.env.tree[prev_node].cons().cdr == Some(cell) {
                            self.env.tree[prev_node].cons_mut().cdr = c.cdr;
                            self.env.tree[cell].cons_mut().cdr = None;
                        }
                    }
                    _ => {
                        prev = Some(curr);
                        prev_node = cell;
                    }
                }
            } else {
                if let Some(p) = prev.take() {
                    self.check_valid_string(p)?;
                }
                if !self.env.tree[curr].is_plain() {
                    self.reduce_string_list(curr)?;
                }
                prev_node = cell;
            }
        }
        if let Some(p) = prev {
            self.check_valid_string(p)?;
        }
        Ok(())
    }

    /// `make_named_capture_number_map`. Returns C's 0 or 1 and what `*plink` becomes.
    fn make_named_capture_number_map(
        &mut self,
        node: NodeId,
        map: &mut [i32],
        counter: &mut i32,
    ) -> Result<(i32, NodeId), i32> {
        match self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    let (_, car) = self.make_named_capture_number_map(c.car, map, counter)?;
                    self.env.tree[n].cons_mut().car = car;
                    next = c.cdr;
                }
            }
            NodeKind::Quant(_) => {
                let b = self.body(node)?;
                let (r, b) = self.make_named_capture_number_map(b, map, counter)?;
                self.env.tree[node].set_body(Some(b));
                if r == 1 && matches!(self.env.tree[b].kind, NodeKind::Quant(_)) {
                    self.env.tree.onig_reduce_nested_quantifier(node)?;
                }
            }
            NodeKind::Bag(_) => return self.make_named_capture_number_map_bag(node, map, counter),
            NodeKind::Anchor(_) => {
                if let Some(b) = self.env.tree[node].body() {
                    let (_, b) = self.make_named_capture_number_map(b, map, counter)?;
                    self.env.tree[node].set_body(Some(b));
                }
            }
            _ => {}
        }
        Ok((0, node))
    }

    fn make_named_capture_number_map_bag(
        &mut self,
        node: NodeId,
        map: &mut [i32],
        counter: &mut i32,
    ) -> Result<(i32, NodeId), i32> {
        let body = self.body(node)?;
        let named = self.env.tree[node].has_status(ND_ST_NAMED_GROUP);
        match self.env.tree[node].bag().bag {
            BagType::Memory { regnum, .. } => {
                if !named {
                    self.env.tree[node].set_body(None);
                    let (_, body) = self.make_named_capture_number_map(body, map, counter)?;
                    return Ok((1, body));
                }
                *counter += 1;
                *map.get_mut(regnum as usize).ok_or(ONIGERR_PARSER_BUG)? = *counter;
                if let BagType::Memory { regnum, .. } = &mut self.env.tree[node].bag_mut().bag {
                    *regnum = *counter;
                }
                let (_, b) = self.make_named_capture_number_map(body, map, counter)?;
                self.env.tree[node].set_body(Some(b));
            }
            BagType::IfElse { then, els } => {
                let (_, b) = self.make_named_capture_number_map(body, map, counter)?;
                self.env.tree[node].set_body(Some(b));
                let then = match then {
                    Some(t) => Some(self.make_named_capture_number_map(t, map, counter)?.1),
                    None => None,
                };
                let els = match els {
                    Some(e) => Some(self.make_named_capture_number_map(e, map, counter)?.1),
                    None => None,
                };
                self.env.tree[node].bag_mut().bag = BagType::IfElse { then, els };
            }
            _ => {
                let (_, b) = self.make_named_capture_number_map(body, map, counter)?;
                self.env.tree[node].set_body(Some(b));
            }
        }
        Ok((0, node))
    }

    /// `renumber_backref_traverse`.
    fn renumber_backref_traverse(&mut self, node: NodeId, map: &[i32]) -> Result<(), i32> {
        match self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    self.renumber_backref_traverse(c.car, map)?;
                    next = c.cdr;
                }
            }
            NodeKind::Quant(_) => {
                let b = self.body(node)?;
                self.renumber_backref_traverse(b, map)?;
            }
            NodeKind::Bag(_) => {
                let b = self.body(node)?;
                self.renumber_backref_traverse(b, map)?;
                if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                    if let Some(then) = then {
                        self.renumber_backref_traverse(then, map)?;
                    }
                    if let Some(els) = els {
                        self.renumber_backref_traverse(els, map)?;
                    }
                }
            }
            NodeKind::BackRef(_) => {
                // renumber_backref_node
                if !self.env.tree[node].has_status(ND_ST_BY_NAME) {
                    return Err(ONIGERR_NUMBERED_BACKREF_OR_CALL_NOT_ALLOWED);
                }
                let backs = &mut self.env.tree[node].backref_mut().backs;
                let mut pos = 0;
                for i in 0..backs.len() {
                    let n = map.get(backs[i] as usize).copied().unwrap_or(0);
                    if n > 0 {
                        backs[pos] = n;
                        pos += 1;
                    }
                }
                backs.truncate(pos);
            }
            NodeKind::Anchor(_) => {
                if let Some(b) = self.env.tree[node].body() {
                    self.renumber_backref_traverse(b, map)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `numbered_ref_check`.
    pub(super) fn numbered_ref_check(&self, node: NodeId) -> Result<(), i32> {
        let n = &self.env.tree[node];
        match &n.kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    self.numbered_ref_check(c.car)?;
                    next = c.cdr;
                }
            }
            NodeKind::Anchor(a) => {
                if let Some(b) = a.body {
                    self.numbered_ref_check(b)?;
                }
            }
            NodeKind::Quant(_) => self.numbered_ref_check(self.body(node)?)?,
            NodeKind::Bag(_) => {
                self.numbered_ref_check(self.body(node)?)?;
                if let Some((then, els)) = if_else_parts(n) {
                    if let Some(then) = then {
                        self.numbered_ref_check(then)?;
                    }
                    if let Some(els) = els {
                        self.numbered_ref_check(els)?;
                    }
                }
            }
            NodeKind::BackRef(_) if !n.has_status(ND_ST_BY_NAME) => {
                return Err(ONIGERR_NUMBERED_BACKREF_OR_CALL_NOT_ALLOWED);
            }
            _ => {}
        }
        Ok(())
    }

    /// `disable_noname_group_capture`; returns the new root.
    pub(super) fn disable_noname_group_capture(&mut self, root: NodeId) -> Result<NodeId, i32> {
        let num_mem = self.env.num_mem;
        let mut map: Vec<i32> = alloc::vec![0; num_mem as usize + 1];
        let mut counter = 0;
        let (_, root) = self.make_named_capture_number_map(root, &mut map, &mut counter)?;

        self.renumber_backref_traverse(root, &map)?;

        let mut pos = 1;
        for (i, &new) in map.iter().enumerate().skip(1) {
            if new > 0 {
                self.env.mem_env[pos] = self.env.mem_env[i];
                pos += 1;
            }
        }

        let loc = self.env.cap_history;
        self.env.cap_history = 0;
        for i in 1..=ONIG_MAX_CAPTURE_HISTORY_GROUP {
            if mem_status_at(loc, i) {
                let new = map.get(i as usize).copied().unwrap_or(0);
                mem_status_on_simple(&mut self.env.cap_history, new);
            }
        }

        self.env.num_mem = self.env.num_named;
        self.reg.num_mem = self.env.num_named;
        self.reg.extra.make().names.onig_renumber_name_table(&map);
        Ok(root)
    }

    /// `check_backrefs`.
    pub(super) fn check_backrefs(&mut self, node: NodeId) -> Result<(), i32> {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.check_backrefs(c.car)?;
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Anchor(a) => {
                if anchor_has_body(a.anchor_type) {
                    let b = self.body(node)?;
                    self.check_backrefs(b)?;
                }
            }
            NodeKind::Quant(_) => {
                let b = self.body(node)?;
                self.check_backrefs(b)?;
            }
            NodeKind::Bag(_) => {
                let b = self.body(node)?;
                self.check_backrefs(b)?;
                if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                    if let Some(then) = then {
                        self.check_backrefs(then)?;
                    }
                    if let Some(els) = els {
                        self.check_backrefs(els)?;
                    }
                }
            }
            NodeKind::BackRef(_) => {
                for i in 0..self.env.tree[node].backref().backs.len() {
                    let back = self.env.tree[node].backref().backs[i];
                    if back > self.env.num_mem {
                        return Err(ONIGERR_INVALID_BACKREF);
                    }
                    let mem = self.mem_node(back)?;
                    self.env.tree[mem].status |= ND_ST_BACKREF;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `set_empty_repeat_node_trav`. Returns whether any backref'd capture group was found inside
    /// a may-be-empty repeat (otherwise `set_parent_node_trav` and `set_empty_status_check_trav`
    /// have nothing to do).
    pub(super) fn set_empty_repeat_node_trav(
        &mut self,
        node: NodeId,
        mut empty: Option<NodeId>,
    ) -> bool {
        let mut found = false;
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        found |= self.set_empty_repeat_node_trav(c.car, empty);
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Anchor(a) => {
                let (anchor_type, body) = (a.anchor_type, a.body);
                if let (true, Some(body)) = (anchor_has_body(anchor_type), body) {
                    if anchor_type == ANCR_PREC_READ || anchor_type == ANCR_LOOK_BEHIND {
                        empty = None;
                    }
                    found |= self.set_empty_repeat_node_trav(body, empty);
                }
            }
            NodeKind::Quant(q) => {
                if q.emptiness != BodyEmptyType::IsNotEmpty {
                    empty = Some(node);
                }
                if let Some(body) = q.body {
                    found |= self.set_empty_repeat_node_trav(body, empty);
                }
            }
            NodeKind::Bag(b) => {
                if let Some(body) = b.body {
                    found |= self.set_empty_repeat_node_trav(body, empty);
                }
                if let Some(regnum) = memory_regnum(&self.env.tree[node]) {
                    if self.env.tree[node].has_status(ND_ST_BACKREF) && empty.is_some() {
                        if let Some(m) = self.env.mem_env.get_mut(regnum as usize) {
                            m.empty_repeat_node = empty;
                            found = true;
                        }
                    }
                } else if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                    if let Some(then) = then {
                        found |= self.set_empty_repeat_node_trav(then, empty);
                    }
                    if let Some(els) = els {
                        found |= self.set_empty_repeat_node_trav(els, empty);
                    }
                }
            }
            _ => {}
        }
        found
    }

    /// `is_ancestor_node`.
    fn is_ancestor_node(&self, node: NodeId, mut me: NodeId) -> bool {
        while let Some(parent) = self.env.tree[me].parent {
            if parent == node {
                return true;
            }
            me = parent;
        }
        false
    }

    /// `set_empty_status_check_trav`.
    pub(super) fn set_empty_status_check_trav(&mut self, node: NodeId) {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.set_empty_status_check_trav(c.car);
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Anchor(a) => {
                if let (true, Some(body)) = (anchor_has_body(a.anchor_type), a.body) {
                    self.set_empty_status_check_trav(body);
                }
            }
            NodeKind::Quant(q) => {
                if let Some(body) = q.body {
                    self.set_empty_status_check_trav(body);
                }
            }
            NodeKind::Bag(b) => {
                if let Some(body) = b.body {
                    self.set_empty_status_check_trav(body);
                }
                if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                    if let Some(then) = then {
                        self.set_empty_status_check_trav(then);
                    }
                    if let Some(els) = els {
                        self.set_empty_status_check_trav(els);
                    }
                }
            }
            NodeKind::BackRef(_) => self.set_empty_status_check_backref(node),
            _ => {}
        }
    }

    fn set_empty_status_check_backref(&mut self, node: NodeId) {
        for i in 0..self.env.tree[node].backref().backs.len() {
            let back = self.env.tree[node].backref().backs[i];
            let Some(mem) = self.env.mem_env.get(back as usize).copied() else {
                continue;
            };
            let Some(ernode) = mem.empty_repeat_node else {
                continue;
            };
            if !self.is_ancestor_node(ernode, node) {
                let q = self.env.tree[ernode].quant_mut();
                mem_status_limit_on(&mut q.empty_status_mem, back);
                self.env.tree[ernode].status |= ND_ST_EMPTY_STATUS_CHECK;
                if let Some(m) = mem.mem_node {
                    self.env.tree[m].status |= ND_ST_EMPTY_STATUS_CHECK;
                }
            }
        }
    }

    /// `set_parent_node_trav`. Only the head of a list or alt gets a parent, as in C.
    pub(super) fn set_parent_node_trav(&mut self, node: NodeId, parent: Option<NodeId>) {
        self.env.tree[node].parent = parent;

        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    self.set_parent_node_trav(c.car, Some(n));
                    next = c.cdr;
                }
            }
            NodeKind::Anchor(a) => {
                if let (true, Some(body)) = (anchor_has_body(a.anchor_type), a.body) {
                    self.set_parent_node_trav(body, Some(node));
                }
            }
            NodeKind::Quant(q) => {
                if let Some(body) = q.body {
                    self.set_parent_node_trav(body, Some(node));
                }
            }
            NodeKind::Bag(b) => {
                if let Some(body) = b.body {
                    self.set_parent_node_trav(body, Some(node));
                }
                if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                    if let Some(then) = then {
                        self.set_parent_node_trav(then, Some(node));
                    }
                    if let Some(els) = els {
                        self.set_parent_node_trav(els, Some(node));
                    }
                }
            }
            _ => {}
        }
    }

    /// `infinite_recursive_call_check`.
    fn infinite_recursive_call_check(&mut self, node: NodeId, mut head: bool) -> i32 {
        let mut r = 0;
        match &self.env.tree[node].kind {
            NodeKind::List(_) => {
                let mut next = Some(node);
                while let Some(x) = next {
                    let c = self.env.tree[x].cons();
                    let ret = self.infinite_recursive_call_check(c.car, head);
                    if ret < 0 || ret & RECURSION_INFINITE != 0 {
                        return ret;
                    }
                    r |= ret;
                    if head && self.node_min_byte_len(c.car) != 0 {
                        head = false;
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Alt(_) => {
                let mut must = RECURSION_MUST;
                let mut next = Some(node);
                while let Some(x) = next {
                    let c = self.env.tree[x].cons();
                    let ret = self.infinite_recursive_call_check(c.car, head);
                    if ret < 0 || ret & RECURSION_INFINITE != 0 {
                        return ret;
                    }
                    r |= ret & RECURSION_EXIST;
                    must &= ret;
                    next = c.cdr;
                }
                r |= must;
            }
            NodeKind::Quant(q) => {
                let (lower, upper, body) = (q.lower, q.upper, q.body);
                if upper != 0 {
                    if let Some(body) = body {
                        r = self.infinite_recursive_call_check(body, head);
                        if r < 0 {
                            return r;
                        }
                        if r & RECURSION_MUST != 0 && lower == 0 {
                            r &= !RECURSION_MUST;
                        }
                    }
                }
            }
            NodeKind::Anchor(a) => {
                if let (true, Some(body)) = (anchor_has_body(a.anchor_type), a.body) {
                    r = self.infinite_recursive_call_check(body, head);
                }
            }
            NodeKind::Call(c) => {
                if let Some(body) = c.body {
                    r = self.infinite_recursive_call_check(body, head);
                }
            }
            NodeKind::Bag(_) => return self.infinite_recursive_call_check_bag(node, head),
            _ => {}
        }
        r
    }

    fn infinite_recursive_call_check_bag(&mut self, node: NodeId, head: bool) -> i32 {
        let Some(body) = self.env.tree[node].body() else {
            return 0;
        };
        let mut r = 0;
        let n = &self.env.tree[node];
        if memory_regnum(n).is_some() {
            if n.has_status(ND_ST_MARK2) {
                return 0;
            } else if n.has_status(ND_ST_MARK1) {
                return if head {
                    RECURSION_EXIST | RECURSION_MUST | RECURSION_INFINITE
                } else {
                    RECURSION_EXIST | RECURSION_MUST
                };
            }
            self.env.tree[node].status |= ND_ST_MARK2;
            r = self.infinite_recursive_call_check(body, head);
            self.env.tree[node].status &= !ND_ST_MARK2;
        } else if let Some((then, els)) = if_else_parts(n) {
            let ret = self.infinite_recursive_call_check(body, head);
            if ret < 0 || ret & RECURSION_INFINITE != 0 {
                return ret;
            }
            r |= ret;
            if let Some(then) = then {
                let min = if head {
                    self.node_min_byte_len(body)
                } else {
                    0
                };
                let ret = self.infinite_recursive_call_check(then, min == 0 && head);
                if ret < 0 || ret & RECURSION_INFINITE != 0 {
                    return ret;
                }
                r |= ret;
            }
            if let Some(els) = els {
                let eret = self.infinite_recursive_call_check(els, head);
                if eret < 0 || eret & RECURSION_INFINITE != 0 {
                    return eret;
                }
                r |= eret & RECURSION_EXIST;
                if eret & RECURSION_MUST == 0 {
                    r &= !RECURSION_MUST;
                }
            } else {
                r &= !RECURSION_MUST;
            }
        } else {
            r = self.infinite_recursive_call_check(body, head);
        }
        r
    }

    /// `infinite_recursive_call_check_trav`.
    pub(super) fn infinite_recursive_call_check_trav(&mut self, node: NodeId) -> Result<(), i32> {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.infinite_recursive_call_check_trav(c.car)?;
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Anchor(a) => {
                if anchor_has_body(a.anchor_type) {
                    let b = self.body(node)?;
                    self.infinite_recursive_call_check_trav(b)?;
                }
            }
            NodeKind::Quant(_) => {
                let b = self.body(node)?;
                self.infinite_recursive_call_check_trav(b)?;
            }
            NodeKind::Bag(_) => {
                let b = self.body(node)?;
                let n = &self.env.tree[node];
                if memory_regnum(n).is_some() {
                    if n.has_status(ND_ST_RECURSION) && n.has_status(ND_ST_CALLED) {
                        self.env.tree[node].status |= ND_ST_MARK1;
                        let ret = self.infinite_recursive_call_check(b, true);
                        if ret < 0 {
                            return Err(ret);
                        } else if ret & (RECURSION_MUST | RECURSION_INFINITE) != 0 {
                            return Err(ONIGERR_NEVER_ENDING_RECURSION);
                        }
                        self.env.tree[node].status &= !ND_ST_MARK1;
                    }
                } else if let Some((then, els)) = if_else_parts(n) {
                    if let Some(then) = then {
                        self.infinite_recursive_call_check_trav(then)?;
                    }
                    if let Some(els) = els {
                        self.infinite_recursive_call_check_trav(els)?;
                    }
                }
                self.infinite_recursive_call_check_trav(b)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// `recursive_call_check`: non-zero if a marked group is reached.
    fn recursive_call_check(&mut self, node: NodeId) -> i32 {
        let mut r = 0;
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        r |= self.recursive_call_check(c.car);
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Anchor(a) => {
                if let (true, Some(body)) = (anchor_has_body(a.anchor_type), a.body) {
                    r = self.recursive_call_check(body);
                }
            }
            NodeKind::Quant(q) => {
                if let Some(body) = q.body {
                    r = self.recursive_call_check(body);
                }
            }
            NodeKind::Call(c) => {
                if let Some(body) = c.body {
                    r = self.recursive_call_check(body);
                    if r != 0 && self.env.tree[body].has_status(ND_ST_MARK1) {
                        self.env.tree[node].status |= ND_ST_RECURSION;
                    }
                }
            }
            NodeKind::Bag(b) => {
                let Some(body) = b.body else {
                    return 0;
                };
                let n = &self.env.tree[node];
                if memory_regnum(n).is_some() {
                    if n.has_status(ND_ST_MARK2) {
                        return 0;
                    } else if n.has_status(ND_ST_MARK1) {
                        return 1; // recursion
                    }
                    self.env.tree[node].status |= ND_ST_MARK2;
                    r = self.recursive_call_check(body);
                    self.env.tree[node].status &= !ND_ST_MARK2;
                } else if let Some((then, els)) = if_else_parts(n) {
                    if let Some(then) = then {
                        r |= self.recursive_call_check(then);
                    }
                    if let Some(els) = els {
                        r |= self.recursive_call_check(els);
                    }
                    r |= self.recursive_call_check(body);
                } else {
                    r = self.recursive_call_check(body);
                }
            }
            _ => {}
        }
        r
    }

    /// `recursive_call_check_trav`: [`FOUND_CALLED_NODE`] if the subtree has a called group.
    pub(super) fn recursive_call_check_trav(&mut self, node: NodeId, state: i32) -> i32 {
        let mut r = 0;
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if self.recursive_call_check_trav(c.car, state) == FOUND_CALLED_NODE {
                        r = FOUND_CALLED_NODE;
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Quant(q) => {
                let (upper, body) = (q.upper, q.body);
                if let Some(body) = body {
                    r = self.recursive_call_check_trav(body, state);
                    if upper == 0 && r == FOUND_CALLED_NODE {
                        self.env.tree[node].quant_mut().include_referred = 1;
                    }
                }
            }
            NodeKind::Anchor(a) => {
                if let (true, Some(body)) = (anchor_has_body(a.anchor_type), a.body) {
                    r = self.recursive_call_check_trav(body, state);
                }
            }
            NodeKind::Bag(_) => r = self.recursive_call_check_trav_bag(node, state),
            _ => {}
        }
        r
    }

    fn recursive_call_check_trav_bag(&mut self, node: NodeId, state: i32) -> i32 {
        let Some(body) = self.env.tree[node].body() else {
            return 0;
        };
        let mut r = 0;
        if let Some(regnum) = memory_regnum(&self.env.tree[node]) {
            let called = self.env.tree[node].has_status(ND_ST_CALLED);
            if called {
                r = FOUND_CALLED_NODE;
            }
            if (called || state & IN_RECURSION != 0)
                && !self.env.tree[node].has_status(ND_ST_RECURSION)
            {
                self.env.tree[node].status |= ND_ST_MARK1;
                if self.recursive_call_check(body) != 0 {
                    self.env.tree[node].status |= ND_ST_RECURSION;
                    mem_status_on(&mut self.env.backtrack_mem, regnum);
                }
                self.env.tree[node].status &= !ND_ST_MARK1;
            }
        }

        let mut state1 = state;
        if self.env.tree[node].has_status(ND_ST_RECURSION) {
            state1 |= IN_RECURSION;
        }

        if self.recursive_call_check_trav(body, state1) == FOUND_CALLED_NODE {
            r = FOUND_CALLED_NODE;
        }

        if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
            if let Some(then) = then {
                if self.recursive_call_check_trav(then, state1) == FOUND_CALLED_NODE {
                    r = FOUND_CALLED_NODE;
                }
            }
            if let Some(els) = els {
                if self.recursive_call_check_trav(els, state1) == FOUND_CALLED_NODE {
                    r = FOUND_CALLED_NODE;
                }
            }
        }
        r
    }

    /// `onig_scan_env_set_error_string` for a call's name.
    fn set_call_error(&mut self, node: NodeId, code: i32) -> i32 {
        let c = self.env.tree[node].call();
        self.env.error = Some((c.name, c.name_end));
        code
    }

    /// `check_call_reference`.
    fn check_call_reference(&mut self, node: NodeId) -> Result<(), i32> {
        let c = self.env.tree[node].call();
        let (by_number, mut gnum, name, name_end) =
            (c.by_number, c.called_gnum, c.name, c.name_end);

        if by_number {
            if self.env.num_named > 0
                && self
                    .env
                    .syntax
                    .is_behavior(ONIG_SYN_CAPTURE_ONLY_NAMED_GROUP)
                && self.env.options & ONIG_OPTION_CAPTURE_GROUP == 0
            {
                return Err(ONIGERR_NUMBERED_BACKREF_OR_CALL_NOT_ALLOWED);
            }
            if gnum > self.env.num_mem {
                return Err(self.set_call_error(node, ONIGERR_UNDEFINED_GROUP_REFERENCE));
            }
        } else {
            let key = self.env.pattern.get(name..name_end).unwrap_or_default();
            let refs = self.reg.extra.names.onig_name_to_group_numbers(key);
            match refs.map(|r| (r.len(), r.first().copied())) {
                Ok((1, Some(n))) => gnum = n,
                Ok((0, _)) | Err(_) => {
                    return Err(self.set_call_error(node, ONIGERR_UNDEFINED_NAME_REFERENCE));
                }
                Ok(_) => {
                    return Err(self.set_call_error(node, ONIGERR_MULTIPLEX_DEFINITION_NAME_CALL));
                }
            }
            self.env.tree[node].call_mut().called_gnum = gnum;
        }

        let Ok(body) = self.mem_node(gnum) else {
            return Err(self.set_call_error(node, ONIGERR_UNDEFINED_NAME_REFERENCE));
        };
        self.env.tree[node].call_mut().body = Some(body);
        self.env.tree[body].status |= ND_ST_REFERENCED;
        Ok(())
    }

    /// `tune_call`.
    pub(super) fn tune_call(&mut self, node: NodeId, mut state: i32) -> Result<(), i32> {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.tune_call(c.car, state)?;
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Quant(q) => {
                if q.upper == 0 {
                    state |= IN_ZERO_REPEAT;
                }
                let b = self.body(node)?;
                self.tune_call(b, state)?;
            }
            NodeKind::Anchor(a) => {
                if anchor_has_body(a.anchor_type) {
                    let b = self.body(node)?;
                    self.tune_call(b, state)?;
                }
            }
            NodeKind::Bag(_) => {
                let body = self.body(node)?;
                if memory_regnum(&self.env.tree[node]).is_some() {
                    if state & IN_ZERO_REPEAT != 0 {
                        self.env.tree[node].status |= ND_ST_IN_ZERO_REPEAT;
                        if let BagType::Memory { entry_count, .. } =
                            &mut self.env.tree[node].bag_mut().bag
                        {
                            *entry_count -= 1;
                        }
                    }
                    self.tune_call(body, state)?;
                } else {
                    self.tune_call(body, state)?;
                    if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                        if let Some(then) = then {
                            self.tune_call(then, state)?;
                        }
                        if let Some(els) = els {
                            self.tune_call(els, state)?;
                        }
                    }
                }
            }
            NodeKind::Call(_) => {
                if state & IN_ZERO_REPEAT != 0 {
                    self.env.tree[node].status |= ND_ST_IN_ZERO_REPEAT;
                    self.env.tree[node].call_mut().entry_count -= 1;
                }
                self.check_call_reference(node)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// `tune_call2`.
    pub(super) fn tune_call2(&mut self, node: NodeId) {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.tune_call2(c.car);
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Quant(q) => {
                if let (true, Some(body)) = (q.upper != 0, q.body) {
                    self.tune_call2(body);
                }
            }
            NodeKind::Anchor(a) => {
                if let (true, Some(body)) = (anchor_has_body(a.anchor_type), a.body) {
                    self.tune_call2(body);
                }
            }
            NodeKind::Bag(b) => {
                if let (false, Some(body)) =
                    (self.env.tree[node].has_status(ND_ST_IN_ZERO_REPEAT), b.body)
                {
                    self.tune_call2(body);
                }
                if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                    if let Some(then) = then {
                        self.tune_call2(then);
                    }
                    if let Some(els) = els {
                        self.tune_call2(els);
                    }
                }
            }
            NodeKind::Call(_) if !self.env.tree[node].has_status(ND_ST_IN_ZERO_REPEAT) => {
                self.tune_call2_call(node);
            }
            _ => {}
        }
    }

    /// `tune_call2_call`.
    fn tune_call2_call(&mut self, node: NodeId) {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.tune_call2_call(c.car);
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Quant(q) => {
                if let Some(body) = q.body {
                    self.tune_call2_call(body);
                }
            }
            NodeKind::Anchor(a) => {
                if let (true, Some(body)) = (anchor_has_body(a.anchor_type), a.body) {
                    self.tune_call2_call(body);
                }
            }
            NodeKind::Bag(b) => {
                let Some(body) = b.body else {
                    return;
                };
                if memory_regnum(&self.env.tree[node]).is_some() {
                    if !self.env.tree[node].has_status(ND_ST_MARK1) {
                        self.env.tree[node].status |= ND_ST_MARK1;
                        self.tune_call2_call(body);
                        self.env.tree[node].status &= !ND_ST_MARK1;
                    }
                } else {
                    self.tune_call2_call(body);
                    if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
                        if let Some(then) = then {
                            self.tune_call2_call(then);
                        }
                        if let Some(els) = els {
                            self.tune_call2_call(els);
                        }
                    }
                }
            }
            NodeKind::Call(c) => {
                let called = c.body;
                if !self.env.tree[node].has_status(ND_ST_MARK1) {
                    self.env.tree[node].status |= ND_ST_MARK1;
                    if let Some(called) = called {
                        self.env.tree[node].call_mut().entry_count += 1;
                        self.env.tree[called].status |= ND_ST_CALLED;
                        if let BagType::Memory { entry_count, .. } =
                            &mut self.env.tree[called].bag_mut().bag
                        {
                            *entry_count += 1;
                        }
                        self.tune_call2_call(called);
                    }
                    self.env.tree[node].status &= !ND_ST_MARK1;
                }
            }
            _ => {}
        }
    }

    /// `tune_called_state_call`.
    fn tune_called_state_call(&mut self, node: NodeId, mut state: i32) {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                if self.env.tree[node].is_alt() {
                    state |= IN_ALT;
                }
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.tune_called_state_call(c.car, state);
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Quant(q) => {
                let (lower, upper, body) = (q.lower, q.upper, q.body);
                if upper == INFINITE_REPEAT || upper >= 2 {
                    state |= IN_REAL_REPEAT;
                }
                if lower != upper {
                    state |= IN_VAR_REPEAT;
                }
                if state & IN_PEEK != 0 {
                    self.env.tree[node].status |= ND_ST_INPEEK;
                }
                if let Some(body) = body {
                    self.tune_called_state_call(body, state);
                }
            }
            NodeKind::Anchor(a) => {
                let (anchor_type, body) = (a.anchor_type, a.body);
                let Some(body) = body else {
                    return;
                };
                match anchor_type {
                    ANCR_PREC_READ_NOT | ANCR_LOOK_BEHIND_NOT => {
                        self.tune_called_state_call(body, state | IN_NOT | IN_PEEK);
                    }
                    ANCR_PREC_READ | ANCR_LOOK_BEHIND => {
                        self.tune_called_state_call(body, state | IN_PEEK);
                    }
                    _ => {}
                }
            }
            NodeKind::Bag(_) => self.tune_called_state_call_bag(node, state),
            NodeKind::Call(c) => {
                let body = c.body;
                if state & IN_PEEK != 0 {
                    self.env.tree[node].status |= ND_ST_INPEEK;
                }
                if state & IN_REAL_REPEAT != 0 {
                    self.env.tree[node].status |= ND_ST_IN_REAL_REPEAT;
                }
                if let Some(body) = body {
                    self.tune_called_state_call(body, state);
                }
            }
            _ => {}
        }
    }

    fn tune_called_state_call_bag(&mut self, node: NodeId, mut state: i32) {
        let Some(body) = self.env.tree[node].body() else {
            return;
        };
        let marked = self.env.tree[node].has_status(ND_ST_MARK1);
        if let BagType::Memory { called_state, .. } = &mut self.env.tree[node].bag_mut().bag {
            if marked {
                if !*called_state & state != 0 {
                    *called_state |= state;
                    self.tune_called_state_call(body, state);
                }
            } else {
                *called_state |= state;
                self.env.tree[node].status |= ND_ST_MARK1;
                self.tune_called_state_call(body, state);
                self.env.tree[node].status &= !ND_ST_MARK1;
            }
        } else if let Some((then, els)) = if_else_parts(&self.env.tree[node]) {
            state |= IN_ALT;
            self.tune_called_state_call(body, state);
            if let Some(then) = then {
                self.tune_called_state_call(then, state);
            }
            if let Some(els) = els {
                self.tune_called_state_call(els, state);
            }
        } else {
            self.tune_called_state_call(body, state);
        }
    }

    /// `tune_called_state`.
    pub(super) fn tune_called_state(&mut self, node: NodeId, mut state: i32) {
        match &self.env.tree[node].kind {
            NodeKind::List(_) | NodeKind::Alt(_) => {
                if self.env.tree[node].is_alt() {
                    state |= IN_ALT;
                }
                let mut next = Some(node);
                while let Some(n) = next {
                    let c = self.env.tree[n].cons();
                    if !self.env.tree[c.car].is_plain() {
                        self.tune_called_state(c.car, state);
                    }
                    next = c.cdr;
                }
            }
            NodeKind::Call(_) => {
                if state & IN_PEEK != 0 {
                    self.env.tree[node].status |= ND_ST_INPEEK;
                }
                if state & IN_REAL_REPEAT != 0 {
                    self.env.tree[node].status |= ND_ST_IN_REAL_REPEAT;
                }
                self.tune_called_state_call(node, state);
            }
            NodeKind::Bag(_) => self.tune_called_state_bag(node, state),
            NodeKind::Quant(q) => {
                let (lower, upper, body) = (q.lower, q.upper, q.body);
                if upper == INFINITE_REPEAT || upper >= 2 {
                    state |= IN_REAL_REPEAT;
                }
                if lower != upper {
                    state |= IN_VAR_REPEAT;
                }
                if state & IN_PEEK != 0 {
                    self.env.tree[node].status |= ND_ST_INPEEK;
                }
                if let Some(body) = body {
                    self.tune_called_state(body, state);
                }
            }
            NodeKind::Anchor(a) => {
                let (anchor_type, body) = (a.anchor_type, a.body);
                let Some(body) = body else {
                    return;
                };
                match anchor_type {
                    ANCR_PREC_READ_NOT | ANCR_LOOK_BEHIND_NOT => {
                        self.tune_called_state(body, state | IN_NOT | IN_PEEK);
                    }
                    ANCR_PREC_READ | ANCR_LOOK_BEHIND => {
                        self.tune_called_state(body, state | IN_PEEK);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn tune_called_state_bag(&mut self, node: NodeId, mut state: i32) {
        let Some(body) = self.env.tree[node].body() else {
            return;
        };
        match &mut self.env.tree[node].bag_mut().bag {
            BagType::Memory {
                entry_count,
                called_state,
                ..
            } => {
                if *entry_count > 1 {
                    state |= IN_MULTI_ENTRY;
                }
                *called_state |= state;
                self.tune_called_state(body, state);
            }
            BagType::Option { .. } | BagType::StopBacktrack => self.tune_called_state(body, state),
            BagType::IfElse { then, els } => {
                let (then, els) = (*then, *els);
                state |= IN_ALT;
                self.tune_called_state(body, state);
                if let Some(then) = then {
                    self.tune_called_state(then, state);
                }
                if let Some(els) = els {
                    self.tune_called_state(els, state);
                }
            }
        }
    }
}
