//! Deterministic Virtual-DOM renderer & keyed differ emitting flat binary
//! `PatchOp` commands. WASM never touches the browser DOM directly.

use crate::{
    ir_bin::{
        BIND_ELEMENT, BIND_EMPTY_TEXT, BIND_SVG, BIND_TEXT, EventBinding, EventInput, EventPayload,
        Expr, FieldBinding, Node, POLICY_ACTIVATION, POLICY_INPUT_BINDING, POLICY_PREVENT_DEFAULT,
        POLICY_SUBMIT, POLICY_TEXTKEYDOWN, PatchOp, Program, PropValue, SsrChunk, SsrContext,
    },
    value::{FlatMap, FlatSet, IndexedMap, IndexedSet, Value, format_js_number, push_u64},
    vm::{ActorScopeSnapshot, EvalBudget, Vm, event_value, runtime_error_code},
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
pub struct BoundField {
    scope: Option<u32>,
    property: String,
    scalar: Option<String>,
    path: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum ListenerKind {
    Action {
        field: Option<Box<BoundField>>,
        actor_idx: usize,
        binding: Box<EventBinding>,
        locals: Arc<[(String, Value)]>,
        scope_tag: String,
        is_textkeydown: bool,
    },
    FieldBind {
        actor_idx: usize,
        field: BoundField,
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
    control_id: Option<Box<str>>,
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
pub(crate) enum LiveNode {
    Text {
        node_id: u32,
        text: String,
    },
    Element {
        node_id: u32,
        tag: String,
        is_svg: bool,
        control_id: Option<Box<str>>,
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

#[derive(Clone, Debug)]
struct SurfaceTree {
    root_id: u32,
    /// `None` for legacy bare-`view` actors (emits `MountRoot`/`BindRoot` and
    /// SSR `slot_id = format!("a{actor_idx}")`); `Some(slot_name)` for named
    /// surfaces (emits `MountSlotRoot`/`BindSlotRoot` and SSR `slot_id = slot_name`).
    slot_id: Option<String>,
    nodes: Vec<LiveNode>,
}

#[derive(Clone)]
pub struct VdomEngine {
    actor_trees: Vec<Vec<SurfaceTree>>,
    next_node_id: u32,
    next_listener_id: u32,
    pub live_node_count: u32,
    pub renders_total: u32,
    pub listeners: IndexedMap<u32, ListenerKind>,
    pub drag_sources: IndexedMap<u32, DragEndpoint>,
    pub drag_targets: IndexedMap<u32, DragEndpoint>,
    pending_observations: Vec<(usize, String, Vec<Value>)>,
    hydrate_prepared: bool,
    emit_control_ids_remaining: u8,
    dom_prefix: String,
    isolated_actor_idx: Option<u32>,
    last_error: Option<String>,
}

struct StagedActorRender {
    actor_idx: usize,
    surfaces: Vec<Vec<DesiredNode>>,
    live_scopes: IndexedSet<String>,
    ref_aliases: IndexedMap<String, String>,
    derived_evals: u64,
}

pub(crate) struct StagedBatch {
    items: Vec<StagedActorRender>,
    scope_snapshots: Vec<ActorScopeSnapshot>,
    mark_hydrate_prepared: bool,
}

impl StagedBatch {
    pub(crate) fn take_scope_snapshots(&mut self) -> Vec<ActorScopeSnapshot> {
        std::mem::take(&mut self.scope_snapshots)
    }

    pub(crate) fn rollback_scopes(self, vm: &mut Vm) {
        for snap in self.scope_snapshots.into_iter().rev() {
            vm.restore_actor_scopes(snap);
        }
    }
}

pub(crate) enum CommitPrecheck {
    Infallible,
    FailImmediate(String),
    NeedsSnapshot,
}

fn desired_commit_bounds(
    nodes: &[DesiredNode],
    max_nodes: &mut u32,
    max_listeners: &mut u32,
    has_observe: &mut bool,
) {
    for node in nodes {
        match node {
            DesiredNode::Text { .. } => {
                *max_nodes = max_nodes.saturating_add(1);
            }
            DesiredNode::Element(el) => {
                *max_nodes = max_nodes.saturating_add(1);
                let lcount = u32::try_from(el.listeners.len()).unwrap_or(u32::MAX);
                *max_listeners = max_listeners.saturating_add(lcount);
                if el.host.is_some() {
                    *max_listeners = max_listeners.saturating_add(1);
                }
                if el.observe.is_some() {
                    *has_observe = true;
                }
                desired_commit_bounds(&el.children, max_nodes, max_listeners, has_observe);
            }
            DesiredNode::If { children, .. } | DesiredNode::Group { children } => {
                desired_commit_bounds(children, max_nodes, max_listeners, has_observe);
            }
            DesiredNode::Each { rows } => {
                for (_, row_nodes) in rows {
                    desired_commit_bounds(row_nodes, max_nodes, max_listeners, has_observe);
                }
            }
        }
    }
}

fn validate_desired_ssr(nodes: &[DesiredNode]) -> Result<(), String> {
    for node in nodes {
        match node {
            DesiredNode::Text { .. } => {}
            DesiredNode::Element(el) => {
                if !crate::ssr::is_valid_ssr_tag(&el.tag) {
                    return Err("SSR_INVALID_TAG".to_owned());
                }
                for (name, _) in &el.attrs {
                    if name.eq_ignore_ascii_case("style") {
                        continue;
                    }
                    if !crate::ssr::is_valid_ssr_attr_name(name) {
                        return Err("SSR_INVALID_ATTR".to_owned());
                    }
                }
                validate_desired_ssr(&el.children)?;
            }
            DesiredNode::If { children, .. } | DesiredNode::Group { children } => {
                validate_desired_ssr(children)?;
            }
            DesiredNode::Each { rows } => {
                for (_, row_nodes) in rows {
                    validate_desired_ssr(row_nodes)?;
                }
            }
        }
    }
    Ok(())
}

impl VdomEngine {
    pub fn new(actor_count: usize) -> Self {
        let actor_trees = (0..actor_count)
            .map(|actor_idx| {
                vec![SurfaceTree {
                    root_id: (actor_idx as u32) + 1,
                    slot_id: None,
                    nodes: Vec::new(),
                }]
            })
            .collect();
        Self {
            actor_trees,
            next_node_id: FIRST_VDOM_NODE_ID,
            next_listener_id: 1,
            live_node_count: 0,
            renders_total: 0,
            listeners: IndexedMap::new(),
            drag_sources: IndexedMap::new(),
            drag_targets: IndexedMap::new(),
            pending_observations: Vec::new(),
            hydrate_prepared: false,
            emit_control_ids_remaining: 0,
            dom_prefix: String::new(),
            isolated_actor_idx: None,
            last_error: None,
        }
    }

    pub fn new_for_program(program: &Program) -> Self {
        let mut reserved = vec![false; FIRST_VDOM_NODE_ID as usize];
        for (actor_idx, actor) in program.actors.iter().enumerate() {
            if !actor.headless && actor.surfaces.is_empty() {
                let root_id = actor_idx.saturating_add(1);
                if root_id < reserved.len() {
                    reserved[root_id] = true;
                }
            }
        }
        let mut next_surface_root_id: u32 = 1;
        let mut actor_trees = Vec::with_capacity(program.actors.len());
        for (actor_idx, actor) in program.actors.iter().enumerate() {
            if actor.headless {
                actor_trees.push(Vec::new());
            } else if actor.surfaces.is_empty() {
                actor_trees.push(vec![SurfaceTree {
                    root_id: (actor_idx as u32) + 1,
                    slot_id: None,
                    nodes: Vec::new(),
                }]);
            } else {
                let mut surfaces = Vec::with_capacity(actor.surfaces.len());
                for (slot_name, _) in &actor.surfaces {
                    while (next_surface_root_id as usize) < reserved.len()
                        && reserved[next_surface_root_id as usize]
                    {
                        next_surface_root_id = next_surface_root_id.saturating_add(1);
                    }
                    let root_id = next_surface_root_id;
                    next_surface_root_id = next_surface_root_id.saturating_add(1);
                    surfaces.push(SurfaceTree {
                        root_id,
                        slot_id: Some(slot_name.clone()),
                        nodes: Vec::new(),
                    });
                }
                actor_trees.push(surfaces);
            }
        }
        Self {
            actor_trees,
            next_node_id: FIRST_VDOM_NODE_ID,
            next_listener_id: 1,
            live_node_count: 0,
            renders_total: 0,
            listeners: IndexedMap::new(),
            drag_sources: IndexedMap::new(),
            drag_targets: IndexedMap::new(),
            pending_observations: Vec::new(),
            hydrate_prepared: false,
            emit_control_ids_remaining: 0,
            dom_prefix: String::new(),
            isolated_actor_idx: None,
            last_error: None,
        }
    }

    pub fn set_isolated_actor(&mut self, actor_idx: Option<u32>) {
        self.isolated_actor_idx = actor_idx;
    }

    pub fn isolated_actor(&self) -> Option<u32> {
        self.isolated_actor_idx
    }

    fn emitted_actor_idx(&self, local_actor_idx: usize) -> u32 {
        self.isolated_actor_idx.unwrap_or(local_actor_idx as u32)
    }

    pub fn set_dom_prefix(&mut self, prefix: String) {
        self.dom_prefix = prefix;
    }

    pub fn set_emit_control_ids_budget(&mut self, budget: u8) {
        self.emit_control_ids_remaining = budget;
    }

    pub(crate) fn tick_emit_control_ids_budget(&mut self) {
        self.emit_control_ids_remaining = self.emit_control_ids_remaining.saturating_sub(1);
    }

    pub(crate) fn is_hydrate_prepared(&self) -> bool {
        self.hydrate_prepared
    }

    pub fn dom_prefix(&self) -> &str {
        &self.dom_prefix
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn clear_last_error(&mut self) {
        self.last_error = None;
    }

    pub fn set_last_error(&mut self, err: String) {
        self.last_error = Some(err);
    }

    fn alloc_node_id(&mut self) -> Result<u32, String> {
        let id = self.next_node_id;
        if id >= 0x8000_0000 {
            return Err("COUNTER_OVERFLOW".to_owned());
        }
        let next = self
            .next_node_id
            .checked_add(1)
            .ok_or_else(|| "COUNTER_OVERFLOW".to_owned())?;
        self.next_node_id = next;
        self.live_node_count = self.live_node_count.saturating_add(1);
        Ok(id)
    }

    fn alloc_listener_id(&mut self) -> Result<u32, String> {
        let id = self.next_listener_id;
        let next = self
            .next_listener_id
            .checked_add(1)
            .ok_or_else(|| "COUNTER_OVERFLOW".to_owned())?;
        self.next_listener_id = next;
        Ok(id)
    }

    pub fn mount_all(&mut self, vm: &mut Vm) -> Vec<PatchOp> {
        self.try_mount_all(vm).unwrap_or_default()
    }

    pub fn try_mount_all(&mut self, vm: &mut Vm) -> Result<Vec<PatchOp>, String> {
        vm.with_tx_turn(|vm| {
            self.last_error = None;
            self.hydrate_prepared = false;
            let all_actors: Vec<usize> = (0..vm.actors.len()).collect();
            let staged = match self.stage_actors_batch(vm, &all_actors) {
                Ok(s) => s,
                Err(err) => {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
            };
            let mut patches = Vec::new();
            for item in staged {
                if let Err(err) = self.commit_staged_actor_inner(vm, item, true, &mut patches) {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
                if let Some(err) = vm.take_last_error() {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
            }
            if let Err(err) = self.drain_observations(vm, &mut patches) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            self.emit_control_ids_remaining = self.emit_control_ids_remaining.saturating_sub(1);
            Ok(patches)
        })
    }

    pub fn try_mount_ssr(
        &mut self,
        vm: &mut Vm,
        ctx: &SsrContext,
    ) -> Result<Vec<SsrChunk>, String> {
        vm.with_tx_turn(|vm| {
            self.last_error = None;
            self.hydrate_prepared = false;
            let all_actors: Vec<usize> = (0..vm.actors.len()).collect();
            let staged = match self.stage_actors_batch(vm, &all_actors) {
                Ok(s) => s,
                Err(err) => {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
            };
            let mut discard_patches = Vec::new();
            for item in staged {
                if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
                discard_patches.clear();
                if let Some(err) = vm.take_last_error() {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
            }
            let mut updated = vec![true; vm.actors.len()];
            if let Err(err) = self.drain_observations_ssr(vm, &mut updated) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            let mut chunks = Vec::new();
            for actor_idx in 0..vm.actors.len() {
                let emitted_idx = self.emitted_actor_idx(actor_idx);
                for surf in &self.actor_trees[actor_idx] {
                    let html =
                        match crate::ssr::render_live_nodes(&surf.nodes, emitted_idx as usize, ctx)
                        {
                            Ok(h) => h,
                            Err(err) => {
                                self.last_error = Some(err.clone());
                                return Err(err);
                            }
                        };
                    let slot_id = surf
                        .slot_id
                        .clone()
                        .unwrap_or_else(|| format!("a{emitted_idx}"));
                    chunks.push(SsrChunk {
                        actor_idx: emitted_idx,
                        slot_id,
                        actor_name: vm.program.actors[actor_idx].name.clone(),
                        html,
                    });
                }
            }
            Ok(chunks)
        })
    }

    pub fn try_render_ssr_dirty(
        &mut self,
        vm: &mut Vm,
        ctx: &SsrContext,
    ) -> Result<Vec<SsrChunk>, String> {
        vm.with_tx_turn(|vm| {
            self.last_error = None;
            let mut updated = vec![false; vm.actors.len()];
            let mut discard_patches = Vec::new();
            for _ in 0..4 {
                let dirty_actors: Vec<usize> = (0..vm.actors.len())
                    .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                    .collect();
                if dirty_actors.is_empty() {
                    break;
                }
                let staged = match self.stage_actors_batch(vm, &dirty_actors) {
                    Ok(s) => s,
                    Err(err) => {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                };
                for item in staged {
                    let actor_idx = item.actor_idx;
                    updated[actor_idx] = true;
                    if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                    discard_patches.clear();
                    if let Some(err) = vm.take_last_error() {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                }
            }
            if let Err(err) = self.drain_observations_ssr(vm, &mut updated) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            let mut chunks = Vec::new();
            for (actor_idx, was_updated) in updated.into_iter().enumerate() {
                if !was_updated {
                    continue;
                }
                let emitted_idx = self.emitted_actor_idx(actor_idx);
                for surf in &self.actor_trees[actor_idx] {
                    let html =
                        match crate::ssr::render_live_nodes(&surf.nodes, emitted_idx as usize, ctx)
                        {
                            Ok(h) => h,
                            Err(err) => {
                                self.last_error = Some(err.clone());
                                return Err(err);
                            }
                        };
                    let slot_id = surf
                        .slot_id
                        .clone()
                        .unwrap_or_else(|| format!("a{emitted_idx}"));
                    chunks.push(SsrChunk {
                        actor_idx: emitted_idx,
                        slot_id,
                        actor_name: vm.program.actors[actor_idx].name.clone(),
                        html,
                    });
                }
            }
            Ok(chunks)
        })
    }

    pub fn try_hydrate_prepare(&mut self, vm: &mut Vm) -> Result<(), String> {
        vm.with_tx_turn(|vm| {
            self.last_error = None;
            let all_actors: Vec<usize> = (0..vm.actors.len()).collect();
            let staged = match self.stage_actors_batch(vm, &all_actors) {
                Ok(s) => s,
                Err(err) => {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
            };
            let mut discard_patches = Vec::new();
            for item in staged {
                if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
                discard_patches.clear();
                if let Some(err) = vm.take_last_error() {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
            }
            if let Err(err) = self.drain_observations_ssr(vm, &mut []) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            self.hydrate_prepared = true;
            Ok(())
        })
    }

    pub fn try_hydrate_prepare_dirty(&mut self, vm: &mut Vm) -> Result<(), String> {
        if !self.hydrate_prepared {
            return self.try_hydrate_prepare(vm);
        }
        vm.with_tx_turn(|vm| {
            self.last_error = None;
            let mut discard_patches = Vec::new();
            for _ in 0..4 {
                let dirty_actors: Vec<usize> = (0..vm.actors.len())
                    .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                    .collect();
                if dirty_actors.is_empty() {
                    break;
                }
                let staged = match self.stage_actors_batch(vm, &dirty_actors) {
                    Ok(s) => s,
                    Err(err) => {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                };
                for item in staged {
                    if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                    discard_patches.clear();
                    if let Some(err) = vm.take_last_error() {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                }
            }
            if let Err(err) = self.drain_observations_ssr(vm, &mut []) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            Ok(())
        })
    }

    pub fn try_hydrate_all(&mut self, vm: &mut Vm) -> Result<Vec<PatchOp>, String> {
        vm.with_tx_turn(|vm| self.try_hydrate_all_inner(vm))
    }

    fn try_hydrate_all_inner(&mut self, vm: &mut Vm) -> Result<Vec<PatchOp>, String> {
        self.last_error = None;
        if self.hydrate_prepared {
            self.try_hydrate_prepare_dirty(vm)?;
        } else {
            self.try_hydrate_prepare(vm)?;
        }
        let all_actors: Vec<usize> = (0..vm.actors.len()).collect();
        let staged = match self.stage_actors_batch(vm, &all_actors) {
            Ok(s) => s,
            Err(err) => {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        };
        for actor_idx in 0..self.actor_trees.len() {
            for surf_idx in 0..self.actor_trees[actor_idx].len() {
                let old_tree = std::mem::take(&mut self.actor_trees[actor_idx][surf_idx].nodes);
                if !old_tree.is_empty() {
                    self.cleanup_subtree_metadata(&old_tree);
                }
            }
        }
        self.next_node_id = FIRST_VDOM_NODE_ID;
        self.next_listener_id = 1;
        self.pending_observations.clear();
        self.hydrate_prepared = false;

        let mut patches = Vec::new();
        for item in staged {
            let actor_idx = item.actor_idx;
            if self.actor_trees[actor_idx].len() != item.surfaces.len() {
                let err = "LAYOUT_MISMATCH".to_owned();
                self.last_error = Some(err.clone());
                return Err(err);
            }
            vm.actors[actor_idx].dirty = false;
            vm.actors[actor_idx].derived_evals_total = vm.actors[actor_idx]
                .derived_evals_total
                .saturating_add(item.derived_evals);
            vm.prune_dead_scopes(actor_idx, &item.live_scopes);
            vm.actors[actor_idx].ref_aliases = item.ref_aliases;

            if item.surfaces.is_empty() {
                if let Some(err) = vm.take_last_error() {
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
                continue;
            }

            self.renders_total = self.renders_total.saturating_add(1);
            let actor_name = vm.program.actors[actor_idx].name.clone();
            let emitted_idx = self.emitted_actor_idx(actor_idx);
            for (surf_idx, desired_nodes) in item.surfaces.into_iter().enumerate() {
                let root_id = self.actor_trees[actor_idx][surf_idx].root_id;
                let slot_id = self.actor_trees[actor_idx][surf_idx].slot_id.clone();
                let bind_root_pos = patches.len();
                match slot_id {
                    None => {
                        patches.push(PatchOp::BindRoot {
                            root_id,
                            actor_idx: emitted_idx,
                            actor_name: actor_name.clone(),
                            expected_child_count: 0,
                        });
                    }
                    Some(slot_name) => {
                        patches.push(PatchOp::BindSlotRoot {
                            root_id,
                            actor_idx: emitted_idx,
                            slot_id: slot_name,
                            actor_name: actor_name.clone(),
                            expected_child_count: 0,
                        });
                    }
                }

                let mut child_index: u32 = 0;
                let mut prev_was_nonempty_text = false;
                let live_tree = match self.hydrate_children(
                    root_id,
                    desired_nodes,
                    &mut child_index,
                    &mut prev_was_nonempty_text,
                    &mut patches,
                ) {
                    Ok(t) => t,
                    Err(err) => {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                };
                match &mut patches[bind_root_pos] {
                    PatchOp::BindRoot {
                        expected_child_count,
                        ..
                    }
                    | PatchOp::BindSlotRoot {
                        expected_child_count,
                        ..
                    } => {
                        *expected_child_count = child_index;
                    }
                    _ => {}
                }
                self.actor_trees[actor_idx][surf_idx].nodes = live_tree;
            }
            if let Some(err) = vm.take_last_error() {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        Ok(patches)
    }

    fn drain_observations_ssr(&mut self, vm: &mut Vm, updated: &mut [bool]) -> Result<(), String> {
        let mut discard_patches = Vec::new();
        for _ in 0..MAX_OBSERVE_PASSES {
            if self.pending_observations.is_empty() {
                break;
            }
            let queued = std::mem::take(&mut self.pending_observations);
            for (actor_idx, action, args) in queued {
                vm.dispatch_action(actor_idx, &action, args);
                if let Some(err) = vm.take_last_error() {
                    self.pending_observations.clear();
                    return Err(err);
                }
            }
            vm.flush_all_resources();
            if let Some(err) = vm.take_last_error() {
                self.pending_observations.clear();
                return Err(err);
            }
            let dirty_actors: Vec<usize> = (0..vm.actors.len())
                .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                .collect();
            if dirty_actors.is_empty() {
                break;
            }
            let staged = self.stage_actors_batch(vm, &dirty_actors)?;
            for item in staged {
                let actor_idx = item.actor_idx;
                if let Some(flag) = updated.get_mut(actor_idx) {
                    *flag = true;
                }
                if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                    self.pending_observations.clear();
                    return Err(err);
                }
                discard_patches.clear();
                if let Some(err) = vm.take_last_error() {
                    self.pending_observations.clear();
                    return Err(err);
                }
            }
        }
        self.pending_observations.clear();
        Ok(())
    }

    pub fn render_dirty(&mut self, vm: &mut Vm) -> Vec<PatchOp> {
        self.try_render_dirty(vm).unwrap_or_default()
    }

    pub fn try_render_dirty(&mut self, vm: &mut Vm) -> Result<Vec<PatchOp>, String> {
        vm.with_tx_turn(|vm| {
            self.last_error = None;
            let mut patches = Vec::new();
            for _ in 0..4 {
                let dirty_actors: Vec<usize> = (0..vm.actors.len())
                    .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                    .collect();
                if dirty_actors.is_empty() {
                    break;
                }
                let staged = match self.stage_actors_batch(vm, &dirty_actors) {
                    Ok(s) => s,
                    Err(err) => {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                };
                for item in staged {
                    if let Err(err) = self.commit_staged_actor(vm, item, &mut patches) {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                    if let Some(err) = vm.take_last_error() {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                }
            }
            if let Err(err) = self.drain_observations(vm, &mut patches) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            self.emit_control_ids_remaining = self.emit_control_ids_remaining.saturating_sub(1);
            Ok(patches)
        })
    }

    /// B2 Phase 2 staging: evaluates dirty actor views WITHOUT mutating any
    /// `VdomEngine` state (`actor_trees`, `listeners`, `drag_*`, counters).
    pub(crate) fn stage_dirty_for_store_update(
        &mut self,
        vm: &mut Vm,
        hydrating_unmounted: bool,
    ) -> Result<Option<StagedBatch>, String> {
        self.last_error = None;
        let mark_hydrate_prepared = hydrating_unmounted && !self.hydrate_prepared;
        let dirty_actors: Vec<usize> = if mark_hydrate_prepared {
            (0..vm.actors.len()).collect()
        } else {
            (0..vm.actors.len())
                .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                .collect()
        };
        if dirty_actors.is_empty() && !mark_hydrate_prepared {
            return Ok(None);
        }
        let mut scope_snapshots = Vec::with_capacity(dirty_actors.len());
        let mut items = Vec::with_capacity(dirty_actors.len());
        for &actor_idx in &dirty_actors {
            scope_snapshots.push(vm.snapshot_actor_scopes(actor_idx));
            match self.stage_actor_render(vm, actor_idx) {
                Ok(item) => items.push(item),
                Err(err) => {
                    for snap in scope_snapshots.into_iter().rev() {
                        vm.restore_actor_scopes(snap);
                    }
                    self.last_error = Some(err.clone());
                    return Err(err);
                }
            }
        }
        Ok(Some(StagedBatch {
            items,
            scope_snapshots,
            mark_hydrate_prepared,
        }))
    }

    /// B2 pre-commit infallibility check: determines whether committing `batch`
    /// is guaranteed infallible without cloning `VdomEngine` or `Vm`.
    pub(crate) fn precheck_staged_commit(
        &self,
        vm: &Vm,
        batch: &StagedBatch,
        ssr_mode: bool,
    ) -> CommitPrecheck {
        let mut max_nodes: u32 = 0;
        let mut max_listeners: u32 = 0;
        let mut has_observe = !self.pending_observations.is_empty();
        let mut has_dead_scopes = false;

        for item in &batch.items {
            if self
                .actor_trees
                .get(item.actor_idx)
                .is_none_or(|trees| trees.len() != item.surfaces.len())
            {
                return CommitPrecheck::FailImmediate("LAYOUT_MISMATCH".to_owned());
            }
            if ssr_mode {
                for surf in &item.surfaces {
                    if let Err(err) = validate_desired_ssr(surf) {
                        return CommitPrecheck::FailImmediate(err);
                    }
                }
            }
            if vm.has_dead_scopes(item.actor_idx, &item.live_scopes) {
                has_dead_scopes = true;
            }
            for surf in &item.surfaces {
                desired_commit_bounds(surf, &mut max_nodes, &mut max_listeners, &mut has_observe);
            }
        }

        if has_observe
            || has_dead_scopes
            || self.next_node_id.checked_add(max_nodes).is_none()
            || self.next_listener_id.checked_add(max_listeners).is_none()
        {
            return CommitPrecheck::NeedsSnapshot;
        }
        CommitPrecheck::Infallible
    }

    pub(crate) fn commit_staged_dom(
        &mut self,
        vm: &mut Vm,
        batch: StagedBatch,
        infallible: bool,
    ) -> Result<Vec<PatchOp>, String> {
        let mut patches = Vec::new();
        for item in batch.items {
            if let Err(err) = self.commit_staged_actor(vm, item, &mut patches) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            if let Some(err) = vm.take_last_error() {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        if !infallible {
            for _ in 0..3 {
                let dirty_actors: Vec<usize> = (0..vm.actors.len())
                    .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                    .collect();
                if dirty_actors.is_empty() {
                    break;
                }
                let staged = match self.stage_actors_batch(vm, &dirty_actors) {
                    Ok(s) => s,
                    Err(err) => {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                };
                for item in staged {
                    if let Err(err) = self.commit_staged_actor(vm, item, &mut patches) {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                    if let Some(err) = vm.take_last_error() {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                }
            }
            if let Err(err) = self.drain_observations(vm, &mut patches) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        self.emit_control_ids_remaining = self.emit_control_ids_remaining.saturating_sub(1);
        Ok(patches)
    }

    pub(crate) fn commit_staged_ssr(
        &mut self,
        vm: &mut Vm,
        batch: StagedBatch,
        ctx: &SsrContext,
        infallible: bool,
    ) -> Result<Vec<SsrChunk>, String> {
        let mut updated = vec![false; vm.actors.len()];
        let mut discard_patches = Vec::new();
        for item in batch.items {
            let actor_idx = item.actor_idx;
            updated[actor_idx] = true;
            if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            discard_patches.clear();
            if let Some(err) = vm.take_last_error() {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        if !infallible {
            for _ in 0..3 {
                let dirty_actors: Vec<usize> = (0..vm.actors.len())
                    .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                    .collect();
                if dirty_actors.is_empty() {
                    break;
                }
                let staged = match self.stage_actors_batch(vm, &dirty_actors) {
                    Ok(s) => s,
                    Err(err) => {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                };
                for item in staged {
                    let actor_idx = item.actor_idx;
                    updated[actor_idx] = true;
                    if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                    discard_patches.clear();
                    if let Some(err) = vm.take_last_error() {
                        self.last_error = Some(err.clone());
                        return Err(err);
                    }
                }
            }
            if let Err(err) = self.drain_observations_ssr(vm, &mut updated) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        let mut chunks = Vec::new();
        for (actor_idx, was_updated) in updated.into_iter().enumerate() {
            if !was_updated {
                continue;
            }
            let emitted_idx = self.emitted_actor_idx(actor_idx);
            for surf in &self.actor_trees[actor_idx] {
                let html =
                    match crate::ssr::render_live_nodes(&surf.nodes, emitted_idx as usize, ctx) {
                        Ok(h) => h,
                        Err(err) => {
                            self.last_error = Some(err.clone());
                            return Err(err);
                        }
                    };
                let slot_id = surf
                    .slot_id
                    .clone()
                    .unwrap_or_else(|| format!("a{emitted_idx}"));
                chunks.push(SsrChunk {
                    actor_idx: emitted_idx,
                    slot_id,
                    actor_name: vm.program.actors[actor_idx].name.clone(),
                    html,
                });
            }
        }
        Ok(chunks)
    }

    pub(crate) fn commit_staged_hydrate_prepare(
        &mut self,
        vm: &mut Vm,
        batch: StagedBatch,
        infallible: bool,
    ) -> Result<(), String> {
        let mut discard_patches = Vec::new();
        let mark_prepared = batch.mark_hydrate_prepared;
        for item in batch.items {
            if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
            discard_patches.clear();
            if let Some(err) = vm.take_last_error() {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        if !infallible {
            if !mark_prepared {
                for _ in 0..3 {
                    let dirty_actors: Vec<usize> = (0..vm.actors.len())
                        .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                        .collect();
                    if dirty_actors.is_empty() {
                        break;
                    }
                    let staged = match self.stage_actors_batch(vm, &dirty_actors) {
                        Ok(s) => s,
                        Err(err) => {
                            self.last_error = Some(err.clone());
                            return Err(err);
                        }
                    };
                    for item in staged {
                        if let Err(err) = self.commit_staged_actor(vm, item, &mut discard_patches) {
                            self.last_error = Some(err.clone());
                            return Err(err);
                        }
                        discard_patches.clear();
                        if let Some(err) = vm.take_last_error() {
                            self.last_error = Some(err.clone());
                            return Err(err);
                        }
                    }
                }
            }
            if let Err(err) = self.drain_observations_ssr(vm, &mut []) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        if mark_prepared {
            self.hydrate_prepared = true;
        }
        Ok(())
    }

    fn drain_observations(
        &mut self,
        vm: &mut Vm,
        patches: &mut Vec<PatchOp>,
    ) -> Result<(), String> {
        for _ in 0..MAX_OBSERVE_PASSES {
            if self.pending_observations.is_empty() {
                break;
            }
            let queued = std::mem::take(&mut self.pending_observations);
            for (actor_idx, action, args) in queued {
                vm.dispatch_action(actor_idx, &action, args);
                if let Some(err) = vm.take_last_error() {
                    self.pending_observations.clear();
                    return Err(err);
                }
            }
            vm.flush_all_resources();
            if let Some(err) = vm.take_last_error() {
                self.pending_observations.clear();
                return Err(err);
            }
            let dirty_actors: Vec<usize> = (0..vm.actors.len())
                .filter(|&actor_idx| vm.actors[actor_idx].dirty)
                .collect();
            if dirty_actors.is_empty() {
                break;
            }
            let staged = self.stage_actors_batch(vm, &dirty_actors)?;
            for item in staged {
                if let Err(err) = self.commit_staged_actor(vm, item, patches) {
                    self.pending_observations.clear();
                    return Err(err);
                }
                if let Some(err) = vm.take_last_error() {
                    self.pending_observations.clear();
                    return Err(err);
                }
            }
        }
        self.pending_observations.clear();
        Ok(())
    }

    /// Evaluates every actor in `actor_indices` into staged desired trees BEFORE
    /// mutating any `actor_trees`, `dirty` flags, `ref_aliases`, or pruning scopes.
    /// On ANY error, restores all actor scope snapshots and leaves every actor untouched.
    fn stage_actors_batch(
        &self,
        vm: &mut Vm,
        actor_indices: &[usize],
    ) -> Result<Vec<StagedActorRender>, String> {
        let mut snapshots = Vec::with_capacity(actor_indices.len());
        let mut staged = Vec::with_capacity(actor_indices.len());
        for &actor_idx in actor_indices {
            snapshots.push(vm.snapshot_actor_scopes(actor_idx));
            match self.stage_actor_render(vm, actor_idx) {
                Ok(item) => staged.push(item),
                Err(err) => {
                    for snap in snapshots.into_iter().rev() {
                        vm.restore_actor_scopes(snap);
                    }
                    return Err(err);
                }
            }
        }
        Ok(staged)
    }

    fn stage_actor_render(
        &self,
        vm: &mut Vm,
        actor_idx: usize,
    ) -> Result<StagedActorRender, String> {
        let program = Arc::clone(&vm.program);
        let actor = &program.actors[actor_idx];
        if actor.headless {
            return Ok(StagedActorRender {
                actor_idx,
                surfaces: Vec::new(),
                live_scopes: IndexedSet::new(),
                ref_aliases: IndexedMap::new(),
                derived_evals: 0,
            });
        }
        let (mut derived_cache, mut derived_visiting) = vm.take_derived_cache(actor_idx);
        let mut budget = EvalBudget::default();
        let mut live_scopes = IndexedSet::new();
        let mut ref_aliases = IndexedMap::new();

        let surfaces_res: Result<Vec<Vec<DesiredNode>>, String> = if actor.surfaces.is_empty() {
            let mut locals = vec![("$path".to_owned(), Value::Text(String::new()))];
            let mut locals_snap: Option<Arc<[(String, Value)]>> = None;
            eval_nodes(
                vm,
                &self.dom_prefix,
                actor_idx,
                &actor.view,
                &mut locals,
                &mut locals_snap,
                "",
                "",
                "",
                "",
                false,
                false,
                &mut derived_cache,
                &mut derived_visiting,
                &mut budget,
                &mut live_scopes,
                &mut ref_aliases,
            )
            .map(|desired| vec![desired])
        } else {
            let mut desired_surfaces = Vec::with_capacity(actor.surfaces.len());
            let mut res = Ok(());
            for (surf_idx, (_slot_name, surface_nodes)) in actor.surfaces.iter().enumerate() {
                let mut surf_id_scope = String::with_capacity(8);
                surf_id_scope.push('s');
                push_u64(&mut surf_id_scope, surf_idx as u64);
                let mut surf_path = String::with_capacity(surf_id_scope.len() + 1);
                surf_path.push('/');
                surf_path.push_str(&surf_id_scope);
                let mut locals = vec![("$path".to_owned(), Value::Text(surf_path))];
                let mut locals_snap: Option<Arc<[(String, Value)]>> = None;
                match eval_nodes(
                    vm,
                    &self.dom_prefix,
                    actor_idx,
                    surface_nodes,
                    &mut locals,
                    &mut locals_snap,
                    "",
                    &surf_id_scope,
                    &surf_id_scope,
                    &surf_id_scope,
                    false,
                    false,
                    &mut derived_cache,
                    &mut derived_visiting,
                    &mut budget,
                    &mut live_scopes,
                    &mut ref_aliases,
                ) {
                    Ok(desired) => desired_surfaces.push(desired),
                    Err(err) => {
                        res = Err(err);
                        break;
                    }
                }
            }
            res.map(|()| desired_surfaces)
        };
        vm.restore_derived_cache(actor_idx, derived_cache, derived_visiting);
        let mut surfaces = surfaces_res?;
        if !ref_aliases.is_empty() {
            for desired in &mut surfaces {
                apply_ref_aliases(desired, &ref_aliases);
            }
        }
        Ok(StagedActorRender {
            actor_idx,
            surfaces,
            live_scopes,
            ref_aliases,
            derived_evals: budget.derived_evals,
        })
    }

    fn commit_staged_actor(
        &mut self,
        vm: &mut Vm,
        staged: StagedActorRender,
        patches: &mut Vec<PatchOp>,
    ) -> Result<(), String> {
        self.commit_staged_actor_inner(vm, staged, false, patches)
    }

    fn commit_staged_actor_inner(
        &mut self,
        vm: &mut Vm,
        staged: StagedActorRender,
        emit_mount_roots: bool,
        patches: &mut Vec<PatchOp>,
    ) -> Result<(), String> {
        let actor_idx = staged.actor_idx;
        if self.actor_trees[actor_idx].len() != staged.surfaces.len() {
            return Err("LAYOUT_MISMATCH".to_owned());
        }
        vm.actors[actor_idx].dirty = false;
        vm.actors[actor_idx].derived_evals_total = vm.actors[actor_idx]
            .derived_evals_total
            .saturating_add(staged.derived_evals);
        vm.prune_dead_scopes(actor_idx, &staged.live_scopes);
        vm.actors[actor_idx].ref_aliases = staged.ref_aliases;

        if staged.surfaces.is_empty() {
            return Ok(());
        }

        self.renders_total = self.renders_total.saturating_add(1);
        let actor_name = if emit_mount_roots {
            vm.program.actors[actor_idx].name.clone()
        } else {
            String::new()
        };
        let emitted_idx = self.emitted_actor_idx(actor_idx);
        for (surf_idx, desired) in staged.surfaces.into_iter().enumerate() {
            let root_id = self.actor_trees[actor_idx][surf_idx].root_id;
            if emit_mount_roots {
                match &self.actor_trees[actor_idx][surf_idx].slot_id {
                    None => {
                        patches.push(PatchOp::MountRoot {
                            root_id,
                            actor_idx: emitted_idx,
                            actor_name: actor_name.clone(),
                        });
                    }
                    Some(slot_id) => {
                        patches.push(PatchOp::MountSlotRoot {
                            root_id,
                            actor_idx: emitted_idx,
                            slot_id: slot_id.clone(),
                            actor_name: actor_name.clone(),
                        });
                    }
                }
            }
            let old_tree = std::mem::take(&mut self.actor_trees[actor_idx][surf_idx].nodes);
            let new_tree = self.diff_children(root_id, old_tree, desired, 0, patches)?;
            self.actor_trees[actor_idx][surf_idx].nodes = new_tree;
        }
        Ok(())
    }

    pub fn dispatch_event(
        &mut self,
        vm: &mut Vm,
        input: EventInput,
    ) -> Result<(u8, Vec<PatchOp>), i32> {
        vm.with_tx_turn(|vm| self.dispatch_event_inner(vm, input))
    }

    fn dispatch_event_inner(
        &mut self,
        vm: &mut Vm,
        input: EventInput,
    ) -> Result<(u8, Vec<PatchOp>), i32> {
        self.last_error = None;
        vm.clear_last_error();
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
                // A bound event has a single listener. Commit the edit before
                // evaluating any explicit handler, including its arguments.
                let edit = match &listener {
                    ListenerKind::FieldBind {
                        actor_idx,
                        field,
                        locals,
                    } => Some((*actor_idx, field, locals)),
                    ListenerKind::Action {
                        actor_idx,
                        field,
                        locals,
                        ..
                    } => field.as_deref().map(|field| (*actor_idx, field, locals)),
                };
                if let Some((actor_idx, field, locals)) = edit {
                    let new_val = match (&payload, field.property.as_str()) {
                        (
                            EventPayload::Input {
                                value,
                                number: Some(n),
                                ..
                            },
                            "value",
                        ) if !value.is_empty() && n.is_finite() => Value::Num(*n),
                        (EventPayload::Input { value, .. }, "value" | "selected") => {
                            Value::Text(value.clone())
                        }
                        (EventPayload::Input { checked, .. }, "checked") => Value::Bool(*checked),
                        _ => event_value(&payload, false, vm.program.value_profile),
                    };
                    let valid = field.scalar.as_ref().is_none_or(|name| {
                        new_val
                            .as_str()
                            .and_then(|value| {
                                vm.lookup_scalar(name)?
                                    .normalize_for(value, vm.program.value_profile)
                            })
                            .is_some()
                    });
                    if valid {
                        vm.assign_state_path(actor_idx, field.scope, locals, &field.path, new_val);
                        vm.flush_all_resources();
                        if let Some(err) = vm.take_last_error() {
                            let code = runtime_error_code(&err);
                            self.last_error = Some(err);
                            return Err(code);
                        }
                    } else {
                        // Web still delivers the input event with the prior model.
                        policy_flags |= crate::ir_bin::EVENT_INVALID_DRAFT;
                    }
                }
                if let ListenerKind::Action {
                    actor_idx,
                    field,
                    binding,
                    locals,
                    scope_tag,
                    is_textkeydown,
                } = listener
                {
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
                        if let Some(err) = vm.take_last_error() {
                            let code = runtime_error_code(&err);
                            self.last_error = Some(err);
                            return Err(code);
                        }
                    } else {
                        let composing = matches!(
                            &payload,
                            EventPayload::Key {
                                composing: true,
                                ..
                            }
                        );
                        let mut interaction =
                            event_value(&payload, is_textkeydown, vm.program.value_profile);
                        // A multiple select binds all keys but exposes the first
                        // selected value to the explicit input/change handler.
                        if field.is_some()
                            && let Value::List(keys) = &interaction
                        {
                            interaction = event_value(
                                &EventPayload::Input {
                                    value: keys
                                        .first()
                                        .map(Value::to_display_string)
                                        .unwrap_or_default(),
                                    checked: false,
                                    number: None,
                                },
                                false,
                                vm.program.value_profile,
                            );
                        }
                        if let Some(policy) = &binding.policy {
                            policy_flags |= match vm.eval_event_policy(
                                actor_idx,
                                policy,
                                &locals,
                                &interaction,
                                &scope_tag,
                                composing,
                            ) {
                                Ok(flags) => flags,
                                Err(e) => {
                                    let code = runtime_error_code(&e);
                                    self.last_error = Some(e);
                                    return Err(code);
                                }
                            };
                        }
                        let mut evaluated = Vec::with_capacity(binding.arguments.len());
                        for arg_expr in &binding.arguments {
                            let val = match vm.eval_expr_fresh(
                                actor_idx,
                                arg_expr,
                                &locals,
                                Some(&interaction),
                                &scope_tag,
                            ) {
                                Ok(v) => v,
                                Err(e) if is_fatal_view_error(&e) => {
                                    let code = runtime_error_code(&e);
                                    self.last_error = Some(e);
                                    return Err(code);
                                }
                                Err(_) => Value::Null,
                            };
                            evaluated.push(val);
                        }
                        vm.dispatch_action_in_scope(
                            actor_idx,
                            &binding.action,
                            evaluated,
                            (!scope_tag.is_empty()).then_some(scope_tag.as_str()),
                        );
                        if let Some(err) = vm.take_last_error() {
                            let code = runtime_error_code(&err);
                            self.last_error = Some(err);
                            return Err(code);
                        }
                        vm.flush_all_resources();
                        if let Some(err) = vm.take_last_error() {
                            let code = runtime_error_code(&err);
                            self.last_error = Some(err);
                            return Err(code);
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
                if let Some(err) = vm.take_last_error() {
                    let code = runtime_error_code(&err);
                    self.last_error = Some(err);
                    return Err(code);
                }
            }
        }
        let patches = self
            .try_render_dirty(vm)
            .map_err(|e| runtime_error_code(&e))?;
        Ok((policy_flags, patches))
    }

    fn mount_node(
        &mut self,
        parent_id: u32,
        desired: DesiredNode,
        before_id: u32,
        patches: &mut Vec<PatchOp>,
    ) -> Result<LiveNode, String> {
        match desired {
            DesiredNode::Text { text } => {
                let node_id = self.alloc_node_id()?;
                patches.push(PatchOp::CreateText {
                    node_id,
                    text: text.clone(),
                });
                patches.push(PatchOp::InsertChild {
                    parent_id,
                    child_id: node_id,
                    before_id,
                });
                Ok(LiveNode::Text { node_id, text })
            }
            DesiredNode::Element(el) => {
                let DesiredElement {
                    tag,
                    is_svg,
                    control_id,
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
                let node_id = self.alloc_node_id()?;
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
                if self.emit_control_ids_remaining > 0
                    && let Some(ref cid) = control_id
                {
                    patches.push(PatchOp::SetAttr {
                        node_id,
                        name: "data-wodget-cid".to_owned(),
                        value: cid.to_string(),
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
                    let lid = self.alloc_listener_id()?;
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
                let live_children = self.mount_children(node_id, children, 0, patches)?;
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
                    let lid = self.alloc_listener_id()?;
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
                Ok(LiveNode::Element {
                    node_id,
                    tag,
                    is_svg,
                    control_id,
                    attrs,
                    props,
                    listeners: live_listeners,
                    dialog_open,
                    popover_open,
                    observe_snapshot,
                    host: live_host,
                    children: live_children,
                })
            }
            DesiredNode::If { taken, children } => {
                let live_children = self.mount_children(parent_id, children, before_id, patches)?;
                Ok(LiveNode::If {
                    taken,
                    children: live_children,
                })
            }
            DesiredNode::Group { children } => {
                let live_children = self.mount_children(parent_id, children, before_id, patches)?;
                Ok(LiveNode::Group {
                    children: live_children,
                })
            }
            DesiredNode::Each { rows } => {
                let mut live_rows = Vec::with_capacity(rows.len());
                for (key, nodes) in rows {
                    let live = self.mount_children(parent_id, nodes, before_id, patches)?;
                    live_rows.push((key, live));
                }
                Ok(LiveNode::Each { rows: live_rows })
            }
        }
    }

    fn mount_children(
        &mut self,
        parent_id: u32,
        desired: Vec<DesiredNode>,
        after_id: u32,
        patches: &mut Vec<PatchOp>,
    ) -> Result<Vec<LiveNode>, String> {
        let mut live_nodes = Vec::with_capacity(desired.len());
        for node in desired {
            let live = self.mount_node(parent_id, node, after_id, patches)?;
            live_nodes.push(live);
        }
        Ok(live_nodes)
    }

    fn hydrate_children(
        &mut self,
        parent_id: u32,
        desired: Vec<DesiredNode>,
        child_index: &mut u32,
        prev_was_nonempty_text: &mut bool,
        patches: &mut Vec<PatchOp>,
    ) -> Result<Vec<LiveNode>, String> {
        let mut live_nodes = Vec::with_capacity(desired.len());
        for node in desired {
            let live = self.hydrate_node(
                parent_id,
                node,
                child_index,
                prev_was_nonempty_text,
                patches,
            )?;
            live_nodes.push(live);
        }
        Ok(live_nodes)
    }

    fn hydrate_node(
        &mut self,
        parent_id: u32,
        desired: DesiredNode,
        child_index: &mut u32,
        prev_was_nonempty_text: &mut bool,
        patches: &mut Vec<PatchOp>,
    ) -> Result<LiveNode, String> {
        match desired {
            DesiredNode::Text { text } => {
                let node_id = self.alloc_node_id()?;
                if text.is_empty() {
                    patches.push(PatchOp::BindNode {
                        node_id,
                        parent_id,
                        child_index: *child_index,
                        kind: BIND_EMPTY_TEXT,
                        tag: String::new(),
                        expected_child_count: 0,
                    });
                    *child_index = child_index.saturating_add(1);
                    *prev_was_nonempty_text = false;
                } else {
                    if *prev_was_nonempty_text {
                        // Skip the `<!--wt-->` comment separator emitted by `ssr.rs`.
                        *child_index = child_index.saturating_add(1);
                    }
                    let expected_text = if text.contains('\0') {
                        text.replace('\0', "\u{FFFD}")
                    } else {
                        text.clone()
                    };
                    patches.push(PatchOp::BindNode {
                        node_id,
                        parent_id,
                        child_index: *child_index,
                        kind: BIND_TEXT,
                        tag: expected_text,
                        expected_child_count: 0,
                    });
                    *child_index = child_index.saturating_add(1);
                    *prev_was_nonempty_text = true;
                }
                Ok(LiveNode::Text { node_id, text })
            }
            DesiredNode::Element(el) => {
                let DesiredElement {
                    tag,
                    is_svg,
                    control_id,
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
                let node_id = self.alloc_node_id()?;
                let is_textarea = !is_svg && tag.eq_ignore_ascii_case("textarea");
                let is_void = !is_svg && crate::ssr::is_void_element(&tag);
                let bind_node_pos = patches.len();
                patches.push(PatchOp::BindNode {
                    node_id,
                    parent_id,
                    child_index: *child_index,
                    kind: if is_svg { BIND_SVG } else { BIND_ELEMENT },
                    tag: tag.clone(),
                    expected_child_count: if is_textarea { u32::MAX } else { 0 },
                });
                *child_index = child_index.saturating_add(1);
                *prev_was_nonempty_text = false;

                let has_external_op = attrs
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("data-external-op"));
                for (name, value) in &attrs {
                    let needs_hydrate_attr = matches!(
                        name.as_str(),
                        "style"
                            | "native:range"
                            | "indeterminate"
                            | "data-drag-source"
                            | "data-drag-target"
                            | "data-route-op"
                            | "data-route-arg"
                            | "data-external-op"
                    ) || (has_external_op
                        && name.eq_ignore_ascii_case("href"));
                    if needs_hydrate_attr {
                        patches.push(PatchOp::SetAttr {
                            node_id,
                            name: name.clone(),
                            value: value.clone(),
                        });
                    }
                }

                let mut live_listeners = FlatMap::new();
                for pl in listeners {
                    let lid = self.alloc_listener_id()?;
                    self.listeners.insert(lid, pl.kind);
                    patches.push(PatchOp::SetEventListener {
                        node_id,
                        event_name: pl.event_name.clone(),
                        listener_id: lid,
                        policy_flags: pl.policy_flags,
                    });
                    live_listeners.insert(pl.event_name, (lid, pl.policy_flags));
                }
                if !is_svg
                    && tag.eq_ignore_ascii_case("img")
                    && let Some((_, src_val)) =
                        attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("src"))
                {
                    patches.push(PatchOp::SetAttr {
                        node_id,
                        name: "src".to_owned(),
                        value: src_val.clone(),
                    });
                }
                if let Some(d) = drag {
                    if let Some(src) = d.source {
                        self.drag_sources.insert(node_id, src);
                    }
                    if let Some(tgt) = d.target {
                        self.drag_targets.insert(node_id, tgt);
                    }
                }

                let skip_children = is_void || is_textarea;
                let live_children = if skip_children {
                    Vec::new()
                } else {
                    let mut inner_idx: u32 = 0;
                    let mut inner_prev_text = false;
                    let bound = self.hydrate_children(
                        node_id,
                        children,
                        &mut inner_idx,
                        &mut inner_prev_text,
                        patches,
                    )?;
                    if let PatchOp::BindNode {
                        expected_child_count,
                        ..
                    } = &mut patches[bind_node_pos]
                    {
                        *expected_child_count = inner_idx;
                    }
                    bound
                };

                if !is_svg
                    && (tag.eq_ignore_ascii_case("select") || is_textarea)
                    && let Some(val_prop) = props.get(&PropKey::Value)
                {
                    patches.push(PatchOp::SetProp {
                        node_id,
                        prop: val_prop.clone(),
                    });
                }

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
                    let lid = self.alloc_listener_id()?;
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
                let observe_snapshot = observe.map(|obs| obs.snapshot);

                Ok(LiveNode::Element {
                    node_id,
                    tag,
                    is_svg,
                    control_id,
                    attrs,
                    props,
                    listeners: live_listeners,
                    dialog_open,
                    popover_open,
                    observe_snapshot,
                    host: live_host,
                    children: live_children,
                })
            }
            DesiredNode::If { taken, children } => {
                let live_children = self.hydrate_children(
                    parent_id,
                    children,
                    child_index,
                    prev_was_nonempty_text,
                    patches,
                )?;
                Ok(LiveNode::If {
                    taken,
                    children: live_children,
                })
            }
            DesiredNode::Group { children } => {
                let live_children = self.hydrate_children(
                    parent_id,
                    children,
                    child_index,
                    prev_was_nonempty_text,
                    patches,
                )?;
                Ok(LiveNode::Group {
                    children: live_children,
                })
            }
            DesiredNode::Each { rows } => {
                let mut live_rows = Vec::with_capacity(rows.len());
                for (key, nodes) in rows {
                    let live = self.hydrate_children(
                        parent_id,
                        nodes,
                        child_index,
                        prev_was_nonempty_text,
                        patches,
                    )?;
                    live_rows.push((key, live));
                }
                Ok(LiveNode::Each { rows: live_rows })
            }
        }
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
    ) -> Result<Vec<LiveNode>, String> {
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

        let live_tail = self.mount_children(parent_id, new_tail, after_id, patches)?;
        let mut anchor = first_dom_id_slice(&live_tail).unwrap_or(after_id);

        let mut rev_head = Vec::with_capacity(common);
        for new_node in new_common.into_iter().rev() {
            let old_node = old_common.pop().expect("common len matches");
            let live = self.diff_node(parent_id, old_node, new_node, anchor, patches)?;
            if let Some(first) = live.first_dom_id() {
                anchor = first;
            }
            rev_head.push(live);
        }
        rev_head.reverse();
        rev_head.extend(live_tail);
        Ok(rev_head)
    }

    fn diff_node(
        &mut self,
        parent_id: u32,
        old: LiveNode,
        new: DesiredNode,
        after_id: u32,
        patches: &mut Vec<PatchOp>,
    ) -> Result<LiveNode, String> {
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
                Ok(LiveNode::Text {
                    node_id,
                    text: new_text,
                })
            }
            (
                LiveNode::Element {
                    node_id,
                    tag: old_tag,
                    is_svg: old_svg,
                    control_id: _,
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
                    control_id: new_control_id,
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
                        let lid = self.alloc_listener_id()?;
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
                    self.diff_children(node_id, old_children, new_children, 0, patches)?;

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
                        let lid = self.alloc_listener_id()?;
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

                Ok(LiveNode::Element {
                    node_id,
                    tag: new_tag,
                    is_svg: new_svg,
                    control_id: new_control_id,
                    attrs: new_attrs,
                    props: new_props,
                    listeners: live_listeners,
                    dialog_open: new_dialog,
                    popover_open: new_popover,
                    observe_snapshot,
                    host: live_host,
                    children: live_children,
                })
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
                    self.diff_children(parent_id, old_children, new_children, after_id, patches)?
                } else {
                    for c in old_children {
                        self.remove_node(c, patches);
                    }
                    self.mount_children(parent_id, new_children, after_id, patches)?
                };
                Ok(LiveNode::If {
                    taken: new_taken,
                    children: live_children,
                })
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
                    self.diff_children(parent_id, old_children, new_children, after_id, patches)?;
                Ok(LiveNode::Group {
                    children: live_children,
                })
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
                            self.diff_children(parent_id, old_row, desired_row, anchor, patches)?;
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
                        self.mount_children(parent_id, desired_row, anchor, patches)?
                    };
                    if let Some(first) = first_dom_id_slice(&live_row) {
                        anchor = first;
                    }
                    rev_live_rows.push((key, live_row));
                }
                rev_live_rows.reverse();
                Ok(LiveNode::Each {
                    rows: rev_live_rows,
                })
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
    dom_prefix: &str,
    actor_idx: usize,
    nodes: &[Node],
    locals: &mut Vec<(String, Value)>,
    locals_snap: &mut Option<Arc<[(String, Value)]>>,
    scope_tag: &str,
    id_scope: &str,
    radio_scope: &str,
    tree_path: &str,
    in_svg: bool,
    drag_disabled: bool,
    derived_cache: &mut [Option<Value>],
    derived_visiting: &mut [bool],
    budget: &mut EvalBudget,
    live_scopes: &mut IndexedSet<String>,
    ref_aliases: &mut IndexedMap<String, String>,
) -> Result<Vec<DesiredNode>, String> {
    let mut out = Vec::with_capacity(nodes.len());
    for (idx, node) in nodes.iter().enumerate() {
        out.push(eval_node(
            vm,
            dom_prefix,
            actor_idx,
            node,
            idx,
            locals,
            locals_snap,
            scope_tag,
            id_scope,
            radio_scope,
            tree_path,
            in_svg,
            drag_disabled,
            derived_cache,
            derived_visiting,
            budget,
            live_scopes,
            ref_aliases,
        )?);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn eval_node(
    vm: &mut Vm,
    dom_prefix: &str,
    actor_idx: usize,
    node: &Node,
    sibling_idx: usize,
    locals: &mut Vec<(String, Value)>,
    locals_snap: &mut Option<Arc<[(String, Value)]>>,
    scope_tag: &str,
    id_scope: &str,
    radio_scope: &str,
    tree_path: &str,
    in_svg: bool,
    drag_disabled: bool,
    derived_cache: &mut [Option<Value>],
    derived_visiting: &mut [bool],
    budget: &mut EvalBudget,
    live_scopes: &mut IndexedSet<String>,
    ref_aliases: &mut IndexedMap<String, String>,
) -> Result<DesiredNode, String> {
    let emitted_actor_idx = vm.emitted_actor_idx(actor_idx) as usize;
    match node {
        Node::Text { value } => {
            let text = match vm.eval_expr(
                actor_idx,
                value,
                locals,
                None,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                0,
            ) {
                Ok(v) => v.to_display_string(),
                Err(e) if is_fatal_view_error(&e) => return Err(e),
                Err(_) => String::new(),
            };
            Ok(DesiredNode::Text { text })
        }
        Node::Element {
            tag,
            attributes,
            binding,
            events,
            dynamic,
            children,
        } => {
            let is_svg_tag_name = is_svg_element_tag(tag.as_str());
            let is_svg = tag == "svg" || (in_svg && is_svg_tag_name);
            let validate_svg_attrs = is_svg || is_svg_tag_name;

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
                        attrs.insert(
                            "data-anchor".to_owned(),
                            scope_local_id_list(dom_prefix, emitted_actor_idx, id_scope, v),
                        );
                    }
                    "id" | "for" | "aria-labelledby" | "aria-describedby" => {
                        attrs.insert(
                            k.clone(),
                            scope_local_id_list(dom_prefix, emitted_actor_idx, id_scope, v),
                        );
                    }
                    "clip-path" | "marker-start" | "marker-mid" | "marker-end"
                        if validate_svg_attrs =>
                    {
                        if let Some(rewritten) =
                            rewrite_static_svg_url_ref(dom_prefix, emitted_actor_idx, id_scope, v)
                        {
                            attrs.insert(k.clone(), rewritten);
                        } else {
                            return Err("VALUE_REJECTED".to_owned());
                        }
                    }
                    "fill" | "stroke" if validate_svg_attrs => {
                        let trimmed = v.trim_start();
                        if let Some(rewritten) =
                            rewrite_static_svg_url_ref(dom_prefix, emitted_actor_idx, id_scope, v)
                        {
                            attrs.insert(k.clone(), rewritten);
                        } else if trimmed
                            .as_bytes()
                            .get(..4)
                            .is_some_and(|b| b.eq_ignore_ascii_case(b"url("))
                        {
                            return Err("VALUE_REJECTED".to_owned());
                        } else if is_valid_local_paint(v) {
                            attrs.insert(k.clone(), v.clone());
                        } else {
                            return Err("VALUE_REJECTED".to_owned());
                        }
                    }
                    "stop-color" if validate_svg_attrs => {
                        if is_valid_local_paint(v) {
                            attrs.insert(k.clone(), v.clone());
                        } else {
                            return Err("VALUE_REJECTED".to_owned());
                        }
                    }
                    _ if k.eq_ignore_ascii_case("style")
                        || (k.len() >= 6 && k.as_bytes()[..6].eq_ignore_ascii_case(b"style:")) =>
                    {
                        return Err("VALUE_REJECTED".to_owned());
                    }
                    _ => {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }

            let mut is_disabled = false;

            for (k, expr) in dynamic {
                let val = match vm.eval_expr(
                    actor_idx,
                    expr,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                ) {
                    Ok(v) => v,
                    Err(e) if is_fatal_view_error(&e) => return Err(e),
                    Err(_) => Value::Null,
                };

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
                    "value"
                        if !is_svg
                            && (tag.eq_ignore_ascii_case("input")
                                || tag.eq_ignore_ascii_case("textarea")
                                || tag.eq_ignore_ascii_case("select")) =>
                    {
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
                        let Some(param) = vm.style_param(var_name) else {
                            return Err("VALUE_REJECTED".to_owned());
                        };
                        let Some(n) = val.as_num() else {
                            return Err("VALUE_REJECTED".to_owned());
                        };
                        if !n.is_finite() || n < param.min || n > param.max {
                            return Err("VALUE_REJECTED".to_owned());
                        }
                        if param.unit == "fr" && n < 0.0 {
                            return Err("VALUE_REJECTED".to_owned());
                        }
                        let mut decl = String::with_capacity(var_name.len() + 16);
                        decl.push_str(var_name);
                        decl.push(':');
                        decl.push_str(&format_js_number(n));
                        decl.push_str(&param.unit);
                        style_vars.push(decl);
                    }
                    other
                        if other.eq_ignore_ascii_case("style")
                            || (other.len() >= 6
                                && other.as_bytes()[..6].eq_ignore_ascii_case(b"style:")) =>
                    {
                        return Err("VALUE_REJECTED".to_owned());
                    }
                    _ => {
                        if validate_svg_attrs && is_validated_svg_attr(k.as_str()) {
                            let validated = validate_dynamic_svg_attr(k.as_str(), &val)
                                .map_err(str::to_owned)?;
                            attrs.insert(k.clone(), validated);
                        } else if !val.is_null() {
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

            let mut pending_observe = None;

            for (ev_name, ev_binding) in events {
                if ev_name == "observe" {
                    let mut obs_args = Vec::with_capacity(ev_binding.arguments.len());
                    for arg_expr in &ev_binding.arguments {
                        let v = match vm.eval_expr(
                            actor_idx,
                            arg_expr,
                            locals,
                            None,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            0,
                        ) {
                            Ok(val) => val,
                            Err(e) if is_fatal_view_error(&e) => return Err(e),
                            Err(_) => Value::Null,
                        };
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
                    if !expr_uses_interaction(prevent_expr) {
                        match vm.eval_expr(
                            actor_idx,
                            prevent_expr,
                            locals,
                            None,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            0,
                        ) {
                            Ok(v) if v.as_bool().unwrap_or(false) => {
                                flags |= POLICY_PREVENT_DEFAULT;
                            }
                            Ok(_) => {}
                            Err(e) if is_fatal_view_error(&e) => return Err(e),
                            Err(_) => {}
                        }
                    }
                    if !expr_uses_interaction(stop_expr) {
                        match vm.eval_expr(
                            actor_idx,
                            stop_expr,
                            locals,
                            None,
                            scope_tag,
                            derived_cache,
                            derived_visiting,
                            budget,
                            0,
                        ) {
                            Ok(v) if v.as_bool().unwrap_or(false) => {
                                flags |= crate::ir_bin::POLICY_STOP_PROPAGATION;
                            }
                            Ok(_) => {}
                            Err(e) if is_fatal_view_error(&e) => return Err(e),
                            Err(_) => {}
                        }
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
                        field: None,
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
                scalar,
                path,
                value,
            }) = binding
            {
                let cur_val = match vm.eval_expr(
                    actor_idx,
                    value,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                ) {
                    Ok(val) => val,
                    Err(e) if is_fatal_view_error(&e) => return Err(e),
                    Err(_) => Value::Null,
                };
                // Keep the full input record for a numeric handler. The
                // binding-only transport would reduce it to a JSON number.
                let numeric = tag.eq_ignore_ascii_case("input")
                    && attrs.iter().any(|(k, v)| {
                        k.eq_ignore_ascii_case("type")
                            && (v.eq_ignore_ascii_case("number") || v.eq_ignore_ascii_case("range"))
                    });
                let mut bind = |event: &str| {
                    let edit = BoundField {
                        scope: expr_state_scope(value),
                        property: property.clone(),
                        scalar: scalar.clone(),
                        path: path.clone(),
                    };
                    if let Some(listener) =
                        pending_listeners.iter_mut().find(|l| l.event_name == event)
                        && let ListenerKind::Action { field, .. } = &mut listener.kind
                    {
                        if !numeric {
                            listener.policy_flags |= POLICY_INPUT_BINDING;
                        }
                        *field = Some(Box::new(edit));
                    } else {
                        pending_listeners.push(PendingListener {
                            event_name: event.to_owned(),
                            policy_flags: POLICY_INPUT_BINDING,
                            kind: ListenerKind::FieldBind {
                                actor_idx,
                                field: edit,
                                locals: snapshot_locals(locals, locals_snap),
                            },
                        });
                    }
                };
                if property == "checked" {
                    props.insert(
                        PropKey::Checked,
                        PropValue::Checked(cur_val.as_bool().unwrap_or(false)),
                    );
                    bind("change");
                } else if property == "selected"
                    && !is_svg
                    && tag.eq_ignore_ascii_case("input")
                    && attrs.iter().any(|(k, v)| {
                        k.eq_ignore_ascii_case("type") && v.eq_ignore_ascii_case("radio")
                    })
                {
                    let group_val = attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("group"))
                        .map(|(_, v)| v.clone());
                    let has_name = attrs.iter().any(|(k, _)| k.eq_ignore_ascii_case("name"));
                    if let Some(group_val) = group_val
                        && !has_name
                    {
                        attrs.insert(
                            "name".to_owned(),
                            scope_local_id(dom_prefix, emitted_actor_idx, radio_scope, &group_val),
                        );
                    }
                    let opt_val = attrs
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("option"))
                        .map(|(_, v)| v.clone())
                        .unwrap_or_default();
                    attrs.insert("value".to_owned(), opt_val.clone());
                    let is_checked = !cur_val.is_null() && cur_val.to_display_string() == opt_val;
                    props.insert(PropKey::Checked, PropValue::Checked(is_checked));
                    bind("input");
                } else {
                    let s = if cur_val.is_null() {
                        String::new()
                    } else {
                        cur_val.to_display_string()
                    };
                    props.insert(PropKey::Value, PropValue::Value(s));
                    let bind_ev = if !is_svg && tag.eq_ignore_ascii_case("select") {
                        "change"
                    } else {
                        "input"
                    };
                    bind(bind_ev);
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

            let elem_tree_path = push_tree_segment(tree_path, 'n', sibling_idx as u64);
            let control_id =
                build_control_id(emitted_actor_idx, &elem_tree_path, tag, is_svg, &attrs);
            let child_radio_scope = if !is_svg && tag.eq_ignore_ascii_case("form") {
                elem_tree_path.as_str()
            } else {
                radio_scope
            };
            let child_desired = eval_nodes(
                vm,
                dom_prefix,
                actor_idx,
                children,
                locals,
                locals_snap,
                scope_tag,
                id_scope,
                child_radio_scope,
                &elem_tree_path,
                is_svg,
                local_drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            )?;

            Ok(DesiredNode::Element(Box::new(DesiredElement {
                tag: tag.clone(),
                is_svg,
                control_id,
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
            })))
        }
        Node::If { condition, yes, no } => {
            let taken = match vm.eval_expr(
                actor_idx,
                condition,
                locals,
                None,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                0,
            ) {
                Ok(v) => v.as_bool().unwrap_or(false),
                Err(e) if is_fatal_view_error(&e) => return Err(e),
                Err(_) => false,
            };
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
            let mut branch_tree_path = push_tree_segment(tree_path, 'i', sibling_idx as u64);
            branch_tree_path.push(':');
            branch_tree_path.push(if taken { '1' } else { '0' });
            live_scopes.insert(branch_path.clone());
            vm.ensure_scope_mounted(actor_idx, &branch_path);
            if let Some(err) = vm.take_last_error() {
                return Err(err);
            }
            let saved = locals.len();
            locals.push(("$path".to_owned(), Value::Text(branch_path.clone())));
            let mut branch_snap: Option<Arc<[(String, Value)]>> = None;
            let branch = if taken { yes } else { no };
            let children = eval_nodes(
                vm,
                dom_prefix,
                actor_idx,
                branch,
                locals,
                &mut branch_snap,
                &branch_path,
                id_scope,
                radio_scope,
                &branch_tree_path,
                in_svg,
                drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            );
            locals.truncate(saved);
            Ok(DesiredNode::If {
                taken,
                children: children?,
            })
        }
        Node::Each {
            items,
            name,
            key,
            children,
        } => {
            let list_val = match vm.eval_expr(
                actor_idx,
                items,
                locals,
                None,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                0,
            ) {
                Ok(v) => v,
                Err(e) if is_fatal_view_error(&e) => return Err(e),
                Err(_) => Value::list(Vec::new()),
            };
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
                let key_val = match vm.eval_expr(
                    actor_idx,
                    key,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                ) {
                    Ok(v) => v.to_display_string(),
                    Err(e) if is_fatal_view_error(&e) => {
                        locals.truncate(saved);
                        return Err(e);
                    }
                    Err(_) => String::new(),
                };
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
                let mut row_tree_path = push_tree_segment(tree_path, 'e', sibling_idx as u64);
                row_tree_path.push(':');
                for &b in key_val.as_bytes() {
                    if b.is_ascii_alphanumeric() {
                        row_tree_path.push(b as char);
                    } else {
                        const HEX: &[u8; 16] = b"0123456789abcdef";
                        row_tree_path.push('_');
                        row_tree_path.push(HEX[(b >> 4) as usize] as char);
                        row_tree_path.push(HEX[(b & 0x0f) as usize] as char);
                    }
                }
                live_scopes.insert(row_path.clone());
                vm.ensure_scope_mounted(actor_idx, &row_path);
                if let Some(err) = vm.take_last_error() {
                    locals.truncate(saved);
                    return Err(err);
                }
                locals.push(("$path".to_owned(), Value::Text(row_path.clone())));
                let mut row_snap: Option<Arc<[(String, Value)]>> = None;
                let row_children = eval_nodes(
                    vm,
                    dom_prefix,
                    actor_idx,
                    children,
                    locals,
                    &mut row_snap,
                    &row_path,
                    &row_tree_path,
                    radio_scope,
                    &row_tree_path,
                    in_svg,
                    drag_disabled,
                    derived_cache,
                    derived_visiting,
                    budget,
                    live_scopes,
                    ref_aliases,
                );
                locals.truncate(saved);
                rows.push((key_val, row_children?));
            }
            Ok(DesiredNode::Each { rows })
        }
        Node::Fragment { children } => {
            let frag_tree_path = push_tree_segment(tree_path, 'f', sibling_idx as u64);
            Ok(DesiredNode::Group {
                children: eval_nodes(
                    vm,
                    dom_prefix,
                    actor_idx,
                    children,
                    locals,
                    locals_snap,
                    scope_tag,
                    &frag_tree_path,
                    radio_scope,
                    &frag_tree_path,
                    in_svg,
                    drag_disabled,
                    derived_cache,
                    derived_visiting,
                    budget,
                    live_scopes,
                    ref_aliases,
                )?,
            })
        }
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
            let child_tree_path = push_tree_segment(tree_path, 'c', u64::from(*instance));
            live_scopes.insert(scope_path.clone());
            vm.ensure_scope_initialized(actor_idx, *instance, &scope_path);
            if let Some(err) = vm.take_last_error() {
                return Err(err);
            }

            let saved = locals.len();
            let mut evaluated_consumers = Vec::with_capacity(reference_aliases.len());
            for (consumer_expr, _) in reference_aliases {
                let c = match vm.eval_expr(
                    actor_idx,
                    consumer_expr,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                ) {
                    Ok(v) => v.as_str().map(str::to_owned),
                    Err(e) if is_fatal_view_error(&e) => {
                        locals.truncate(saved);
                        return Err(e);
                    }
                    Err(_) => None,
                };
                evaluated_consumers.push(c);
            }
            locals.push(("$path".to_owned(), Value::Text(scope_path.clone())));
            let mut scope_var = String::with_capacity(12);
            scope_var.push_str("$scope");
            push_u64(&mut scope_var, u64::from(*instance));
            locals.push((scope_var, Value::Text(scope_path.clone())));
            for (c, (_, exported_expr)) in evaluated_consumers.into_iter().zip(reference_aliases) {
                let e = match vm.eval_expr(
                    actor_idx,
                    exported_expr,
                    locals,
                    None,
                    &scope_path,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                ) {
                    Ok(v) => v.as_str().map(str::to_owned),
                    Err(e) if is_fatal_view_error(&e) => {
                        locals.truncate(saved);
                        return Err(e);
                    }
                    Err(_) => None,
                };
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
                dom_prefix,
                actor_idx,
                children,
                locals,
                &mut scope_snap,
                &scope_path,
                &child_tree_path,
                &child_tree_path,
                &child_tree_path,
                in_svg,
                drag_disabled,
                derived_cache,
                derived_visiting,
                budget,
                live_scopes,
                ref_aliases,
            );
            locals.truncate(saved);
            Ok(DesiredNode::Group {
                children: rendered?,
            })
        }
        Node::Slot { fallback, .. } => {
            let slot_tree_path = push_tree_segment(tree_path, 's', sibling_idx as u64);
            Ok(DesiredNode::Group {
                children: eval_nodes(
                    vm,
                    dom_prefix,
                    actor_idx,
                    fallback,
                    locals,
                    locals_snap,
                    scope_tag,
                    id_scope,
                    radio_scope,
                    &slot_tree_path,
                    in_svg,
                    drag_disabled,
                    derived_cache,
                    derived_visiting,
                    budget,
                    live_scopes,
                    ref_aliases,
                )?,
            })
        }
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
                match k.as_str() {
                    "id" | "for" | "aria-labelledby" | "aria-describedby" => {
                        attrs.insert(
                            k.clone(),
                            scope_local_id_list(dom_prefix, emitted_actor_idx, id_scope, v),
                        );
                    }
                    "anchor" => {
                        attrs.insert(
                            "data-anchor".to_owned(),
                            scope_local_id_list(dom_prefix, emitted_actor_idx, id_scope, v),
                        );
                    }
                    _ if k.eq_ignore_ascii_case("style")
                        || (k.len() >= 6 && k.as_bytes()[..6].eq_ignore_ascii_case(b"style:")) =>
                    {
                        return Err("VALUE_REJECTED".to_owned());
                    }
                    _ => {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }
            if let Some(ref_expr) = reference {
                let ref_val = match vm.eval_expr(
                    actor_idx,
                    ref_expr,
                    locals,
                    None,
                    scope_tag,
                    derived_cache,
                    derived_visiting,
                    budget,
                    0,
                ) {
                    Ok(v) => v,
                    Err(e) if is_fatal_view_error(&e) => return Err(e),
                    Err(_) => Value::Null,
                };
                if let Value::Text(id) = ref_val
                    && !id.is_empty()
                {
                    attrs.insert("id".to_owned(), id);
                }
            }
            let arg_val = match vm.eval_expr(
                actor_idx,
                argument,
                locals,
                None,
                scope_tag,
                derived_cache,
                derived_visiting,
                budget,
                0,
            ) {
                Ok(v) => v,
                Err(e) if is_fatal_view_error(&e) => return Err(e),
                Err(_) => Value::Null,
            };
            let arg_json = arg_val.to_json_string();
            Ok(DesiredNode::Element(Box::new(DesiredElement {
                tag: "div".to_owned(),
                is_svg: false,
                control_id: None,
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
                        field: None,
                        actor_idx,
                        binding: event.clone(),
                        locals: snapshot_locals(locals, locals_snap),
                        scope_tag: scope_tag.to_owned(),
                        is_textkeydown: false,
                    },
                }),
                drag: None,
                children: Vec::new(),
            })))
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

const MAX_SVG_ATTR_BYTES: usize = 4096;
const MAX_STROKE_DASHARRAY_ITEMS: usize = 32;
const MAX_SVG_TRANSFORM_OPS: usize = 8;

fn is_svg_element_tag(tag: &str) -> bool {
    matches!(
        tag,
        "svg"
            | "g"
            | "circle"
            | "rect"
            | "ellipse"
            | "line"
            | "path"
            | "text"
            | "tspan"
            | "polyline"
            | "polygon"
            | "defs"
            | "linearGradient"
            | "radialGradient"
            | "stop"
            | "clipPath"
            | "marker"
    )
}

fn build_control_id(
    actor_idx: usize,
    elem_tree_path: &str,
    tag: &str,
    is_svg: bool,
    attrs: &FlatMap<String, String>,
) -> Option<Box<str>> {
    if is_svg {
        return None;
    }
    let is_input = tag.eq_ignore_ascii_case("input");
    let is_control =
        is_input || tag.eq_ignore_ascii_case("textarea") || tag.eq_ignore_ascii_case("select");
    if !is_control {
        return None;
    }
    let input_type_owned = if is_input {
        Some(
            attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("type"))
                .map(|(_, v)| v.to_ascii_lowercase())
                .unwrap_or_else(|| "text".to_owned()),
        )
    } else {
        None
    };
    let is_radio = input_type_owned.as_deref() == Some("radio");
    let radio_name = if is_radio {
        attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("group"))
            .or_else(|| attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("name")))
            .map(|(_, v)| v.as_str())
    } else {
        None
    };
    let radio_value = if is_radio {
        attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("option"))
            .or_else(|| attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("value")))
            .map(|(_, v)| v.as_str())
    } else {
        None
    };
    let elem_id = attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("id"))
        .map(|(_, v)| v.as_str())
        .filter(|id| !id.is_empty());
    let mut cid = String::with_capacity(
        elem_tree_path
            .len()
            .min(wodget_dom_vocab::MAX_CID_BYTES)
            .saturating_add(32),
    );
    let _ = wodget_dom_vocab::encode_control_id_into(
        &mut cid,
        actor_idx,
        elem_tree_path,
        input_type_owned.as_deref(),
        radio_name,
        radio_value,
        elem_id,
    );
    Some(cid.into_boxed_str())
}

fn push_tree_segment(base: &str, kind: char, index: u64) -> String {
    let mut out = String::with_capacity(base.len() + 12);
    if !base.is_empty() {
        out.push_str(base);
        out.push('/');
    }
    out.push(kind);
    push_u64(&mut out, index);
    out
}

fn is_fatal_view_error(err: &str) -> bool {
    crate::vm::is_fatal_runtime_error(err)
}

fn scope_local_id(dom_prefix: &str, actor_idx: usize, id_scope: &str, id: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(dom_prefix.len() + 9 + id_scope.len() + id.len());
    if !dom_prefix.is_empty() {
        out.push_str(dom_prefix);
        out.push('-');
    }
    out.push_str("w-");
    push_u64(&mut out, actor_idx as u64);
    out.push('-');
    for &b in id_scope.as_bytes() {
        if b.is_ascii_alphanumeric() {
            out.push(b as char);
        } else {
            out.push('_');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out.push('-');
    out.push_str(id);
    out
}

fn scope_local_id_list(dom_prefix: &str, actor_idx: usize, id_scope: &str, raw: &str) -> String {
    let mut out = String::new();
    for (i, tok) in raw.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&scope_local_id(dom_prefix, actor_idx, id_scope, tok));
    }
    out
}

pub(crate) fn is_svg_id_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn rewrite_static_svg_url_ref(
    dom_prefix: &str,
    actor_idx: usize,
    id_scope: &str,
    raw: &str,
) -> Option<String> {
    let id = raw.strip_prefix("url(#")?.strip_suffix(')')?;
    if !is_svg_id_ident(id) {
        return None;
    }
    let scoped = scope_local_id(dom_prefix, actor_idx, id_scope, id);
    let mut out = String::with_capacity(6 + scoped.len());
    out.push_str("url(#");
    out.push_str(&scoped);
    out.push(')');
    Some(out)
}

fn is_validated_svg_attr(name: &str) -> bool {
    matches!(
        name,
        "rx" | "ry"
            | "dx"
            | "dy"
            | "stroke-dashoffset"
            | "x1"
            | "y1"
            | "x2"
            | "y2"
            | "cx"
            | "cy"
            | "r"
            | "fx"
            | "fy"
            | "width"
            | "height"
            | "x"
            | "y"
            | "stroke-width"
            | "opacity"
            | "fill-opacity"
            | "stroke-opacity"
            | "offset"
            | "stop-opacity"
            | "stroke-dasharray"
            | "dominant-baseline"
            | "text-anchor"
            | "pointer-events"
            | "fill"
            | "stroke"
            | "stop-color"
            | "transform"
            | "d"
            | "points"
            | "viewBox"
            | "clip-path"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
    )
}

/// Validates a dynamic SVG attribute value before DOM emission, failing closed
/// with `Err("VALUE_REJECTED")` on any grammar, type, or range violation.
pub fn validate_dynamic_svg_attr(name: &str, val: &Value) -> Result<String, &'static str> {
    match name {
        "rx" | "ry" => match val.as_num() {
            Some(n) if n.is_finite() && n >= 0.0 => Ok(format_js_number(n)),
            _ => Err("VALUE_REJECTED"),
        },
        "dx" | "dy" | "stroke-dashoffset" | "x1" | "y1" | "x2" | "y2" | "cx" | "cy" | "r"
        | "fx" | "fy" | "width" | "height" | "x" | "y" | "stroke-width" => match val.as_num() {
            Some(n) if n.is_finite() => Ok(format_js_number(n)),
            _ => Err("VALUE_REJECTED"),
        },
        "opacity" | "fill-opacity" | "stroke-opacity" | "offset" | "stop-opacity" => {
            match val.as_num() {
                Some(n) if n.is_finite() && (0.0..=1.0).contains(&n) => Ok(format_js_number(n)),
                _ => Err("VALUE_REJECTED"),
            }
        }
        "stroke-dasharray" => match val.as_str() {
            Some(s) if is_valid_stroke_dasharray(s) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "dominant-baseline" => match val.as_str() {
            Some(
                s @ ("auto" | "middle" | "central" | "hanging" | "alphabetic" | "text-before-edge"
                | "text-after-edge"),
            ) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "text-anchor" => match val.as_str() {
            Some(s @ ("start" | "middle" | "end")) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "pointer-events" => match val.as_str() {
            Some(s @ ("none" | "auto" | "visiblePainted" | "fill" | "stroke" | "all")) => {
                Ok(s.to_owned())
            }
            _ => Err("VALUE_REJECTED"),
        },
        "fill" | "stroke" | "stop-color" => match val.as_str() {
            Some(s) if is_valid_local_paint(s) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "transform" => match val.as_str() {
            Some(s) if is_valid_svg_transform(s) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "d" => match val.as_str() {
            Some(s) if is_valid_svg_path_d(s) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "points" => match val.as_str() {
            Some(s) if is_valid_svg_points(s) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "viewBox" => match val.as_str() {
            Some(s) if is_valid_svg_viewbox(s) => Ok(s.to_owned()),
            _ => Err("VALUE_REJECTED"),
        },
        "clip-path" | "marker-start" | "marker-mid" | "marker-end" => Err("VALUE_REJECTED"),
        _ => Err("VALUE_REJECTED"),
    }
}

fn is_valid_local_paint(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_SVG_ATTR_BYTES {
        return false;
    }
    if matches!(s, "none" | "currentColor" | "transparent") {
        return true;
    }
    if let Some(hex) = s.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    for (prefix, is_hsl) in [
        ("rgb(", false),
        ("rgba(", false),
        ("hsl(", true),
        ("hsla(", true),
    ] {
        if let Some(args) = s.strip_prefix(prefix).and_then(|v| v.strip_suffix(')')) {
            return is_valid_color_fn_args(args, is_hsl);
        }
    }
    false
}

fn is_valid_color_fn_args(args: &str, is_hsl: bool) -> bool {
    let comma = args.contains(',');
    let parts: Vec<&str> = if comma {
        if args.contains('/') {
            return false;
        }
        args.split(',')
            .map(|p| p.trim_matches([' ', '\t', '\r', '\n']))
            .collect()
    } else {
        let groups: Vec<&str> = args.split('/').collect();
        if groups.len() > 2 {
            return false;
        }
        let mut parts: Vec<&str> = groups[0]
            .split([' ', '\t', '\r', '\n'])
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() != 3 {
            return false;
        }
        if groups.len() == 2 {
            let alpha_tokens: Vec<&str> = groups[1]
                .split([' ', '\t', '\r', '\n'])
                .filter(|s| !s.is_empty())
                .collect();
            if alpha_tokens.len() != 1 {
                return false;
            }
            parts.push(alpha_tokens[0]);
        }
        parts
    };
    if !(3..=4).contains(&parts.len()) {
        return false;
    }
    if comma && !is_hsl {
        let first_pct = parts[0].ends_with('%');
        if parts.iter().take(3).any(|p| p.ends_with('%') != first_pct) {
            return false;
        }
    }
    parts.iter().enumerate().all(|(i, raw)| {
        let percent = raw.ends_with('%');
        if is_hsl && i < 3 && ((i == 0 && percent) || (i > 0 && !percent)) {
            return false;
        }
        let token = if is_hsl && i == 0 {
            raw.strip_suffix("deg").unwrap_or(raw)
        } else if percent {
            raw.strip_suffix('%').unwrap_or(raw)
        } else {
            raw
        };
        let Some(n) = parse_unsigned_decimal(token) else {
            return false;
        };
        let max = if percent {
            100.0
        } else if i == 3 {
            1.0
        } else if is_hsl {
            360.0
        } else {
            255.0
        };
        (0.0..=max).contains(&n)
    })
}

fn parse_unsigned_decimal(s: &str) -> Option<f64> {
    if s.is_empty() || s.ends_with('.') {
        return None;
    }
    let mut dot_count = 0usize;
    let mut digit_count = 0usize;
    for b in s.bytes() {
        if b.is_ascii_digit() {
            digit_count += 1;
        } else if b == b'.' {
            dot_count += 1;
            if dot_count > 1 {
                return None;
            }
        } else {
            return None;
        }
    }
    if digit_count == 0 {
        return None;
    }
    let n = s.parse::<f64>().ok()?;
    n.is_finite().then_some(n)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

/// Skips optional ASCII whitespace and at most one comma (with trailing ASCII whitespace).
/// Returns `true` if a comma was consumed.
fn skip_comma_wsp(bytes: &[u8], pos: &mut usize) -> bool {
    skip_ws(bytes, pos);
    if *pos < bytes.len() && bytes[*pos] == b',' {
        *pos += 1;
        skip_ws(bytes, pos);
        true
    } else {
        false
    }
}

fn parse_svg_number(bytes: &[u8], pos: &mut usize) -> Option<f64> {
    let start = *pos;
    if *pos < bytes.len() && matches!(bytes[*pos], b'+' | b'-') {
        *pos += 1;
    }
    let mut has_digits = false;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        has_digits = true;
        *pos += 1;
    }
    if *pos < bytes.len() && bytes[*pos] == b'.' {
        *pos += 1;
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            has_digits = true;
            *pos += 1;
        }
    }
    if !has_digits {
        *pos = start;
        return None;
    }
    if *pos < bytes.len() && matches!(bytes[*pos], b'e' | b'E') {
        *pos += 1;
        if *pos < bytes.len() && matches!(bytes[*pos], b'+' | b'-') {
            *pos += 1;
        }
        let mut has_exp_digits = false;
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            has_exp_digits = true;
            *pos += 1;
        }
        if !has_exp_digits {
            *pos = start;
            return None;
        }
    }
    let slice = std::str::from_utf8(&bytes[start..*pos]).ok()?;
    let n = slice.parse::<f64>().ok()?;
    if n.is_finite() {
        Some(n)
    } else {
        *pos = start;
        None
    }
}

fn parse_delimited_svg_numbers(s: &str, max_items: usize) -> Option<Vec<f64>> {
    if s.len() > MAX_SVG_ATTR_BYTES {
        return None;
    }
    let bytes = s.as_bytes();
    let mut pos = 0;
    let mut nums = Vec::new();
    skip_ws(bytes, &mut pos);
    if pos == bytes.len() {
        return Some(nums);
    }
    loop {
        if nums.len() >= max_items {
            return None;
        }
        let n = parse_svg_number(bytes, &mut pos)?;
        nums.push(n);
        let before = pos;
        let saw_comma = skip_comma_wsp(bytes, &mut pos);
        if pos == bytes.len() {
            if saw_comma {
                return None;
            }
            break;
        }
        if pos == before {
            return None;
        }
    }
    Some(nums)
}

fn is_valid_stroke_dasharray(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_SVG_ATTR_BYTES {
        return false;
    }
    if s == "none" {
        return true;
    }
    let Some(nums) = parse_delimited_svg_numbers(s, MAX_STROKE_DASHARRAY_ITEMS) else {
        return false;
    };
    !nums.is_empty()
        && nums.len() <= MAX_STROKE_DASHARRAY_ITEMS
        && nums.iter().all(|n| n.is_finite() && *n >= 0.0)
}

fn is_valid_svg_transform(s: &str) -> bool {
    if s.len() > MAX_SVG_ATTR_BYTES {
        return false;
    }
    let bytes = s.as_bytes();
    let mut pos = 0;
    let mut ops = 0usize;
    skip_ws(bytes, &mut pos);
    if pos == bytes.len() {
        return true;
    }
    while pos < bytes.len() {
        ops += 1;
        if ops > MAX_SVG_TRANSFORM_OPS {
            return false;
        }
        let name_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_alphabetic() {
            pos += 1;
        }
        let Ok(op_name) = std::str::from_utf8(&bytes[name_start..pos]) else {
            return false;
        };
        if !matches!(
            op_name,
            "translate" | "rotate" | "scale" | "skewX" | "skewY" | "matrix"
        ) {
            return false;
        }
        if pos >= bytes.len() || bytes[pos] != b'(' {
            return false;
        }
        pos += 1;
        skip_ws(bytes, &mut pos);
        let mut arg_count = 0usize;
        loop {
            if parse_svg_number(bytes, &mut pos).is_none() {
                return false;
            }
            arg_count += 1;
            if arg_count > 6 {
                return false;
            }
            let before = pos;
            let saw_comma = skip_comma_wsp(bytes, &mut pos);
            if pos >= bytes.len() {
                return false;
            }
            if bytes[pos] == b')' {
                if saw_comma {
                    return false;
                }
                pos += 1;
                break;
            }
            if pos == before {
                return false;
            }
        }
        let arity_ok = match op_name {
            "translate" | "scale" => matches!(arg_count, 1 | 2),
            "rotate" => matches!(arg_count, 1 | 3),
            "skewX" | "skewY" => arg_count == 1,
            "matrix" => arg_count == 6,
            _ => false,
        };
        if !arity_ok {
            return false;
        }
        let saw_comma = skip_comma_wsp(bytes, &mut pos);
        if pos == bytes.len() {
            if saw_comma {
                return false;
            }
            break;
        }
    }
    ops >= 1
}

fn is_svg_path_command(b: u8) -> bool {
    matches!(
        b,
        b'M' | b'm'
            | b'L'
            | b'l'
            | b'H'
            | b'h'
            | b'V'
            | b'v'
            | b'C'
            | b'c'
            | b'S'
            | b's'
            | b'Q'
            | b'q'
            | b'T'
            | b't'
            | b'A'
            | b'a'
            | b'Z'
            | b'z'
    )
}

fn is_valid_svg_path_d(s: &str) -> bool {
    if s.len() > MAX_SVG_ATTR_BYTES {
        return false;
    }
    let bytes = s.as_bytes();
    let mut pos = 0;
    skip_ws(bytes, &mut pos);
    if pos == bytes.len() {
        return true;
    }
    if !matches!(bytes[pos], b'M' | b'm') {
        return false;
    }
    while pos < bytes.len() {
        let cmd = bytes[pos];
        if !is_svg_path_command(cmd) {
            return false;
        }
        pos += 1;
        if matches!(cmd, b'Z' | b'z') {
            skip_ws(bytes, &mut pos);
            continue;
        }
        skip_ws(bytes, &mut pos);
        if pos >= bytes.len() || bytes[pos] == b',' {
            return false;
        }
        loop {
            match cmd {
                b'A' | b'a' => {
                    // rx, ry, x-axis-rotation
                    for arg_idx in 0..3 {
                        if arg_idx > 0 {
                            let _ = skip_comma_wsp(bytes, &mut pos);
                        }
                        if parse_svg_number(bytes, &mut pos).is_none() {
                            return false;
                        }
                    }
                    // large-arc-flag, sweep-flag (0 or 1, optional separator)
                    for _ in 0..2 {
                        let _ = skip_comma_wsp(bytes, &mut pos);
                        if pos >= bytes.len() || !matches!(bytes[pos], b'0' | b'1') {
                            return false;
                        }
                        pos += 1;
                    }
                    // x, y
                    for _ in 0..2 {
                        let _ = skip_comma_wsp(bytes, &mut pos);
                        if parse_svg_number(bytes, &mut pos).is_none() {
                            return false;
                        }
                    }
                }
                _ => {
                    let arity = match cmd {
                        b'H' | b'h' | b'V' | b'v' => 1,
                        b'M' | b'm' | b'L' | b'l' | b'T' | b't' => 2,
                        b'S' | b's' | b'Q' | b'q' => 4,
                        b'C' | b'c' => 6,
                        _ => return false,
                    };
                    for arg_idx in 0..arity {
                        if arg_idx > 0 {
                            let _ = skip_comma_wsp(bytes, &mut pos);
                        }
                        if parse_svg_number(bytes, &mut pos).is_none() {
                            return false;
                        }
                    }
                }
            }
            let saw_comma = skip_comma_wsp(bytes, &mut pos);
            if pos >= bytes.len() {
                if saw_comma {
                    return false;
                }
                break;
            }
            if is_svg_path_command(bytes[pos]) {
                if saw_comma {
                    return false;
                }
                break;
            }
        }
    }
    true
}

fn is_valid_svg_points(s: &str) -> bool {
    let Some(nums) = parse_delimited_svg_numbers(s, MAX_SVG_ATTR_BYTES) else {
        return false;
    };
    nums.len().is_multiple_of(2)
}

fn is_valid_svg_viewbox(s: &str) -> bool {
    let Some(nums) = parse_delimited_svg_numbers(s, 4) else {
        return false;
    };
    nums.len() == 4 && nums[2] >= 0.0 && nums[3] >= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir_bin::{Actor, EventBinding, Expr, Node, Program};
    use crate::value::Value;

    fn button_program() -> Program {
        Program {
            actors: vec![Actor {
                name: "main".into(),
                reads: vec![],
                uses: vec![],
                state: vec![],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![],
                resource_order: vec![],
                interactions: vec![],
                actions: vec![],
                view: vec![Node::Element {
                    tag: "button".into(),
                    attributes: vec![],
                    binding: None,
                    events: vec![(
                        "click".into(),
                        EventBinding {
                            action: "noop".into(),
                            arguments: vec![],
                            policy: None,
                            activation: None,
                        },
                    )],
                    dynamic: vec![],
                    children: vec![Node::Text {
                        value: Expr::Literal(Value::Text("go".into())),
                    }],
                }],
                headless: false,
                surfaces: vec![],
            }],
            ..Program::default()
        }
    }

    #[test]
    fn vdom_node_and_listener_id_overflow_fail_closed() {
        // 1. Node ID overflow during try_mount_all.
        let mut vm = Vm::new(button_program());
        let mut vdom = VdomEngine::new(1);
        vdom.next_node_id = u32::MAX;
        assert_eq!(
            vdom.try_mount_all(&mut vm),
            Err("COUNTER_OVERFLOW".to_owned())
        );
        assert_eq!(vdom.last_error(), Some("COUNTER_OVERFLOW"));

        // 2. Listener ID overflow during try_mount_all.
        let mut vm2 = Vm::new(button_program());
        let mut vdom2 = VdomEngine::new(1);
        vdom2.next_listener_id = u32::MAX;
        assert_eq!(
            vdom2.try_mount_all(&mut vm2),
            Err("COUNTER_OVERFLOW".to_owned())
        );
        assert_eq!(vdom2.last_error(), Some("COUNTER_OVERFLOW"));

        // 3. Node ID overflow during try_render_dirty.
        let mut vm3 = Vm::new(button_program());
        let mut vdom3 = VdomEngine::new(1);
        vdom3.next_node_id = u32::MAX;
        assert_eq!(
            vdom3.try_render_dirty(&mut vm3),
            Err("COUNTER_OVERFLOW".to_owned())
        );
        assert_eq!(vdom3.last_error(), Some("COUNTER_OVERFLOW"));

        // 4. Node ID overflow during try_hydrate_all (via hydrate_prepare).
        let mut vm4 = Vm::new(button_program());
        let mut vdom4 = VdomEngine::new(1);
        vdom4.next_node_id = u32::MAX;
        assert_eq!(
            vdom4.try_hydrate_all(&mut vm4),
            Err("COUNTER_OVERFLOW".to_owned())
        );
        assert_eq!(vdom4.last_error(), Some("COUNTER_OVERFLOW"));
    }
}
