//! Deterministic Virtual-DOM renderer & keyed differ emitting flat binary
//! `PatchOp` commands. WASM never touches the browser DOM directly.

use crate::{
    ir_bin::{
        EventBinding, EventInput, EventPayload, Expr, FieldBinding, Node, POLICY_ACTIVATION,
        POLICY_INPUT_BINDING, POLICY_PREVENT_DEFAULT, POLICY_SUBMIT, POLICY_TEXTKEYDOWN, PatchOp,
        PropValue,
    },
    value::{FlatMap, FlatSet, IndexedMap, IndexedSet, Value, push_u64},
    vm::{EvalBudget, Vm, event_value},
};
use std::sync::Arc;

pub const FIRST_VDOM_NODE_ID: u32 = 1024;
pub const MAX_VDOM_NODES: usize = 65_536;
pub const MAX_OBSERVE_PASSES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PropKey {
    Value,
    Checked,
    Disabled,
    Hidden,
    Inert,
    ReadOnly,
    Required,
    Open,
}

#[derive(Clone, Debug)]
pub enum ListenerKind {
    Action {
        actor_idx: usize,
        binding: Box<EventBinding>,
        locals: Arc<[(String, Value)]>,
        scope_tag: String,
        is_textkeydown: bool,
    },
    FieldBind {
        actor_idx: usize,
        scope: Option<u32>,
        property: String,
        path: Vec<String>,
        locals: Arc<[(String, Value)]>,
    },
}

#[derive(Clone, Debug)]
pub struct DragEndpoint {
    pub actor_idx: usize,
    pub interaction: String,
    pub key: String,
    pub value: Value,
    pub disabled: bool,
}

#[derive(Clone, Debug)]
struct PendingListener {
    event_name: String,
    policy_flags: u8,
    kind: ListenerKind,
}

#[derive(Clone, Debug)]
struct PendingDrag {
    source: Option<DragEndpoint>,
    target: Option<DragEndpoint>,
}

#[derive(Clone, Debug)]
struct PendingObserve {
    actor_idx: usize,
    action: String,
    args: Vec<Value>,
    snapshot: String,
}

#[derive(Clone, Debug)]
struct PendingHost {
    operation: String,
    arg_json: String,
    event: ListenerKind,
}

#[derive(Clone, Debug)]
struct DesiredElement {
    tag: String,
    is_svg: bool,
    attrs: FlatMap<String, String>,
    props: FlatMap<PropKey, PropValue>,
    listeners: Vec<PendingListener>,
    dialog_open: Option<bool>,
    popover_open: Option<bool>,
    focus_on_mount: bool,
    observe: Option<PendingObserve>,
    host: Option<PendingHost>,
    drag: Option<PendingDrag>,
    children: Vec<DesiredNode>,
}

/// Pure desired VDOM tree evaluated from an actor's `ir::Node` tree.
#[derive(Clone, Debug)]
enum DesiredNode {
    Text {
        text: String,
    },
    Element(Box<DesiredElement>),
    If {
        taken: bool,
        children: Vec<DesiredNode>,
    },
    Each {
        rows: Vec<(String, Vec<DesiredNode>)>,
    },
    Group {
        children: Vec<DesiredNode>,
    },
}

/// Mounted VDOM tree with allocated DOM `node_id`s and `listener_id`s.
#[derive(Clone, Debug)]
enum LiveNode {
    Text {
        node_id: u32,
        text: String,
    },
    Element {
        node_id: u32,
        tag: String,
        is_svg: bool,
        attrs: FlatMap<String, String>,
        props: FlatMap<PropKey, PropValue>,
        listeners: FlatMap<String, (u32, u8)>,
        dialog_open: Option<bool>,
        popover_open: Option<bool>,
        observe_snapshot: Option<String>,
        host: Option<(String, u32, String)>,
        children: Vec<LiveNode>,
    },
    If {
        taken: bool,
        children: Vec<LiveNode>,
    },
    Each {
        rows: Vec<(String, Vec<LiveNode>)>,
    },
    Group {
        children: Vec<LiveNode>,
    },
}

impl LiveNode {
    fn first_dom_id(&self) -> Option<u32> {
        match self {
            Self::Text { node_id, .. } | Self::Element { node_id, .. } => Some(*node_id),
            Self::If { children, .. } | Self::Group { children } => first_dom_id_slice(children),
            Self::Each { rows } => rows.iter().find_map(|(_, nodes)| first_dom_id_slice(nodes)),
        }
    }

    fn collect_top_dom_ids(&self, out: &mut Vec<u32>) {
        match self {
            Self::Text { node_id, .. } | Self::Element { node_id, .. } => out.push(*node_id),
            Self::If { children, .. } | Self::Group { children } => {
                for c in children {
                    c.collect_top_dom_ids(out);
                }
            }
            Self::Each { rows } => {
                for (_, nodes) in rows {
                    for c in nodes {
                        c.collect_top_dom_ids(out);
                    }
                }
            }
        }
    }
}

fn first_dom_id_slice(nodes: &[LiveNode]) -> Option<u32> {
    nodes.iter().find_map(LiveNode::first_dom_id)
}

pub struct VdomEngine {
    actor_trees: Vec<Vec<LiveNode>>,
    next_node_id: u32,
    next_listener_id: u32,
    pub live_node_count: u32,
    pub renders_total: u32,
    pub listeners: IndexedMap<u32, ListenerKind>,
    pub drag_sources: IndexedMap<u32, DragEndpoint>,
    pub drag_targets: IndexedMap<u32, DragEndpoint>,
    pending_observations: Vec<(usize, String, Vec<Value>)>,
}

impl VdomEngine {
    pub fn new(actor_count: usize) -> Self {
        Self {
            actor_trees: vec![Vec::new(); actor_count],
            next_node_id: FIRST_VDOM_NODE_ID,
            next_listener_id: 1,
            live_node_count: 0,
            renders_total: 0,
            listeners: IndexedMap::new(),
            drag_sources: IndexedMap::new(),
            drag_targets: IndexedMap::new(),
            pending_observations: Vec::new(),
        }
    }

    fn alloc_node_id(&mut self) -> u32 {
        let id = self.next_node_id;
        self.next_node_id = self.next_node_id.wrapping_add(1).max(FIRST_VDOM_NODE_ID);
        self.live_node_count = self.live_node_count.saturating_add(1);
        id
    }

    fn alloc_listener_id(&mut self) -> u32 {
        let id = self.next_listener_id;
        self.next_listener_id = self.next_listener_id.wrapping_add(1).max(1);
        id
    }

    pub fn mount_all(&mut self, vm: &mut Vm) -> Vec<PatchOp> {
        let mut patches = Vec::new();
        for actor_idx in 0..vm.actors.len() {
            let root_id = (actor_idx as u32) + 1;
            let actor_name = vm.program.actors[actor_idx].name.clone();
            patches.push(PatchOp::MountRoot {
                root_id,
                actor_idx: actor_idx as u32,
                actor_name,
            });
            self.render_actor(vm, actor_idx, &mut patches);
        }
        self.drain_observations(vm, &mut patches);
        patches
    }

    pub fn render_dirty(&mut self, vm: &mut Vm) -> Vec<PatchOp> {
        let mut patches = Vec::new();
        for _ in 0..4 {
            let mut rendered = false;
            for actor_idx in 0..vm.actors.len() {
                if vm.actors[actor_idx].dirty {
                    self.render_actor(vm, actor_idx, &mut patches);
                    rendered = true;
                }
            }
            if !rendered {
                break;
            }
        }
        self.drain_observations(vm, &mut patches);
        patches
    }

    fn drain_observations(&mut self, vm: &mut Vm, patches: &mut Vec<PatchOp>) {
        for _ in 0..MAX_OBSERVE_PASSES {
            if self.pending_observations.is_empty() {
                break;
            }
            let queued = std::mem::take(&mut self.pending_observations);
            for (actor_idx, action, args) in queued {
                vm.dispatch_action(actor_idx, &action, args);
            }
            vm.flush_all_resources();
            let mut any_rendered = false;
            for actor_idx in 0..vm.actors.len() {
                if vm.actors[actor_idx].dirty {
                    self.render_actor(vm, actor_idx, patches);
                    any_rendered = true;
                }
            }
            if !any_rendered {
                break;
            }
        }
        self.pending_observations.clear();
    }

    fn render_actor(&mut self, vm: &mut Vm, actor_idx: usize, patches: &mut Vec<PatchOp>) {
        self.renders_total = self.renders_total.saturating_add(1);
        vm.actors[actor_idx].dirty = false;

        let program = Arc::clone(&vm.program);
        let view_nodes = &program.actors[actor_idx].view;
        let (mut derived_cache, mut derived_visiting) = vm.take_derived_cache(actor_idx);
        let mut budget = EvalBudget::default();
        let mut live_scopes = IndexedSet::new();
        let mut ref_aliases = IndexedMap::new();
        let mut locals = vec![("$path".to_owned(), Value::Text(String::new()))];
        let mut locals_snap: Option<Arc<[(String, Value)]>> = None;

        let mut desired = eval_nodes(
            vm,
            actor_idx,
            view_nodes,
            &mut locals,
            &mut locals_snap,
            "",
            false,
            false,
            &mut derived_cache,
            &mut derived_visiting,
            &mut budget,
            &mut live_scopes,
            &mut ref_aliases,
        );
        vm.restore_derived_cache(actor_idx, derived_cache, derived_visiting);
        vm.actors[actor_idx].derived_evals_total = vm.actors[actor_idx]
            .derived_evals_total
            .saturating_add(budget.derived_evals);
        vm.prune_dead_scopes(actor_idx, &live_scopes);
        if !ref_aliases.is_empty() {
            apply_ref_aliases(&mut desired, &ref_aliases);
        }
        vm.actors[actor_idx].ref_aliases = ref_aliases;

        let root_id = (actor_idx as u32) + 1;
        let old_tree = std::mem::take(&mut self.actor_trees[actor_idx]);
        let new_tree = self.diff_children(root_id, old_tree, desired, 0, patches);
        self.actor_trees[actor_idx] = new_tree;
    }

    pub fn dispatch_event(
        &mut self,
        vm: &mut Vm,
        input: EventInput,
    ) -> Result<(u8, Vec<PatchOp>), i32> {
        let mut policy_flags = 0u8;
        match input {
            EventInput::DomEvent {
                listener_id,
                payload,
            } => {
                let Some(listener) = self.listeners.get(&listener_id).cloned() else {
                    // Stale listener from a concurrently removed node: safe no-op.
                    return Ok((0, Vec::new()));
                };
                match listener {
                    ListenerKind::FieldBind {
                        actor_idx,
                        scope,
                        property,
                        path,
                        locals,
                    } => {
                        let new_val = match (&payload, property.as_str()) {
                            (EventPayload::Input { value, .. }, "value" | "selected") => {
                                Value::Text(value.clone())
                            }
                            (EventPayload::Input { checked, .. }, "checked") => {
                                Value::Bool(*checked)
                            }
                            _ => event_value(&payload, false, vm.program.value_profile),
                        };
                        vm.assign_state_path(actor_idx, scope, &locals, &path, new_val);
                        vm.flush_all_resources();
                    }
                    ListenerKind::Action {
                        actor_idx,
                        binding,
                        locals,
                        scope_tag,
                        is_textkeydown,
                    } => {
                        if let Some((op_name, arg_expr)) = &binding.activation {
                            vm.start_activation_effect(
                                actor_idx,
                                op_name,
                                arg_expr,
                                &binding.action,
                                &binding.arguments,
                                &locals,
                                &scope_tag,
                            );
                        } else {
                            let composing = matches!(
                                &payload,
                                EventPayload::Key {
                                    composing: true,
                                    ..
                                }
                            );
                            let interaction =
                                event_value(&payload, is_textkeydown, vm.program.value_profile);
                            if let Some(policy) = &binding.policy {
                                policy_flags = vm.eval_event_policy(
                                    actor_idx,
                                    policy,
                                    &locals,
                                    &interaction,
                                    &scope_tag,
                                    composing,
                                );
                            }
                            let mut evaluated = Vec::with_capacity(binding.arguments.len());
                            for arg_expr in &binding.arguments {
                                let val = vm
                                    .eval_expr_fresh(
                                        actor_idx,
                                        arg_expr,
                                        &locals,
                                        Some(&interaction),
                                        &scope_tag,
                                    )
                                    .unwrap_or(Value::Null);
                                evaluated.push(val);
                            }
                            vm.dispatch_action_in_scope(
                                actor_idx,
                                &binding.action,
                                evaluated,
                                (!scope_tag.is_empty()).then_some(scope_tag.as_str()),
                            );
                            vm.flush_all_resources();
                        }
                    }
                }
            }
            EventInput::DragDrop {
                source_node_id,
                target_node_id,
            } => {
                let (Some(src), Some(dst)) = (
                    self.drag_sources.get(&source_node_id).cloned(),
                    self.drag_targets.get(&target_node_id).cloned(),
                ) else {
                    return Ok((0, Vec::new()));
                };
                if src.disabled
                    || dst.disabled
                    || src.actor_idx != dst.actor_idx
                    || src.interaction != dst.interaction
                {
                    return Ok((0, Vec::new()));
                }
                vm.dispatch_drag_drop(src.actor_idx, &src.interaction, src.value, dst.value);
            }
        }
        Ok((policy_flags, self.render_dirty(vm)))
    }

    fn mount_node(
        &mut self,
        parent_id: u32,
        desired: DesiredNode,
        before_id: u32,
        patches: &mut Vec<PatchOp>,
    ) -> LiveNode {
        match desired {
            DesiredNode::Text { text } => {
                let node_id = self.alloc_node_id();
                patches.push(PatchOp::CreateText {
                    node_id,
                    text: text.clone(),
                });
                patches.push(PatchOp::InsertChild {
                    parent_id,
                    child_id: node_id,
                    before_id,
                });
                LiveNode::Text { node_id, text }
            }
            DesiredNode::Element(el) => {
                let DesiredElement {
                    tag,
                    is_svg,
                    attrs,
                    props,
                    listeners,
                    dialog_open,
                    popover_open,
                    focus_on_mount,
                    observe,
                    host,
                    drag,
                    children,
                } = *el;
                let node_id = self.alloc_node_id();
                patches.push(PatchOp::CreateElement {
                    node_id,
                    tag: tag.clone(),
                    is_svg,
                });
                for (name, value) in &attrs {
                    patches.push(PatchOp::SetAttr {
                        node_id,
                        name: name.clone(),
                        value: value.clone(),
                    });
                }
                for prop in props.values() {
                    patches.push(PatchOp::SetProp {
                        node_id,
                        prop: prop.clone(),
                    });
                }
                let mut live_listeners = FlatMap::new();
                for pl in listeners {
                    let lid = self.alloc_listener_id();
                    self.listeners.insert(lid, pl.kind);
                    patches.push(PatchOp::SetEventListener {
                        node_id,
                        event_name: pl.event_name.clone(),
                        listener_id: lid,
                        policy_flags: pl.policy_flags,
                    });
                    live_listeners.insert(pl.event_name, (lid, pl.policy_flags));
                }
                if let Some(d) = drag {
                    if let Some(src) = d.source {
                        self.drag_sources.insert(node_id, src);
                    }
                    if let Some(tgt) = d.target {
                        self.drag_targets.insert(node_id, tgt);
                    }
                }
                let live_children = self.mount_children(node_id, children, 0, patches);
                patches.push(PatchOp::InsertChild {
                    parent_id,
                    child_id: node_id,
                    before_id,
                });
                if let Some(open) = dialog_open {
                    patches.push(PatchOp::SyncDialog {
                        node_id,
                        open,
                        modal: true,
                    });
                }
                if let Some(open) = popover_open {
                    patches.push(PatchOp::SyncPopover { node_id, open });
                }
                if focus_on_mount {
                    patches.push(PatchOp::FocusNode {
                        node_id,
                        prevent_scroll: true,
                    });
                }
                let live_host = if let Some(h) = host {
                    let lid = self.alloc_listener_id();
                    self.listeners.insert(lid, h.event);
                    patches.push(PatchOp::SyncHost {
                        node_id,
                        operation: h.operation.clone(),
                        listener_id: lid,
                        arg_json: h.arg_json.clone(),
                    });
                    Some((h.operation, lid, h.arg_json))
                } else {
                    None
                };
                let observe_snapshot = if let Some(obs) = observe {
                    self.pending_observations
                        .push((obs.actor_idx, obs.action, obs.args));
                    Some(obs.snapshot)
                } else {
                    None
                };
                LiveNode::Element {
                    node_id,
                    tag,
                    is_svg,
                    attrs,
                    props,
                    listeners: live_listeners,
                    dialog_open,
                    popover_open,
                    observe_snapshot,
                    host: live_host,
                    children: live_children,
                }
            }
            DesiredNode::If { taken, children } => {
                let live_children = self.mount_children(parent_id, children, before_id, patches);
                LiveNode::If {
                    taken,
                    children: live_children,
                }
            }
            DesiredNode::Group { children } => {
                let live_children = self.mount_children(parent_id, children, before_id, patches);
                LiveNode::Group {
                    children: live_children,
                }
            }
            DesiredNode::Each { rows } => {
                let mut live_rows = Vec::with_capacity(rows.len());
                for (key, nodes) in rows {
                    let live = self.mount_children(parent_id, nodes, before_id, patches);
                    live_rows.push((key, live));
                }
                LiveNode::Each { rows: live_rows }
            }
        }
    }

    fn mount_children(
        &mut self,
        parent_id: u32,
        desired: Vec<DesiredNode>,
        after_id: u32,
        patches: &mut Vec<PatchOp>,
    ) -> Vec<LiveNode> {
        let mut live_nodes = Vec::with_capacity(desired.len());
        for node in desired {
            let live = self.mount_node(parent_id, node, after_id, patches);
            live_nodes.push(live);
        }
        live_nodes
    }

    fn remove_node(&mut self, node: LiveNode, patches: &mut Vec<PatchOp>) {
        match node {
            LiveNode::Text { node_id, .. } => {
                self.live_node_count = self.live_node_count.saturating_sub(1);
                patches.push(PatchOp::RemoveNode { node_id });
            }
            LiveNode::Element {
                node_id,
                listeners,
                host,
                children,
                ..
            } => {
                // Clean up nested metadata before removing the root element.
                self.cleanup_subtree_metadata(&children);
                for (_, (lid, _)) in listeners {
                    self.listeners.remove(&lid);
                }
                if let Some((_, lid, _)) = host {
                    self.listeners.remove(&lid);
                }
                self.drag_sources.remove(&node_id);
                self.drag_targets.remove(&node_id);
                self.live_node_count = self.live_node_count.saturating_sub(1);
                patches.push(PatchOp::RemoveNode { node_id });
            }
            LiveNode::If { children, .. } | LiveNode::Group { children } => {
                for c in children {
                    self.remove_node(c, patches);
                }
            }
            LiveNode::Each { rows } => {
                for (_, nodes) in rows {
                    for c in nodes {
                        self.remove_node(c, patches);
                    }
                }
            }
        }
    }

    fn cleanup_subtree_metadata(&mut self, nodes: &[LiveNode]) {
        for node in nodes {
            match node {
                LiveNode::Text { .. } => {
                    self.live_node_count = self.live_node_count.saturating_sub(1);
                }
                LiveNode::Element {
                    node_id,
                    listeners,
                    host,
                    children,
                    ..
                } => {
                    self.cleanup_subtree_metadata(children);
                    for (lid, _) in listeners.values() {
                        self.listeners.remove(lid);
                    }
                    if let Some((_, lid, _)) = host {
                        self.listeners.remove(lid);
                    }
                    self.drag_sources.remove(node_id);
                    self.drag_targets.remove(node_id);
                    self.live_node_count = self.live_node_count.saturating_sub(1);
                }
                LiveNode::If { children, .. } | LiveNode::Group { children } => {
                    self.cleanup_subtree_metadata(children);
                }
                LiveNode::Each { rows } => {
                    for (_, row_nodes) in rows {
                        self.cleanup_subtree_metadata(row_nodes);
                    }
                }
            }
        }
    }

    fn diff_children(
        &mut self,
        parent_id: u32,
        old_nodes: Vec<LiveNode>,
        new_nodes: Vec<DesiredNode>,
        after_id: u32,
        patches: &mut Vec<PatchOp>,
    ) -> Vec<LiveNode> {
        let old_len = old_nodes.len();
        let new_len = new_nodes.len();
        let common = old_len.min(new_len);

        let mut old_iter = old_nodes.into_iter();
        let mut old_common: Vec<LiveNode> = old_iter.by_ref().take(common).collect();
        for extra in old_iter {
            self.remove_node(extra, patches);
        }

        let mut new_iter = new_nodes.into_iter();
        let new_common: Vec<DesiredNode> = new_iter.by_ref().take(common).collect();
        let new_tail: Vec<DesiredNode> = new_iter.collect();

        let live_tail = self.mount_children(parent_id, new_tail, after_id, patches);
        let mut anchor = first_dom_id_slice(&live_tail).unwrap_or(after_id);

        let mut rev_head = Vec::with_capacity(common);
        for new_node in new_common.into_iter().rev() {
            let old_node = old_common.pop().expect("common len matches");
            let live = self.diff_node(parent_id, old_node, new_node, anchor, patches);
            if let Some(first) = live.first_dom_id() {
                anchor = first;
            }
            rev_head.push(live);
        }
        rev_head.reverse();
        rev_head.extend(live_tail);
        rev_head
    }

    fn diff_node(
        &mut self,
        parent_id: u32,
        old: LiveNode,
        new: DesiredNode,
        after_id: u32,
        patches: &mut Vec<PatchOp>,
    ) -> LiveNode {
        match (old, new) {
            (
                LiveNode::Text {
                    node_id,
                    text: old_text,
                },
                DesiredNode::Text { text: new_text },
            ) => {
                if old_text != new_text {
                    patches.push(PatchOp::SetText {
                        node_id,
                        text: new_text.clone(),
                    });
                }
                LiveNode::Text {
                    node_id,
                    text: new_text,
                }
            }
            (
                LiveNode::Element {
                    node_id,
                    tag: old_tag,
                    is_svg: old_svg,
                    attrs: old_attrs,
                    props: old_props,
                    listeners: mut old_listeners,
                    dialog_open: old_dialog,
                    popover_open: old_popover,
                    observe_snapshot: old_observe,
                    host: old_host,
                    children: old_children,
                },
                DesiredNode::Element(el),
            ) if old_tag == el.tag && old_svg == el.is_svg => {
                let DesiredElement {
                    tag: new_tag,
                    is_svg: new_svg,
                    attrs: new_attrs,
                    props: new_props,
                    listeners: new_listeners,
                    dialog_open: new_dialog,
                    popover_open: new_popover,
                    focus_on_mount: _,
                    observe: new_observe,
                    host: new_host,
                    drag: new_drag,
                    children: new_children,
                } = *el;
                // Diff attributes.
                for k in old_attrs.keys() {
                    if !new_attrs.contains_key(k) {
                        patches.push(PatchOp::RemoveAttr {
                            node_id,
                            name: k.clone(),
                        });
                    }
                }
                for (k, v) in &new_attrs {
                    if old_attrs.get(k) != Some(v) {
                        patches.push(PatchOp::SetAttr {
                            node_id,
                            name: k.clone(),
                            value: v.clone(),
                        });
                    }
                }

                // Diff props.
                for (k, v) in &new_props {
                    if old_props.get(k) != Some(v) {
                        patches.push(PatchOp::SetProp {
                            node_id,
                            prop: v.clone(),
                        });
                    }
                }
                // Reset removed boolean props to false.
                for k in old_props.keys() {
                    if !new_props.contains_key(k) {
                        let reset = match k {
                            PropKey::Value => PropValue::Value(String::new()),
                            PropKey::Checked => PropValue::Checked(false),
                            PropKey::Disabled => PropValue::Disabled(false),
                            PropKey::Hidden => PropValue::Hidden(false),
                            PropKey::Inert => PropValue::Inert(false),
                            PropKey::ReadOnly => PropValue::ReadOnly(false),
                            PropKey::Required => PropValue::Required(false),
                            PropKey::Open => PropValue::Open(false),
                        };
                        patches.push(PatchOp::SetProp {
                            node_id,
                            prop: reset,
                        });
                    }
                }

                // Diff listeners in-place (keeps existing listener_id & avoids DOM churn!).
                let mut live_listeners = FlatMap::new();
                for pl in new_listeners {
                    if let Some((lid, old_flags)) = old_listeners.remove(pl.event_name.as_str()) {
                        self.listeners.insert(lid, pl.kind);
                        if old_flags != pl.policy_flags {
                            patches.push(PatchOp::SetEventListener {
                                node_id,
                                event_name: pl.event_name.clone(),
                                listener_id: lid,
                                policy_flags: pl.policy_flags,
                            });
                        }
                        live_listeners.insert(pl.event_name, (lid, pl.policy_flags));
                    } else {
                        let lid = self.alloc_listener_id();
                        self.listeners.insert(lid, pl.kind);
                        patches.push(PatchOp::SetEventListener {
                            node_id,
                            event_name: pl.event_name.clone(),
                            listener_id: lid,
                            policy_flags: pl.policy_flags,
                        });
                        live_listeners.insert(pl.event_name, (lid, pl.policy_flags));
                    }
                }
                for (removed_ev, (lid, _)) in old_listeners {
                    self.listeners.remove(&lid);
                    patches.push(PatchOp::SetEventListener {
                        node_id,
                        event_name: removed_ev,
                        listener_id: 0,
                        policy_flags: 0,
                    });
                }

                // Update drag endpoints in WASM memory (supports source, target, or both).
                self.drag_sources.remove(&node_id);
                self.drag_targets.remove(&node_id);
                if let Some(d) = new_drag {
                    if let Some(src) = d.source {
                        self.drag_sources.insert(node_id, src);
                    }
                    if let Some(tgt) = d.target {
                        self.drag_targets.insert(node_id, tgt);
                    }
                }

                // Diff children inside this element.
                let live_children =
                    self.diff_children(node_id, old_children, new_children, 0, patches);

                if new_dialog != old_dialog
                    && let Some(open) = new_dialog
                {
                    patches.push(PatchOp::SyncDialog {
                        node_id,
                        open,
                        modal: true,
                    });
                }
                if new_popover != old_popover
                    && let Some(open) = new_popover
                {
                    patches.push(PatchOp::SyncPopover { node_id, open });
                }

                let live_host = match (old_host, new_host) {
                    (Some((old_op, lid, old_json)), Some(nh)) => {
                        self.listeners.insert(lid, nh.event);
                        if old_op != nh.operation || old_json != nh.arg_json {
                            patches.push(PatchOp::SyncHost {
                                node_id,
                                operation: nh.operation.clone(),
                                listener_id: lid,
                                arg_json: nh.arg_json.clone(),
                            });
                        }
                        Some((nh.operation, lid, nh.arg_json))
                    }
                    (None, Some(nh)) => {
                        let lid = self.alloc_listener_id();
                        self.listeners.insert(lid, nh.event);
                        patches.push(PatchOp::SyncHost {
                            node_id,
                            operation: nh.operation.clone(),
                            listener_id: lid,
                            arg_json: nh.arg_json.clone(),
                        });
                        Some((nh.operation, lid, nh.arg_json))
                    }
                    (Some((_, lid, _)), None) => {
                        self.listeners.remove(&lid);
                        None
                    }
                    (None, None) => None,
                };

                let observe_snapshot = if let Some(obs) = new_observe {
                    if old_observe.as_deref() != Some(obs.snapshot.as_str()) {
                        self.pending_observations
                            .push((obs.actor_idx, obs.action, obs.args));
                    }
                    Some(obs.snapshot)
                } else {
                    None
                };

                LiveNode::Element {
                    node_id,
                    tag: new_tag,
                    is_svg: new_svg,
                    attrs: new_attrs,
                    props: new_props,
                    listeners: live_listeners,
                    dialog_open: new_dialog,
                    popover_open: new_popover,
                    observe_snapshot,
                    host: live_host,
                    children: live_children,
                }
            }
            (
                LiveNode::If {
                    taken: old_taken,
                    children: old_children,
                },
                DesiredNode::If {
                    taken: new_taken,
                    children: new_children,
                },
            ) => {
                let live_children = if old_taken == new_taken {
                    self.diff_children(parent_id, old_children, new_children, after_id, patches)
                } else {
                    for c in old_children {
                        self.remove_node(c, patches);
                    }
                    self.mount_children(parent_id, new_children, after_id, patches)
                };
                LiveNode::If {
                    taken: new_taken,
                    children: live_children,
                }
            }
            (
                LiveNode::Group {
                    children: old_children,
                },
                DesiredNode::Group {
                    children: new_children,
                },
            ) => {
                let live_children =
                    self.diff_children(parent_id, old_children, new_children, after_id, patches);
                LiveNode::Group {
                    children: live_children,
                }
            }
            (LiveNode::Each { rows: old_rows }, DesiredNode::Each { rows: new_rows }) => {
                // Keyed list diff (O(n log n) via FlatSet/FlatMap::from_unsorted + Option::take)!
                let new_key_set =
                    FlatSet::from_unsorted(new_rows.iter().map(|(k, _)| k.as_str()).collect());
                let mut old_entries = Vec::with_capacity(old_rows.len());
                for (old_idx, (k, nodes)) in old_rows.into_iter().enumerate() {
                    if new_key_set.contains(k.as_str()) {
                        old_entries.push((k, Some((old_idx, nodes))));
                    } else {
                        for c in nodes {
                            self.remove_node(c, patches);
                        }
                    }
                }
                let mut old_map = FlatMap::from_unsorted(old_entries);

                // Walk new_rows right-to-left maintaining exact DOM `anchor` and
                // tracking minimum `old_idx` seen to the right so out-of-order rows
                // are moved in-place via `InsertChild` without recreating DOM nodes.
                let mut rev_live_rows = Vec::with_capacity(new_rows.len());
                let mut anchor = after_id;
                let mut min_old_idx_right = usize::MAX;

                for (key, desired_row) in new_rows.into_iter().rev() {
                    let live_row = if let Some((old_idx, old_row)) =
                        old_map.get_mut(key.as_str()).and_then(Option::take)
                    {
                        let patched =
                            self.diff_children(parent_id, old_row, desired_row, anchor, patches);
                        if old_idx > min_old_idx_right {
                            // Row moved relative to its right neighbor: relocate top-level DOM nodes!
                            let mut dom_ids = Vec::new();
                            for n in &patched {
                                n.collect_top_dom_ids(&mut dom_ids);
                            }
                            for dom_id in dom_ids {
                                patches.push(PatchOp::InsertChild {
                                    parent_id,
                                    child_id: dom_id,
                                    before_id: anchor,
                                });
                            }
                        } else {
                            min_old_idx_right = old_idx;
                        }
                        patched
                    } else {
                        self.mount_children(parent_id, desired_row, anchor, patches)
                    };
                    if let Some(first) = first_dom_id_slice(&live_row) {
                        anchor = first;
                    }
                    rev_live_rows.push((key, live_row));
                }
                rev_live_rows.reverse();
                LiveNode::Each {
                    rows: rev_live_rows,
                }
            }
            (old_other, new_other) => {
                self.remove_node(old_other, patches);
                self.mount_node(parent_id, new_other, after_id, patches)
            }
        }
    }
}

fn snapshot_locals(
    locals: &[(String, Value)],
    cache: &mut Option<Arc<[(String, Value)]>>,
) -> Arc<[(String, Value)]> {
    Arc::clone(cache.get_or_insert_with(|| Arc::from(locals)))
}

#[allow(clippy::too_many_arguments)]
fn eval_nodes(
    vm: &mut Vm,
    actor_idx: usize,
    nodes: &[Node],
    locals: &mut Vec<(String, Value)>,
    locals_snap: &mut Option<Arc<[(String, Value)]>>,
    scope_tag: &str,
    in_svg: bool,
    drag_disabled: bool,
    derived_cache: &mut [Option<Value>],
    derived_visiting: &mut [bool],
    budget: &mut EvalBudget,
    live_scopes: &mut IndexedSet<String>,
    ref_aliases: &mut IndexedMap<String, String>,
) -> Vec<DesiredNode> {
    let mut out = Vec::with_capacity(nodes.len());
    for (idx, node) in nodes.iter().enumerate() {
        out.push(eval_node(
            vm,
            actor_idx,
            node,
            idx,
            locals,
            locals_snap,
            scope_tag,
            in_svg,
            drag_disabled,
            derived_cache,
            derived_visiting,
            budget,
            live_scopes,
            ref_aliases,
        ));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn eval_node(
    vm: &mut Vm,
    actor_idx: usize,
    node: &Node,
    sibling_idx: usize,
    locals: &mut Vec<(String, Value)>,
    locals_snap: &mut Option<Arc<[(String, Value)]>>,
    scope_tag: &str,
    in_svg: bool,
    drag_disabled: bool,
    derived_cache: &mut [Option<Value>],
    derived_visiting: &mut [bool],
    budget: &mut EvalBudget,
    live_scopes: &mut IndexedSet<String>,
    ref_aliases: &mut IndexedMap<String, String>,
) -> DesiredNode {
    match node {
        Node::Text { value } => {
            let text = vm
                .eval_expr(
                    actor_idx,
                    value,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                )
                .map_or_else(|_| String::new(), |v| v.to_display_string());
            DesiredNode::Text { text }
        }
        Node::Element {
            tag,
            attributes,
            binding,
            events,
            dynamic,
            children,
        } => {
            let is_svg = tag == "svg"
                || (in_svg
                    && matches!(
                        tag.as_str(),
                        "g" | "circle"
                            | "rect"
                            | "line"
                            | "path"
                            | "text"
                            | "polyline"
                            | "polygon"
                            | "defs"
                            | "use"
                    ));

            let mut attrs = FlatMap::new();
            let mut props = FlatMap::new();
            let mut dialog_open = None;
            let mut popover_open = None;
            let mut focus_on_mount = false;
            let mut is_nav_link = false;
            let mut style_vars: Vec<String> = Vec::new();
            let mut local_drag_disabled = drag_disabled;
            let mut drag_surface: Option<String> = None;
            let mut drag_source_inter: Option<String> = None;
            let mut drag_target_inter: Option<String> = None;
            let mut drag_key: Option<String> = None;
            let mut drag_value: Option<Value> = None;
            let mut drag_label: Option<String> = None;

            for (k, v) in attributes {
                match k.as_str() {
                    "drag:surface" => {
                        drag_surface = Some(v.clone());
                        attrs.insert("data-drag-surface".to_owned(), v.clone());
                    }
                    "drag:source" => {
                        drag_source_inter = Some(v.clone());
                        attrs.insert("data-drag-source".to_owned(), v.clone());
                    }
                    "drag:target" => {
                        drag_target_inter = Some(v.clone());
                        attrs.insert("data-drag-target".to_owned(), v.clone());
                    }
                    "drag:preview" => {
                        attrs.insert("data-drag-preview".to_owned(), v.clone());
                    }
                    "drag:animate" => {
                        attrs.insert("data-drag-animate".to_owned(), v.clone());
                    }
                    "focus-on-mount" => {
                        if v == "true" {
                            focus_on_mount = true;
                        }
                        attrs.insert("data-focus-on-mount".to_owned(), v.clone());
                    }
                    "autofocus" => {
                        focus_on_mount = true;
                        attrs.insert(k.clone(), v.clone());
                    }
                    "anchor" => {
                        attrs.insert("data-anchor".to_owned(), v.clone());
                    }
                    _ => {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }

            let mut is_disabled = false;

            for (k, expr) in dynamic {
                let val = vm
                    .eval_expr(
                        actor_idx,
                        expr,
                        locals,
                        None,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        0,
                    )
                    .unwrap_or(Value::Null);

                match k.as_str() {
                    "drag:disabled" => {
                        let d = val.as_bool().unwrap_or(false);
                        local_drag_disabled = local_drag_disabled || d;
                        attrs.insert(
                            "data-drag-disabled".to_owned(),
                            if d { "true" } else { "false" }.to_owned(),
                        );
                    }
                    "drag:key" => {
                        let s = val.to_display_string();
                        attrs.insert("data-drag-key".to_owned(), s.clone());
                        drag_key = Some(s);
                    }
                    "drag:label" => {
                        let s = val.to_display_string();
                        attrs.insert("data-drag-label".to_owned(), s.clone());
                        drag_label = Some(s);
                    }
                    "drag:value" => {
                        drag_value = Some(val);
                    }
                    "drag:surface" => {
                        let s = val.to_display_string();
                        drag_surface = Some(s.clone());
                        attrs.insert("data-drag-surface".to_owned(), s);
                    }
                    "drag:source" => {
                        let s = val.to_display_string();
                        drag_source_inter = Some(s.clone());
                        attrs.insert("data-drag-source".to_owned(), s);
                    }
                    "drag:target" => {
                        let s = val.to_display_string();
                        drag_target_inter = Some(s.clone());
                        attrs.insert("data-drag-target".to_owned(), s);
                    }
                    "ref" => {
                        if let Value::Text(id) = val
                            && !id.is_empty()
                        {
                            attrs.insert("id".to_owned(), id);
                        }
                    }
                    "disabled" => {
                        let b = val.as_bool().unwrap_or(false);
                        is_disabled = b;
                        props.insert(PropKey::Disabled, PropValue::Disabled(b));
                    }
                    "checked" => {
                        props.insert(
                            PropKey::Checked,
                            PropValue::Checked(val.as_bool().unwrap_or(false)),
                        );
                    }
                    "hidden" => {
                        props.insert(
                            PropKey::Hidden,
                            PropValue::Hidden(val.as_bool().unwrap_or(false)),
                        );
                    }
                    "inert" => {
                        props.insert(
                            PropKey::Inert,
                            PropValue::Inert(val.as_bool().unwrap_or(false)),
                        );
                    }
                    "readonly" => {
                        props.insert(
                            PropKey::ReadOnly,
                            PropValue::ReadOnly(val.as_bool().unwrap_or(false)),
                        );
                    }
                    "required" => {
                        props.insert(
                            PropKey::Required,
                            PropValue::Required(val.as_bool().unwrap_or(false)),
                        );
                    }
                    "open" if tag == "dialog" => {
                        dialog_open = Some(val.as_bool().unwrap_or(false));
                    }
                    "open" if tag == "details" => {
                        props.insert(
                            PropKey::Open,
                            PropValue::Open(val.as_bool().unwrap_or(false)),
                        );
                    }
                    "popover" => {
                        popover_open = Some(val.as_bool().unwrap_or(false));
                    }
                    "value" if matches!(tag.as_str(), "input" | "textarea" | "select") => {
                        let s = if val.is_null() {
                            String::new()
                        } else {
                            val.to_display_string()
                        };
                        props.insert(PropKey::Value, PropValue::Value(s));
                    }
                    "for"
                    | "aria-controls"
                    | "aria-describedby"
                    | "aria-labelledby"
                    | "aria-activedescendant" => {
                        let formatted = format_ref_attr(&val);
                        if !formatted.is_empty() {
                            attrs.insert(k.clone(), formatted);
                        }
                    }
                    "anchor" => {
                        if let Some(target_val) = val.get_field("target") {
                            let target = format_ref_attr(target_val);
                            if !target.is_empty() {
                                attrs.insert("data-anchor".to_owned(), target);
                            }
                            attrs.insert("data-anchor-spec".to_owned(), val.to_json_string());
                        } else {
                            let formatted = format_ref_attr(&val);
                            if !formatted.is_empty() {
                                attrs.insert("data-anchor".to_owned(), formatted);
                            }
                        }
                    }
                    "focus-fallback" => {
                        let formatted = format_ref_attr(&val);
                        if !formatted.is_empty() {
                            attrs.insert("data-focus-fallback".to_owned(), formatted);
                        }
                    }
                    other if other.starts_with("route:") => {
                        is_nav_link = true;
                        let op_name = &other["route:".len()..];
                        attrs.insert("data-route-op".to_owned(), op_name.to_owned());
                        attrs.insert("data-route-arg".to_owned(), val.to_json_string());
                        attrs.insert_if_absent("href".to_owned(), || "#".to_owned());
                    }
                    other if other.starts_with("external:") => {
                        is_nav_link = true;
                        let op_name = &other["external:".len()..];
                        attrs.insert("data-external-op".to_owned(), op_name.to_owned());
                        if let Value::Text(href) = val {
                            attrs.insert("href".to_owned(), href);
                        }
                    }
                    other if other.starts_with("style:--") => {
                        let var_name = &other["style:".len()..];
                        let unit = vm.style_unit(var_name);
                        let mut decl = String::with_capacity(var_name.len() + 16);
                        decl.push_str(var_name);
                        decl.push(':');
                        decl.push_str(&val.to_display_string());
                        decl.push_str(unit);
                        style_vars.push(decl);
                    }
                    _ => {
                        if !val.is_null() {
                            attrs.insert(k.clone(), val.to_display_string());
                        }
                    }
                }
            }

            if !style_vars.is_empty() {
                let joined = style_vars.join(";");
                if let Some(existing) = attrs.get_mut("style") {
                    if !existing.ends_with(';') && !existing.is_empty() {
                        existing.push(';');
                    }
                    existing.push_str(&joined);
                } else {
                    attrs.insert("style".to_owned(), joined);
                }
            }

            let mut pending_listeners = Vec::new();
            let mut explicit_events = FlatSet::new();
            let mut pending_observe = None;

            for (ev_name, ev_binding) in events {
                if ev_name == "observe" {
                    let mut obs_args = Vec::with_capacity(ev_binding.arguments.len());
                    for arg_expr in &ev_binding.arguments {
                        let v = vm
                            .eval_expr(
                                actor_idx,
                                arg_expr,
                                locals,
                                None,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                0,
                            )
                            .unwrap_or(Value::Null);
                        obs_args.push(v);
                    }
                    let snapshot = Value::list(obs_args.clone()).to_canonical_json();
                    pending_observe = Some(PendingObserve {
                        actor_idx,
                        action: ev_binding.action.clone(),
                        args: obs_args,
                        snapshot,
                    });
                    continue;
                }
                explicit_events.insert(ev_name.clone());
                let mut flags = 0u8;
                if ev_name == "submit" {
                    flags |= POLICY_SUBMIT | POLICY_PREVENT_DEFAULT;
                }
                if is_nav_link && ev_name == "click" {
                    flags |= POLICY_PREVENT_DEFAULT;
                }
                let is_textkeydown = ev_name == "textkeydown";
                if is_textkeydown {
                    flags |= POLICY_TEXTKEYDOWN;
                }
                if ev_name == "activation" {
                    flags |= POLICY_ACTIVATION;
                }
                if let Some((prevent_expr, stop_expr)) = &ev_binding.policy {
                    if !expr_uses_interaction(prevent_expr)
                        && vm
                            .eval_expr(
                                actor_idx,
                                prevent_expr,
                                locals,
                                None,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                0,
                            )
                            .ok()
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                    {
                        flags |= POLICY_PREVENT_DEFAULT;
                    }
                    if !expr_uses_interaction(stop_expr)
                        && vm
                            .eval_expr(
                                actor_idx,
                                stop_expr,
                                locals,
                                None,
                                scope_tag,
                                derived_cache,
                                derived_visiting,
                                budget,
                                0,
                            )
                            .ok()
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                    {
                        flags |= crate::ir_bin::POLICY_STOP_PROPAGATION;
                    }
                }
                let dom_ev = if is_textkeydown {
                    "keydown".to_owned()
                } else {
                    ev_name.clone()
                };
                pending_listeners.push(PendingListener {
                    event_name: dom_ev,
                    policy_flags: flags,
                    kind: ListenerKind::Action {
                        actor_idx,
                        binding: Box::new(ev_binding.clone()),
                        locals: snapshot_locals(locals, locals_snap),
                        scope_tag: scope_tag.to_owned(),
                        is_textkeydown,
                    },
                });
            }

            if let Some(FieldBinding {
                property,
                path,
                value,
            }) = binding
            {
                let cur_val = vm
                    .eval_expr(
                        actor_idx,
                        value,
                        locals,
                        None,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        0,
                    )
                    .unwrap_or(Value::Null);
                let target_scope = expr_state_scope(value);
                if property == "checked" {
                    props.insert(
                        PropKey::Checked,
                        PropValue::Checked(cur_val.as_bool().unwrap_or(false)),
                    );
                    if !explicit_events.contains("change") {
                        pending_listeners.push(PendingListener {
                            event_name: "change".to_owned(),
                            policy_flags: POLICY_INPUT_BINDING,
                            kind: ListenerKind::FieldBind {
                                actor_idx,
                                scope: target_scope,
                                property: property.clone(),
                                path: path.clone(),
                                locals: snapshot_locals(locals, locals_snap),
                            },
                        });
                    }
                } else {
                    let s = if cur_val.is_null() {
                        String::new()
                    } else {
                        cur_val.to_display_string()
                    };
                    props.insert(PropKey::Value, PropValue::Value(s));
                    let bind_ev = if tag == "select" { "change" } else { "input" };
                    if !explicit_events.contains(bind_ev) {
                        pending_listeners.push(PendingListener {
                            event_name: bind_ev.to_owned(),
                            policy_flags: POLICY_INPUT_BINDING,
                            kind: ListenerKind::FieldBind {
                                actor_idx,
                                scope: target_scope,
                                property: property.clone(),
                                path: path.clone(),
                                locals: snapshot_locals(locals, locals_snap),
                            },
                        });
                    }
                }
            }

            let drag_source = drag_source_inter.map(|inter| {
                let effective_disabled = local_drag_disabled || is_disabled;
                attrs.insert(
                    "draggable".to_owned(),
                    if effective_disabled { "false" } else { "true" }.to_owned(),
                );
                if let Some(label) = &drag_label {
                    attrs.insert_if_absent("data-drag-label".to_owned(), || label.clone());
                }
                DragEndpoint {
                    actor_idx,
                    interaction: inter,
                    key: drag_key.clone().unwrap_or_default(),
                    value: drag_value.clone().unwrap_or(Value::Null),
                    disabled: effective_disabled,
                }
            });
            let drag_target = drag_target_inter.map(|inter| {
                let _ = &drag_surface;
                DragEndpoint {
                    actor_idx,
                    interaction: inter,
                    key: drag_key.unwrap_or_default(),
                    value: drag_value.unwrap_or(Value::Null),
                    disabled: local_drag_disabled,
                }
            });
            let drag = if drag_source.is_some() || drag_target.is_some() {
                Some(PendingDrag {
                    source: drag_source,
                    target: drag_target,
                })
            } else {
                None
            };

            let child_desired = eval_nodes(
                vm,
                actor_idx,
                children,
                locals,
                locals_snap,
                scope_tag,
                is_svg,
                local_drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            );

            DesiredNode::Element(Box::new(DesiredElement {
                tag: tag.clone(),
                is_svg,
                attrs,
                props,
                listeners: pending_listeners,
                dialog_open,
                popover_open,
                focus_on_mount,
                observe: pending_observe,
                host: None,
                drag,
                children: child_desired,
            }))
        }
        Node::If { condition, yes, no } => {
            let taken = vm
                .eval_expr(
                    actor_idx,
                    condition,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                )
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let base_path = locals
                .iter()
                .rev()
                .find(|(k, _)| k == "$path")
                .and_then(|(_, v)| v.as_str())
                .unwrap_or("")
                .to_owned();
            let mut branch_path = String::with_capacity(base_path.len() + 12);
            branch_path.push_str(&base_path);
            branch_path.push_str("/i");
            push_u64(&mut branch_path, sibling_idx as u64);
            branch_path.push(':');
            branch_path.push(if taken { '1' } else { '0' });
            live_scopes.insert(branch_path.clone());
            vm.ensure_scope_mounted(actor_idx, &branch_path);
            let saved = locals.len();
            locals.push(("$path".to_owned(), Value::Text(branch_path.clone())));
            let mut branch_snap: Option<Arc<[(String, Value)]>> = None;
            let branch = if taken { yes } else { no };
            let children = eval_nodes(
                vm,
                actor_idx,
                branch,
                locals,
                &mut branch_snap,
                &branch_path,
                in_svg,
                drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            );
            locals.truncate(saved);
            DesiredNode::If { taken, children }
        }
        Node::Each {
            items,
            name,
            key,
            children,
        } => {
            let list_val = vm
                .eval_expr(
                    actor_idx,
                    items,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                )
                .unwrap_or_else(|_| Value::list(Vec::new()));
            let list = list_val.as_list().unwrap_or(&[]);
            let mut rows = Vec::with_capacity(list.len());
            let mut seen_keys = IndexedSet::new();
            let base_path = locals
                .iter()
                .rev()
                .find(|(k, _)| k == "$path")
                .and_then(|(_, v)| v.as_str())
                .unwrap_or("")
                .to_owned();

            for item in list {
                let saved = locals.len();
                locals.push((name.clone(), item.clone()));
                let key_val = vm
                    .eval_expr(
                        actor_idx,
                        key,
                        locals,
                        None,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        0,
                    )
                    .map_or_else(|_| String::new(), |v| v.to_display_string());
                if !seen_keys.insert(key_val.clone()) {
                    locals.truncate(saved);
                    continue;
                }
                let mut row_path = String::with_capacity(base_path.len() + key_val.len() + 8);
                row_path.push_str(&base_path);
                row_path.push_str("/e");
                push_u64(&mut row_path, sibling_idx as u64);
                row_path.push(':');
                row_path.push_str(&key_val);
                live_scopes.insert(row_path.clone());
                vm.ensure_scope_mounted(actor_idx, &row_path);
                locals.push(("$path".to_owned(), Value::Text(row_path.clone())));
                let mut row_snap: Option<Arc<[(String, Value)]>> = None;
                let row_children = eval_nodes(
                    vm,
                    actor_idx,
                    children,
                    locals,
                    &mut row_snap,
                    &row_path,
                    in_svg,
                    drag_disabled,
                    derived_cache,
                    derived_visiting,
                    budget,
                    live_scopes,
                    ref_aliases,
                );
                locals.truncate(saved);
                rows.push((key_val, row_children));
            }
            DesiredNode::Each { rows }
        }
        Node::Fragment { children } => DesiredNode::Group {
            children: eval_nodes(
                vm,
                actor_idx,
                children,
                locals,
                locals_snap,
                scope_tag,
                in_svg,
                drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            ),
        },
        Node::Scope {
            instance,
            reference_aliases,
            children,
            ..
        } => {
            let base_path = locals
                .iter()
                .rev()
                .find(|(k, _)| k == "$path")
                .and_then(|(_, v)| v.as_str())
                .unwrap_or("")
                .to_owned();
            let mut scope_path = String::with_capacity(base_path.len() + 10);
            scope_path.push_str(&base_path);
            scope_path.push_str("/c");
            push_u64(&mut scope_path, u64::from(*instance));
            live_scopes.insert(scope_path.clone());
            vm.ensure_scope_initialized(actor_idx, *instance, &scope_path);

            let saved = locals.len();
            let mut evaluated_consumers = Vec::with_capacity(reference_aliases.len());
            for (consumer_expr, _) in reference_aliases {
                let c = vm
                    .eval_expr(
                        actor_idx,
                        consumer_expr,
                        locals,
                        None,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        0,
                    )
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned));
                evaluated_consumers.push(c);
            }
            locals.push(("$path".to_owned(), Value::Text(scope_path.clone())));
            let mut scope_var = String::with_capacity(12);
            scope_var.push_str("$scope");
            push_u64(&mut scope_var, u64::from(*instance));
            locals.push((scope_var, Value::Text(scope_path.clone())));
            for (c, (_, exported_expr)) in evaluated_consumers.into_iter().zip(reference_aliases) {
                let e = vm
                    .eval_expr(
                        actor_idx,
                        exported_expr,
                        locals,
                        None,
                        &scope_path,
                        derived_cache,
                        derived_visiting,
                        budget,
                        0,
                    )
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned));
                if let (Some(c_id), Some(e_id)) = (c, e)
                    && !c_id.is_empty()
                    && !e_id.is_empty()
                {
                    ref_aliases.insert(c_id, e_id);
                }
            }
            let mut scope_snap: Option<Arc<[(String, Value)]>> = None;
            let rendered = eval_nodes(
                vm,
                actor_idx,
                children,
                locals,
                &mut scope_snap,
                &scope_path,
                in_svg,
                drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            );
            locals.truncate(saved);
            DesiredNode::Group { children: rendered }
        }
        Node::Slot { fallback, .. } => DesiredNode::Group {
            children: eval_nodes(
                vm,
                actor_idx,
                fallback,
                locals,
                locals_snap,
                scope_tag,
                in_svg,
                drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            ),
        },
        Node::Host {
            operation,
            argument,
            event,
            reference,
            attributes,
        } => {
            let mut attrs = FlatMap::new();
            attrs.insert("data-host".to_owned(), operation.clone());
            for (k, v) in attributes {
                attrs.insert(k.clone(), v.clone());
            }
            if let Some(ref_expr) = reference {
                let ref_val = vm
                    .eval_expr(
                        actor_idx,
                        ref_expr,
                        locals,
                        None,
                        scope_tag,
                        derived_cache,
                        derived_visiting,
                        budget,
                        0,
                    )
                    .unwrap_or(Value::Null);
                if let Value::Text(id) = ref_val
                    && !id.is_empty()
                {
                    attrs.insert("id".to_owned(), id);
                }
            }
            let arg_val = vm
                .eval_expr(
                    actor_idx,
                    argument,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                )
                .unwrap_or(Value::Null);
            let arg_json = arg_val.to_json_string();
            DesiredNode::Element(Box::new(DesiredElement {
                tag: "div".to_owned(),
                is_svg: false,
                attrs,
                props: FlatMap::new(),
                listeners: Vec::new(),
                dialog_open: None,
                popover_open: None,
                focus_on_mount: false,
                observe: None,
                host: Some(PendingHost {
                    operation: operation.clone(),
                    arg_json,
                    event: ListenerKind::Action {
                        actor_idx,
                        binding: event.clone(),
                        locals: snapshot_locals(locals, locals_snap),
                        scope_tag: scope_tag.to_owned(),
                        is_textkeydown: false,
                    },
                }),
                drag: None,
                children: Vec::new(),
            }))
        }
    }
}

fn resolve_alias<'a>(id: &'a str, aliases: &'a IndexedMap<String, String>) -> &'a str {
    let mut current = id;
    for _ in 0..16 {
        if let Some(next) = aliases.get(current) {
            current = next.as_str();
        } else {
            break;
        }
    }
    current
}

fn apply_ref_aliases(nodes: &mut [DesiredNode], aliases: &IndexedMap<String, String>) {
    const REL_ATTRS: [&str; 7] = [
        "for",
        "aria-controls",
        "aria-describedby",
        "aria-labelledby",
        "aria-activedescendant",
        "data-anchor",
        "data-focus-fallback",
    ];
    for node in nodes {
        match node {
            DesiredNode::Element(el) => {
                for key in REL_ATTRS {
                    if let Some(val) = el.attrs.get_mut(key) {
                        let resolved = val
                            .split_whitespace()
                            .map(|tok| resolve_alias(tok, aliases))
                            .collect::<Vec<_>>()
                            .join(" ");
                        *val = resolved;
                    }
                }
                apply_ref_aliases(&mut el.children, aliases);
            }
            DesiredNode::If { children, .. } | DesiredNode::Group { children } => {
                apply_ref_aliases(children, aliases);
            }
            DesiredNode::Each { rows } => {
                for (_, row) in rows {
                    apply_ref_aliases(row, aliases);
                }
            }
            DesiredNode::Text { .. } => {}
        }
    }
}

fn format_ref_attr(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::Text(s) => s.clone(),
        Value::List(items) => items
            .iter()
            .filter_map(|v| match v {
                Value::Text(s) if !s.is_empty() => Some(s.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => other.to_display_string(),
    }
}

fn expr_state_scope(expr: &Expr) -> Option<u32> {
    match expr {
        Expr::SrcState { scope, .. } => *scope,
        Expr::Field { base, .. } => expr_state_scope(base),
        _ => None,
    }
}

fn expr_uses_interaction(expr: &Expr) -> bool {
    match expr {
        Expr::SrcInteraction { .. } => true,
        Expr::Literal(_)
        | Expr::SrcState { .. }
        | Expr::SrcLocal { .. }
        | Expr::SrcResource { .. }
        | Expr::SrcAction { .. }
        | Expr::SrcData { .. }
        | Expr::Derived { .. } => false,
        Expr::Unary { val, .. } | Expr::Length(val) | Expr::Field { base: val, .. } => {
            expr_uses_interaction(val)
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::Transform {
            items: lhs,
            body: rhs,
            ..
        } => expr_uses_interaction(lhs) || expr_uses_interaction(rhs),
        Expr::If { cond, yes, no } => {
            expr_uses_interaction(cond) || expr_uses_interaction(yes) || expr_uses_interaction(no)
        }
        Expr::Record(fields) => fields.iter().any(|(_, v)| expr_uses_interaction(v)),
        Expr::List(items) | Expr::Call { args: items, .. } | Expr::UserCall { args: items, .. } => {
            items.iter().any(expr_uses_interaction)
        }
        Expr::Let { bindings, body } => {
            bindings.iter().any(|(_, v)| expr_uses_interaction(v)) || expr_uses_interaction(body)
        }
        Expr::Match { value, arms, .. } => {
            expr_uses_interaction(value) || arms.iter().any(|a| expr_uses_interaction(&a.body))
        }
        Expr::PairTransform {
            items, other, body, ..
        } => {
            expr_uses_interaction(items)
                || other.as_deref().is_some_and(expr_uses_interaction)
                || expr_uses_interaction(body)
        }
        Expr::Fold {
            items,
            initial,
            body,
            ..
        } => {
            expr_uses_interaction(items)
                || expr_uses_interaction(initial)
                || expr_uses_interaction(body)
        }
        Expr::Reference { owner, key, .. } => {
            owner.as_deref().is_some_and(expr_uses_interaction)
                || key.as_deref().is_some_and(expr_uses_interaction)
        }
    }
}
