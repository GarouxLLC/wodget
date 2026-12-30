//! Stateful per-frame `WFRM` patch broker, opaque `OP_SYNC_HOST` container
//! write protection, and SSR `adopt` subtree verification.
//!
//! All ownership state lives in `fetch-broker-wasm` linear memory and updates
//! atomically via a per-call [`StagedDomOverlay`] so rejected frames and failed
//! SSR subtrees mutate zero broker state.

use std::collections::{BTreeMap, BTreeSet};

use actor_broker_checked::surfaces::{self, MAX_SLOTS, SlotEntry};
use wodget_dom_vocab::{AttrContext, VocabError};

use crate::wire::{
    ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_TRAILING_BYTES, ERR_TRUNCATED, ERR_UNINITIALIZED,
    MAX_INPUT_BYTES, MAX_VEC_LEN,
};

/// Exported ABI version for the shared closed DOM vocabulary.
pub const DOM_VOCAB_ABI_VERSION: u32 = wodget_dom_vocab::DOM_VOCAB_ABI_VERSION;
/// Exported ABI version for the stateful per-frame `WFRM` patch broker & SSR adopt protocol.
pub const WFRM_BROKER_ABI_VERSION: u32 = 1;

pub const WFRM_MAGIC: u32 = 0x5746_524D; // "WFRM"
pub const MAX_WFRM_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_WFRM_PATCHES: usize = 262_144;
pub const MAX_WFRM_STR_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ADOPT_NODES: usize = 65_536;
pub const MAX_ADOPT_ATTRS_PER_NODE: usize = 256;
pub const MAX_TRACKED_NODES: usize = 131_072;
pub const MAX_SLOT_NAME_BYTES: usize = 64;
pub const MAX_ANCESTOR_WALK: usize = 256;
/// Minimum synthetic node ID reserved exclusively for unbound DOM nodes during
/// SSR `broker_adopt_subtree` walks (`0x8000_0000..=0xFFFF_FFFF`), strictly
/// disjoint from runtime-allocated VDOM node IDs (`1..=0x7FFF_FFFF`).
pub const SYNTH_ADOPT_NODE_ID_MIN: u32 = 0x8000_0000;

// Domain admission & rejection status codes.
pub const STATUS_ADMITTED: i32 = 1;
pub const ERR_BAD_MAGIC: i32 = -8;
pub const ERR_DOM_DISALLOWED_TAG: i32 = -10;
pub const ERR_DOM_EVENT_HANDLER_ATTR: i32 = -11;
pub const ERR_DOM_RESERVED_ATTR: i32 = -12;
pub const ERR_DOM_DISALLOWED_ATTR: i32 = -13;
pub const ERR_DOM_UNSAFE_URL: i32 = -14;
pub const ERR_DOM_UNSAFE_STYLE: i32 = -15;
pub const ERR_DOM_OWNERSHIP_VIOLATION: i32 = -16;
pub const ERR_DOM_OPAQUE_HOST_VIOLATION: i32 = -17;
pub const ERR_DOM_DECOY_SLOT: i32 = -18;
pub const ERR_DOM_VOID_CHILD: i32 = -19;
pub const ERR_DOM_UNSUPPORTED_OP: i32 = -20;
/// Recoverable structural hydration mismatch on an already-adopted, ownership-verified
/// node during `OP_BIND_NODE`/`OP_BIND_ROOT`/`OP_BIND_SLOT_ROOT` (e.g. allowed tag or
/// element/text node-kind disagreement). NEVER returned for vocabulary, security,
/// opaque-host, cross-actor, or unadopted-bind violations.
pub const ERR_DOM_HYDRATION_MISMATCH: i32 = -21;

// WFRM patch opcodes (matching `actor-wasm-runtime/src/ir_bin.rs`).
pub const OP_MOUNT_ROOT: u8 = 0x00;
pub const OP_CREATE_ELEMENT: u8 = 0x01;
pub const OP_CREATE_TEXT: u8 = 0x02;
pub const OP_SET_TEXT: u8 = 0x03;
pub const OP_SET_ATTR: u8 = 0x04;
pub const OP_REMOVE_ATTR: u8 = 0x05;
pub const OP_SET_PROP: u8 = 0x06;
pub const OP_SET_EVENT_LISTENER: u8 = 0x07;
pub const OP_INSERT_CHILD: u8 = 0x08;
pub const OP_REMOVE_NODE: u8 = 0x09;
pub const OP_SYNC_DIALOG: u8 = 0x0A;
pub const OP_SYNC_POPOVER: u8 = 0x0B;
pub const OP_FOCUS_NODE: u8 = 0x0C;
pub const OP_SYNC_HOST: u8 = 0x0D;
pub const OP_BIND_ROOT: u8 = 0x0E;
pub const OP_BIND_NODE: u8 = 0x0F;
pub const OP_MOUNT_SLOT_ROOT: u8 = 0x10;
pub const OP_BIND_SLOT_ROOT: u8 = 0x11;

// WFRM bind node kind tags.
pub const BIND_ELEMENT: u8 = 0;
pub const BIND_SVG: u8 = 1;
pub const BIND_TEXT: u8 = 2;
pub const BIND_EMPTY_TEXT: u8 = 3;

// WFRM effect intent tags.
pub const EFFECT_FETCH: u8 = 0x01;
pub const EFFECT_CANCEL: u8 = 0x02;
pub const EFFECT_TIMER: u8 = 0x03;
pub const EFFECT_RELAY_STORE: u8 = 0x04;
pub const EFFECT_RELAY_INVALIDATE: u8 = 0x05;
pub const EFFECT_RELAY_STORE_TX: u8 = 0x06;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomSlotDecl {
    pub slot_id: usize,
    pub actor_idx: usize,
    pub parent_slot: Option<usize>,
    pub slot_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitDomSlotsInput {
    pub actor_count: usize,
    pub slots: Vec<DomSlotDecl>,
    pub nested_pairs: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdoptNodeInput {
    pub node_id: u32,
    pub parent_id: u32,
    pub kind: u8,
    pub is_opaque: bool,
    pub tag: String,
    pub attrs: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdoptSubtreeInput {
    pub slot_name: String,
    pub root_node_id: u32,
    pub nodes: Vec<AdoptNodeInput>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackedNodeKind {
    Root,
    Element { tag: String, is_svg: bool },
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackedNode {
    pub node_id: u32,
    pub actor_idx: u32,
    pub slot_id: Option<u32>,
    pub slot_idx: Option<usize>,
    pub parent_id: Option<u32>,
    pub kind: TrackedNodeKind,
    pub is_opaque_host: bool,
    pub adopted: bool,
}

/// Sentinel `actor_idx` passed ONLY by legacy shared-VM multi-actor mounts
/// where one `WFRM` frame carries patches for actors `0..actor_count`.
/// Per-actor isolated mounts ALWAYS pass a concrete `actor_idx < actor_count`.
pub const SHARED_MULTI_ACTOR_SENTINEL: u32 = u32::MAX;

/// Per-namespace DOM ownership, opaque-host, and parent->children adjacency tables.
#[derive(Clone, Debug, Default)]
struct ActorDomNs {
    nodes: BTreeMap<u32, TrackedNode>,
    opaque_hosts: BTreeSet<u32>,
    /// Direct parent -> children adjacency index for O(|subtree|) `remove_subtree`.
    children: BTreeMap<u32, BTreeSet<u32>>,
    /// Direct child counts per parent for O(1) `has_any_child`.
    child_counts: BTreeMap<u32, u32>,
    /// True once `broker_adopt_subtree` has committed adopted nodes in this namespace.
    has_adopted: bool,
}

/// Persistent linear-memory DOM ownership and opaque-host tracking table.
/// Nodes are partitioned by `namespace_actor` where `namespace_actor` is
/// the concrete `actor_idx` for per-actor isolated VMs (matching `dom-shell.mjs`
/// `actorNodesMap(actorIdx)`, where each isolated actor VM allocates local node
/// IDs independently starting at `1`) or `SHARED_MULTI_ACTOR_SENTINEL` for
/// legacy shared-VM multi-actor mounts. Both `broker_adopt_subtree` and
/// `broker_validate_frame` operate in that exact namespace.
#[derive(Clone, Debug)]
pub struct DomBrokerState {
    actor_count: usize,
    live_actors: Vec<bool>,
    slots: Vec<SlotEntry>,
    slot_name_to_idx: BTreeMap<String, usize>,
    namespaces: BTreeMap<u32, ActorDomNs>,
    total_nodes: usize,
    total_opaque_hosts: usize,
}

impl DomBrokerState {
    pub fn new(input: InitDomSlotsInput) -> Result<Self, i32> {
        if input.actor_count == 0
            || input.actor_count > MAX_VEC_LEN
            || input.slots.len() > MAX_SLOTS
        {
            return Err(0);
        }
        let mut slot_entries = Vec::with_capacity(input.slots.len());
        let mut slot_name_to_idx = BTreeMap::new();
        for (idx, decl) in input.slots.into_iter().enumerate() {
            if !is_valid_slot_name(&decl.slot_name) {
                return Err(0);
            }
            if u32::try_from(decl.slot_id).is_err() || u32::try_from(decl.actor_idx).is_err() {
                return Err(ERR_LIMIT_EXCEEDED);
            }
            if slot_name_to_idx.insert(decl.slot_name, idx).is_some() {
                return Err(0);
            }
            slot_entries.push(SlotEntry {
                slot_id: decl.slot_id,
                actor_idx: decl.actor_idx,
                parent_slot: decl.parent_slot,
            });
        }
        if !surfaces::validate_slot_table(input.actor_count, &slot_entries, &input.nested_pairs) {
            return Err(0);
        }
        Ok(Self {
            actor_count: input.actor_count,
            live_actors: vec![true; input.actor_count],
            slots: slot_entries,
            slot_name_to_idx,
            namespaces: BTreeMap::new(),
            total_nodes: 0,
            total_opaque_hosts: 0,
        })
    }

    /// Stage an isolated actor in an empty namespace. Carry the mount's
    /// existing totals through validation without cloning sibling DOMs.
    pub(crate) fn adoption_base(&self, actor: u32) -> Result<Self, i32> {
        if !self.is_actor_live(actor as usize) || self.namespaces.contains_key(&actor) {
            return Err(ERR_DOM_OWNERSHIP_VIOLATION);
        }
        Ok(Self {
            actor_count: self.actor_count,
            live_actors: self.live_actors.clone(),
            slots: self.slots.clone(),
            slot_name_to_idx: self.slot_name_to_idx.clone(),
            namespaces: BTreeMap::new(),
            total_nodes: self.total_nodes,
            total_opaque_hosts: self.total_opaque_hosts,
        })
    }

    pub(crate) fn publish_adoption(&mut self, actor: u32, mut provisional: Self) {
        if let Some(ns) = provisional.namespaces.remove(&actor) {
            self.total_nodes += ns.nodes.len();
            self.total_opaque_hosts += ns.opaque_hosts.len();
            self.namespaces.insert(actor, ns);
        }
    }

    pub fn actor_count(&self) -> usize {
        self.actor_count
    }

    pub fn is_actor_live(&self, actor_idx: usize) -> bool {
        self.live_actors.get(actor_idx).copied().unwrap_or(false)
    }

    pub fn retire_actor(&mut self, actor_idx: usize) -> bool {
        if let Some(live) = self.live_actors.get_mut(actor_idx) {
            *live = false;
            true
        } else {
            false
        }
    }

    /// Removes all tracked DOM nodes and opaque hosts belonging to `actor_idx`.
    /// Passing `SHARED_MULTI_ACTOR_SENTINEL` resets all actors' tracked DOM nodes
    /// (used only during legacy shared-VM fallback reset).
    pub fn reset_actor_dom(&mut self, actor_idx: u32) -> i32 {
        if actor_idx == SHARED_MULTI_ACTOR_SENTINEL {
            self.namespaces.clear();
            self.total_nodes = 0;
            self.total_opaque_hosts = 0;
            return STATUS_ADMITTED;
        }
        let Ok(idx) = usize::try_from(actor_idx) else {
            return ERR_DOM_OWNERSHIP_VIOLATION;
        };
        if idx >= self.actor_count {
            return ERR_DOM_OWNERSHIP_VIOLATION;
        }
        if let Some(removed_ns) = self.namespaces.remove(&actor_idx) {
            self.total_nodes = self.total_nodes.saturating_sub(removed_ns.nodes.len());
            self.total_opaque_hosts = self
                .total_opaque_hosts
                .saturating_sub(removed_ns.opaque_hosts.len());
        }
        if let Some(shared_ns) = self.namespaces.get_mut(&SHARED_MULTI_ACTOR_SENTINEL) {
            let to_remove: Vec<(u32, Option<u32>)> = shared_ns
                .nodes
                .iter()
                .filter_map(|(&id, node)| {
                    (node.actor_idx == actor_idx).then_some((id, node.parent_id))
                })
                .collect();
            for (id, parent_id) in to_remove {
                if shared_ns.nodes.remove(&id).is_some() {
                    self.total_nodes = self.total_nodes.saturating_sub(1);
                }
                if shared_ns.opaque_hosts.remove(&id) {
                    self.total_opaque_hosts = self.total_opaque_hosts.saturating_sub(1);
                }
                shared_ns.children.remove(&id);
                shared_ns.child_counts.remove(&id);
                if let Some(pid) = parent_id
                    && let Some(siblings) = shared_ns.children.get_mut(&pid)
                    && siblings.remove(&id)
                {
                    if siblings.is_empty() {
                        shared_ns.children.remove(&pid);
                        shared_ns.child_counts.remove(&pid);
                    } else {
                        let new_count = u32::try_from(siblings.len()).unwrap_or(u32::MAX);
                        shared_ns.child_counts.insert(pid, new_count);
                    }
                }
            }
            if shared_ns.nodes.is_empty() {
                self.namespaces.remove(&SHARED_MULTI_ACTOR_SENTINEL);
            }
        }
        STATUS_ADMITTED
    }

    pub fn node_count(&self) -> usize {
        self.total_nodes
    }

    pub fn opaque_host_count(&self) -> usize {
        self.total_opaque_hosts
    }

    pub fn get_node(&self, node_id: u32) -> Option<&TrackedNode> {
        self.namespaces
            .values()
            .find_map(|ns| ns.nodes.get(&node_id))
    }

    pub fn get_node_in_actor(&self, actor_idx: u32, node_id: u32) -> Option<&TrackedNode> {
        self.namespaces.get(&actor_idx)?.nodes.get(&node_id)
    }

    pub fn is_opaque_host(&self, node_id: u32) -> bool {
        self.namespaces
            .values()
            .any(|ns| ns.opaque_hosts.contains(&node_id))
    }

    pub fn is_opaque_host_in_actor(&self, actor_idx: u32, node_id: u32) -> bool {
        self.namespaces
            .get(&actor_idx)
            .is_some_and(|ns| ns.opaque_hosts.contains(&node_id))
    }

    pub fn child_count_in_actor(&self, actor_idx: u32, parent_id: u32) -> u32 {
        self.namespaces
            .get(&actor_idx)
            .and_then(|ns| ns.child_counts.get(&parent_id).copied())
            .unwrap_or(0)
    }

    pub fn has_any_child_in_actor(&self, actor_idx: u32, parent_id: u32) -> bool {
        self.child_count_in_actor(actor_idx, parent_id) > 0
    }

    pub fn has_adopted_in_ns(&self, ns: u32) -> bool {
        self.namespaces.get(&ns).is_some_and(|s| s.has_adopted)
    }

    fn lookup_slot(&self, slot_name: &str, actor_idx: u32) -> Option<(usize, u32)> {
        let &slot_idx = self.slot_name_to_idx.get(slot_name)?;
        let entry = self.slots.get(slot_idx)?;
        if entry.actor_idx != actor_idx as usize {
            return None;
        }
        let slot_id = u32::try_from(entry.slot_id).ok()?;
        Some((slot_idx, slot_id))
    }

    fn lookup_slot_by_name(&self, slot_name: &str) -> Option<(usize, u32, u32)> {
        let &slot_idx = self.slot_name_to_idx.get(slot_name)?;
        let entry = self.slots.get(slot_idx)?;
        let slot_id = u32::try_from(entry.slot_id).ok()?;
        let owner_actor = u32::try_from(entry.actor_idx).ok()?;
        Some((slot_idx, slot_id, owner_actor))
    }

    fn lookup_default_actor_slot(&self, actor_idx: u32) -> Option<(usize, u32)> {
        let default_name = format!("a{actor_idx}");
        if let Some(found) = self.lookup_slot(&default_name, actor_idx) {
            return Some(found);
        }
        let mut matched: Option<(usize, u32)> = None;
        for (idx, entry) in self.slots.iter().enumerate() {
            if entry.actor_idx == actor_idx as usize {
                if matched.is_some() {
                    return None;
                }
                let slot_id = u32::try_from(entry.slot_id).ok()?;
                matched = Some((idx, slot_id));
            }
        }
        matched
    }

    /// Validates one whole `WFRM` frame atomically against closed DOM vocabulary,
    /// `AI-03` actor slot/node ownership, reserved attribute blocking, and opaque
    /// `OP_SYNC_HOST` container protection. Mutates zero state on failure.
    pub fn validate_frame(&mut self, actor_idx: u32, bytes: &[u8]) -> Result<u32, (i32, u32)> {
        let require_adopted = self.has_adopted_in_ns(actor_idx);
        self.validate_frame_with_mode(actor_idx, bytes, require_adopted)
    }

    /// Validates one whole `WFRM` frame atomically. When `require_adopted` is true
    /// (active during `HydrationGate::Hydrating` or once SSR adoption has committed
    /// in this namespace), `OP_BIND_ROOT`, `OP_BIND_SLOT_ROOT`, and `OP_BIND_NODE`
    /// MUST match an already-adopted node in this exact namespace instead of
    /// silently creating a duplicate ownership record.
    pub fn validate_frame_with_mode(
        &mut self,
        actor_idx: u32,
        bytes: &[u8],
        require_adopted: bool,
    ) -> Result<u32, (i32, u32)> {
        let frame = self.prepare_frame(actor_idx, bytes, require_adopted, None)?;
        frame.delta.commit(self);
        Ok(frame.patch_count)
    }

    /// Both host protocols run this same validation walk. The optional projection
    /// is private scratch until the final byte (including telemetry) is admitted.
    pub(crate) fn prepare_frame(
        &self,
        actor_idx: u32,
        bytes: &[u8],
        require_adopted: bool,
        mut projection: Option<&mut crate::host_session::Projection>,
    ) -> Result<PreparedFrame, (i32, u32)> {
        if bytes.len() > MAX_WFRM_BYTES {
            return Err((ERR_LIMIT_EXCEEDED, 0));
        }
        let is_shared_multi = actor_idx == SHARED_MULTI_ACTOR_SENTINEL;
        if !is_shared_multi {
            let Ok(actor_usize) = usize::try_from(actor_idx) else {
                return Err((ERR_DOM_OWNERSHIP_VIOLATION, 0));
            };
            if !self.is_actor_live(actor_usize) {
                return Err((ERR_DOM_OWNERSHIP_VIOLATION, 0));
            }
        }

        let mut dec = RawDecoder::new(bytes);
        let magic = dec.read_u32().map_err(|c| (c, 0))?;
        if magic != WFRM_MAGIC {
            return Err((ERR_BAD_MAGIC, 0));
        }
        let patch_count = dec.read_count(MAX_WFRM_PATCHES).map_err(|c| (c, 0))?;
        let mut overlay = StagedDomOverlay::new(self, actor_idx, false);
        // An immediate-only WASM image cannot request command projection.
        #[cfg(all(not(feature = "candidate-host"), target_arch = "wasm32"))]
        if projection.is_some() {
            return Err((crate::host_wire::ERR_PROTOCOL, 0));
        }
        overlay.collect_releases = projection.is_some();

        for op_idx in 0..patch_count {
            let idx_u32 = u32::try_from(op_idx).unwrap_or(u32::MAX);
            let op = dec.read_u8().map_err(|c| (c, idx_u32))?;
            let start = dec.pos;
            validate_patch_op(actor_idx, op, require_adopted, &mut dec, &mut overlay)
                .map_err(|code| (code, idx_u32))?;
            if overlay.estimated_live_nodes() > MAX_TRACKED_NODES {
                return Err((ERR_LIMIT_EXCEEDED, idx_u32));
            }
            if let Some(p) = projection.as_deref_mut() {
                p.command(
                    idx_u32,
                    op,
                    start,
                    &bytes[start..dec.pos],
                    &overlay.releases,
                )
                .map_err(|code| (code, idx_u32))?;
                overlay.releases.clear();
            }
        }

        // Structurally validate effects and telemetry + enforce zero trailing bytes.
        let effect_count = dec.read_count(MAX_VEC_LEN).map_err(|c| (c, 0))?;
        let effect_start = dec.pos;
        for ef_idx in 0..effect_count {
            let idx_u32 = u32::try_from(ef_idx).unwrap_or(u32::MAX);
            let start = dec.pos;
            let live = projection.as_deref_mut().filter(|p| p.csr && !p.fixture);
            validate_effect_intent(actor_idx, self, &mut dec, live).map_err(|c| (c, idx_u32))?;
            if projection.as_ref().is_some_and(|p| p.fixture) && bytes[start] != EFFECT_TIMER {
                return Err((ERR_DOM_UNSUPPORTED_OP, idx_u32));
            }
        }
        let effect_end = dec.pos;
        let mut telemetry = [0; 7];
        for counter in &mut telemetry {
            *counter = dec.read_u32().map_err(|c| (c, 0))?;
        }
        dec.finish().map_err(|c| (c, 0))?;

        let mut intents = Vec::new();
        if projection.is_some_and(|p| !p.csr || p.fixture) {
            intents
                .try_reserve_exact(effect_end - effect_start)
                .map_err(|_| (ERR_LIMIT_EXCEEDED, 0))?;
            intents.extend_from_slice(&bytes[effect_start..effect_end]);
        }
        Ok(PreparedFrame {
            delta: overlay.into_delta(),
            patch_count: patch_count as u32,
            effect_count: effect_count as u32,
            intents,
            telemetry,
        })
    }

    /// Validates an SSR walked slot subtree atomically against closed DOM vocabulary,
    /// slot ownership, decoy-slot rejection, and opaque-container rules.
    /// Commits `NodeOwnership` ONLY if the entire subtree passes.
    ///
    /// For per-actor isolated mounts, pass the concrete `actor_idx < actor_count`
    /// (storing nodes in namespace `actor_idx`). For legacy shared-VM multi-actor
    /// mounts, pass `SHARED_MULTI_ACTOR_SENTINEL` so adoption and subsequent
    /// `broker_validate_frame(SHARED_MULTI_ACTOR_SENTINEL, ...)` operate in the
    /// exact same unified namespace while still binding each node's concrete
    /// `actor_idx` from the verified slot table.
    pub fn adopt_subtree(&mut self, actor_idx: u32, bytes: &[u8]) -> Result<u32, (i32, u32)> {
        if bytes.len() > MAX_WFRM_BYTES {
            return Err((ERR_LIMIT_EXCEEDED, 0));
        }
        let is_shared_multi = actor_idx == SHARED_MULTI_ACTOR_SENTINEL;
        if !is_shared_multi {
            let Ok(actor_usize) = usize::try_from(actor_idx) else {
                return Err((ERR_DOM_OWNERSHIP_VIOLATION, 0));
            };
            if !self.is_actor_live(actor_usize) {
                return Err((ERR_DOM_OWNERSHIP_VIOLATION, 0));
            }
        }

        let mut dec = RawDecoder::new(bytes);
        let slot_name = dec.read_str(MAX_SLOT_NAME_BYTES).map_err(|c| (c, 0))?;
        let root_node_id = dec.read_u32().map_err(|c| (c, 0))?;
        let node_count = dec.read_count(MAX_ADOPT_NODES).map_err(|c| (c, 0))?;

        let (slot_idx, slot_id, owner_actor) = if is_shared_multi {
            let Some((slot_idx, slot_id, owner_actor)) = self.lookup_slot_by_name(slot_name) else {
                return Err((ERR_DOM_DECOY_SLOT, 0));
            };
            if !self.is_actor_live(owner_actor as usize) {
                return Err((ERR_DOM_OWNERSHIP_VIOLATION, 0));
            }
            (slot_idx, slot_id, owner_actor)
        } else {
            let Some((slot_idx, slot_id)) = self.lookup_slot(slot_name, actor_idx) else {
                return Err((ERR_DOM_DECOY_SLOT, 0));
            };
            (slot_idx, slot_id, actor_idx)
        };
        if root_node_id == 0 {
            return Err((ERR_DOM_DECOY_SLOT, 0));
        }

        let mut overlay = StagedDomOverlay::new(self, actor_idx, true);
        if let Some(existing) = overlay.get_node(root_node_id) {
            if existing.actor_idx != owner_actor
                || existing.slot_id != Some(slot_id)
                || !matches!(existing.kind, TrackedNodeKind::Root)
                || !existing.adopted
            {
                return Err((ERR_DOM_DECOY_SLOT, 0));
            }
        } else {
            overlay.upsert(TrackedNode {
                node_id: root_node_id,
                actor_idx: owner_actor,
                slot_id: Some(slot_id),
                slot_idx: Some(slot_idx),
                parent_id: None,
                kind: TrackedNodeKind::Root,
                is_opaque_host: false,
                adopted: true,
            });
        }

        let mut subtree_ids = BTreeSet::new();
        subtree_ids.insert(root_node_id);

        for node_idx in 0..node_count {
            let idx_u32 = u32::try_from(node_idx).unwrap_or(u32::MAX);
            let node_id = dec.read_u32().map_err(|c| (c, idx_u32))?;
            let parent_id = dec.read_u32().map_err(|c| (c, idx_u32))?;
            let kind = dec.read_u8().map_err(|c| (c, idx_u32))?;
            let is_opaque = dec.read_bool().map_err(|c| (c, idx_u32))?;
            let tag = dec
                .read_str(wodget_dom_vocab::MAX_TAG_NAME_BYTES)
                .map_err(|c| (c, idx_u32))?;
            let attr_count = dec
                .read_count(MAX_ADOPT_ATTRS_PER_NODE)
                .map_err(|c| (c, idx_u32))?;

            if node_id == 0 || subtree_ids.contains(&node_id) {
                return Err((ERR_DOM_OWNERSHIP_VIOLATION, idx_u32));
            }
            if let Some(existing) = overlay.get_node(node_id)
                && (existing.actor_idx != owner_actor
                    || existing.slot_id != Some(slot_id)
                    || existing.parent_id != Some(parent_id))
            {
                return Err((ERR_DOM_OWNERSHIP_VIOLATION, idx_u32));
            }
            if !subtree_ids.contains(&parent_id) {
                return Err((ERR_DOM_DECOY_SLOT, idx_u32));
            }
            let Some(parent) = overlay.get_node(parent_id) else {
                return Err((ERR_DOM_DECOY_SLOT, idx_u32));
            };
            if parent.actor_idx != owner_actor || parent.slot_id != Some(slot_id) {
                return Err((ERR_DOM_DECOY_SLOT, idx_u32));
            }
            if overlay.is_opaque_or_inside(parent_id) {
                return Err((ERR_DOM_OPAQUE_HOST_VIOLATION, idx_u32));
            }
            match &parent.kind {
                TrackedNodeKind::Text => return Err((ERR_DOM_OWNERSHIP_VIOLATION, idx_u32)),
                TrackedNodeKind::Element {
                    tag: ptag,
                    is_svg: false,
                } if wodget_dom_vocab::is_html_void_element(ptag) => {
                    return Err((ERR_DOM_VOID_CHILD, idx_u32));
                }
                _ => {}
            }

            let tracked_kind = match kind {
                BIND_ELEMENT | BIND_SVG => {
                    let is_svg = kind == BIND_SVG;
                    if !wodget_dom_vocab::is_allowed_tag(tag, is_svg) {
                        return Err((ERR_DOM_DISALLOWED_TAG, idx_u32));
                    }
                    if is_opaque && is_svg {
                        return Err((ERR_DOM_OPAQUE_HOST_VIOLATION, idx_u32));
                    }
                    for _ in 0..attr_count {
                        let attr_name = dec
                            .read_str(wodget_dom_vocab::MAX_ATTR_NAME_BYTES)
                            .map_err(|c| (c, idx_u32))?;
                        let attr_val =
                            dec.read_str(MAX_WFRM_STR_BYTES).map_err(|c| (c, idx_u32))?;
                        if is_decoy_slot_attr(attr_name) {
                            return Err((ERR_DOM_DECOY_SLOT, idx_u32));
                        }
                        if let Err(verr) = wodget_dom_vocab::validate_attr(
                            tag,
                            is_svg,
                            attr_name,
                            attr_val,
                            AttrContext::SsrAdopt,
                        ) {
                            return Err((map_vocab_err(verr), idx_u32));
                        }
                    }
                    TrackedNodeKind::Element {
                        tag: tag.to_owned(),
                        is_svg,
                    }
                }
                BIND_TEXT | BIND_EMPTY_TEXT => {
                    if is_opaque || !tag.is_empty() || attr_count != 0 {
                        return Err((ERR_INVALID_TAG, idx_u32));
                    }
                    TrackedNodeKind::Text
                }
                _ => return Err((ERR_INVALID_TAG, idx_u32)),
            };

            overlay.upsert(TrackedNode {
                node_id,
                actor_idx: owner_actor,
                slot_id: Some(slot_id),
                slot_idx: Some(slot_idx),
                parent_id: Some(parent_id),
                kind: tracked_kind,
                is_opaque_host: is_opaque,
                adopted: true,
            });
            if is_opaque {
                overlay.mark_opaque(node_id);
            }
            subtree_ids.insert(node_id);
            if overlay.estimated_live_nodes() > MAX_TRACKED_NODES {
                return Err((ERR_LIMIT_EXCEEDED, idx_u32));
            }
        }

        dec.finish().map_err(|c| (c, 0))?;
        let delta = overlay.into_delta();
        delta.commit(self);
        Ok(u32::try_from(node_count).unwrap_or(u32::MAX))
    }
}

struct StagedDomOverlay<'a> {
    collect_releases: bool,
    releases: Vec<u32>,
    base: &'a DomBrokerState,
    base_ns: Option<&'a ActorDomNs>,
    base_total_nodes: usize,
    net_node_delta: isize,
    ns: u32,
    mark_adopted: bool,
    upserted: BTreeMap<u32, TrackedNode>,
    removed: BTreeSet<u32>,
    added_opaque: BTreeSet<u32>,
    removed_opaque: BTreeSet<u32>,
    added_children: BTreeMap<u32, BTreeSet<u32>>,
    removed_children: BTreeMap<u32, BTreeSet<u32>>,
    child_count_override: BTreeMap<u32, u32>,
    cleared_parents: BTreeSet<u32>,
}

impl<'a> StagedDomOverlay<'a> {
    fn new(base: &'a DomBrokerState, ns: u32, mark_adopted: bool) -> Self {
        Self {
            collect_releases: false,
            releases: Vec::new(),
            base,
            base_ns: base.namespaces.get(&ns),
            base_total_nodes: base.total_nodes,
            net_node_delta: 0,
            ns,
            mark_adopted,
            upserted: BTreeMap::new(),
            removed: BTreeSet::new(),
            added_opaque: BTreeSet::new(),
            removed_opaque: BTreeSet::new(),
            added_children: BTreeMap::new(),
            removed_children: BTreeMap::new(),
            child_count_override: BTreeMap::new(),
            cleared_parents: BTreeSet::new(),
        }
    }

    fn estimated_live_nodes(&self) -> usize {
        let total = (self.base_total_nodes as isize).saturating_add(self.net_node_delta);
        if total <= 0 { 0 } else { total as usize }
    }

    fn get_node(&self, node_id: u32) -> Option<&TrackedNode> {
        if self.removed.contains(&node_id) {
            return None;
        }
        if let Some(n) = self.upserted.get(&node_id) {
            return Some(n);
        }
        self.base_ns?.nodes.get(&node_id)
    }

    fn child_count(&self, parent_id: u32) -> u32 {
        if let Some(&c) = self.child_count_override.get(&parent_id) {
            return c;
        }
        if self.cleared_parents.contains(&parent_id) {
            return 0;
        }
        self.base_ns
            .and_then(|ns| ns.child_counts.get(&parent_id).copied())
            .unwrap_or(0)
    }

    fn has_live_child_edge(&self, parent_id: u32, child_id: u32) -> bool {
        if self
            .added_children
            .get(&parent_id)
            .is_some_and(|s| s.contains(&child_id))
        {
            return true;
        }
        if self.cleared_parents.contains(&parent_id) {
            return false;
        }
        if self
            .removed_children
            .get(&parent_id)
            .is_some_and(|s| s.contains(&child_id))
        {
            return false;
        }
        self.base_ns
            .and_then(|ns| ns.children.get(&parent_id))
            .is_some_and(|s| s.contains(&child_id))
    }

    fn attach_child(&mut self, parent_id: u32, child_id: u32) {
        if self.has_live_child_edge(parent_id, child_id) {
            return;
        }
        let restored_from_removed = self
            .removed_children
            .get_mut(&parent_id)
            .is_some_and(|s| s.remove(&child_id));
        if !restored_from_removed {
            self.added_children
                .entry(parent_id)
                .or_default()
                .insert(child_id);
        }
        let cur = self.child_count(parent_id);
        self.child_count_override
            .insert(parent_id, cur.saturating_add(1));
    }

    fn detach_child(&mut self, parent_id: u32, child_id: u32) {
        if !self.has_live_child_edge(parent_id, child_id) {
            return;
        }
        let removed_from_added = self
            .added_children
            .get_mut(&parent_id)
            .is_some_and(|s| s.remove(&child_id));
        if !removed_from_added {
            self.removed_children
                .entry(parent_id)
                .or_default()
                .insert(child_id);
        }
        let cur = self.child_count(parent_id);
        self.child_count_override
            .insert(parent_id, cur.saturating_sub(1));
    }

    fn push_live_children(&self, parent_id: u32, out: &mut Vec<u32>) {
        if !self.cleared_parents.contains(&parent_id)
            && let Some(base_kids) = self.base_ns.and_then(|ns| ns.children.get(&parent_id))
        {
            let rem = self.removed_children.get(&parent_id);
            for &cid in base_kids {
                if rem.is_none_or(|r| !r.contains(&cid)) && !self.removed.contains(&cid) {
                    out.push(cid);
                }
            }
        }
        if let Some(add_kids) = self.added_children.get(&parent_id) {
            for &cid in add_kids {
                if !self.removed.contains(&cid) {
                    out.push(cid);
                }
            }
        }
    }

    fn clear_children_of(&mut self, parent_id: u32) {
        self.added_children.remove(&parent_id);
        self.removed_children.remove(&parent_id);
        self.cleared_parents.insert(parent_id);
        self.child_count_override.insert(parent_id, 0);
    }

    fn upsert(&mut self, node: TrackedNode) {
        let existing = self.get_node(node.node_id);
        let was_live = existing.is_some();
        let old_parent = existing.and_then(|n| n.parent_id);
        let new_parent = node.parent_id;
        let node_id = node.node_id;

        if old_parent != new_parent {
            if let Some(old_p) = old_parent {
                self.detach_child(old_p, node_id);
            }
            if let Some(new_p) = new_parent {
                self.attach_child(new_p, node_id);
            }
        }
        if !was_live {
            self.net_node_delta += 1;
        }
        self.removed.remove(&node_id);
        self.upserted.insert(node_id, node);
    }

    fn mark_opaque(&mut self, node_id: u32) {
        self.removed_opaque.remove(&node_id);
        self.added_opaque.insert(node_id);
    }

    fn is_node_opaque(&self, node_id: u32) -> bool {
        if self.removed.contains(&node_id) || self.removed_opaque.contains(&node_id) {
            return false;
        }
        if self.added_opaque.contains(&node_id) {
            return true;
        }
        self.base_ns
            .is_some_and(|ns| ns.opaque_hosts.contains(&node_id))
    }

    fn has_opaque_ancestor(&self, mut node_id: u32) -> bool {
        for _ in 0..MAX_ANCESTOR_WALK {
            let Some(node) = self.get_node(node_id) else {
                return false;
            };
            let Some(parent_id) = node.parent_id else {
                return false;
            };
            if self.is_node_opaque(parent_id) {
                return true;
            }
            if parent_id == node_id {
                return true;
            }
            node_id = parent_id;
        }
        true
    }

    fn is_opaque_or_inside(&self, node_id: u32) -> bool {
        self.is_node_opaque(node_id) || self.has_opaque_ancestor(node_id)
    }

    fn is_ancestor_of(&self, candidate_ancestor: u32, mut target: u32) -> bool {
        for _ in 0..MAX_ANCESTOR_WALK {
            if target == candidate_ancestor {
                return true;
            }
            let Some(node) = self.get_node(target) else {
                return false;
            };
            let Some(parent_id) = node.parent_id else {
                return false;
            };
            target = parent_id;
        }
        true
    }

    /// O(1) child existence check backed by direct `child_counts`.
    fn has_any_child(&self, parent_id: u32) -> bool {
        self.child_count(parent_id) > 0
    }

    /// Iterative DFS over direct `children` adjacency, visiting ONLY nodes
    /// actually inside the removed subtree (eliminating quadratic full-namespace scans).
    fn remove_subtree(&mut self, root_id: u32) {
        if let Some(root_parent) = self.get_node(root_id).and_then(|n| n.parent_id) {
            self.detach_child(root_parent, root_id);
        }
        let mut stack = vec![root_id];
        let mut visited = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur) {
                continue;
            }
            self.push_live_children(cur, &mut stack);
            self.clear_children_of(cur);
            if self.get_node(cur).is_some() {
                self.net_node_delta -= 1;
                if self.collect_releases {
                    self.releases.push(cur);
                }
            }
            self.upserted.remove(&cur);
            self.removed.insert(cur);
            self.added_opaque.remove(&cur);
            self.removed_opaque.insert(cur);
        }
    }

    fn into_delta(self) -> StagedDomDelta {
        StagedDomDelta {
            ns: self.ns,
            mark_adopted: self.mark_adopted,
            upserted: self.upserted,
            removed: self.removed,
            added_opaque: self.added_opaque,
            removed_opaque: self.removed_opaque,
            added_children: self.added_children,
            removed_children: self.removed_children,
            child_count_override: self.child_count_override,
            cleared_parents: self.cleared_parents,
        }
    }
}

pub(crate) struct PreparedFrame {
    pub(crate) delta: StagedDomDelta,
    pub(crate) patch_count: u32,
    pub(crate) effect_count: u32,
    pub(crate) intents: Vec<u8>,
    pub(crate) telemetry: [u32; 7],
}

pub(crate) struct StagedDomDelta {
    ns: u32,
    mark_adopted: bool,
    upserted: BTreeMap<u32, TrackedNode>,
    removed: BTreeSet<u32>,
    added_opaque: BTreeSet<u32>,
    removed_opaque: BTreeSet<u32>,
    added_children: BTreeMap<u32, BTreeSet<u32>>,
    removed_children: BTreeMap<u32, BTreeSet<u32>>,
    child_count_override: BTreeMap<u32, u32>,
    cleared_parents: BTreeSet<u32>,
}

impl StagedDomDelta {
    pub(crate) fn commit(self, base: &mut DomBrokerState) {
        let ns_state = base.namespaces.entry(self.ns).or_default();

        for p in self.cleared_parents {
            ns_state.children.remove(&p);
            ns_state.child_counts.remove(&p);
        }
        for (p, rem_kids) in self.removed_children {
            if let Some(kids) = ns_state.children.get_mut(&p) {
                for cid in rem_kids {
                    kids.remove(&cid);
                }
                if kids.is_empty() {
                    ns_state.children.remove(&p);
                }
            }
        }
        for (p, add_kids) in self.added_children {
            if !add_kids.is_empty() {
                ns_state.children.entry(p).or_default().extend(add_kids);
            }
        }
        for (p, count) in self.child_count_override {
            if count == 0 {
                ns_state.child_counts.remove(&p);
            } else {
                ns_state.child_counts.insert(p, count);
            }
        }
        for id in self.removed {
            if ns_state.nodes.remove(&id).is_some() {
                base.total_nodes = base.total_nodes.saturating_sub(1);
            }
            if ns_state.opaque_hosts.remove(&id) {
                base.total_opaque_hosts = base.total_opaque_hosts.saturating_sub(1);
            }
        }
        for id in self.removed_opaque {
            if ns_state.opaque_hosts.remove(&id) {
                base.total_opaque_hosts = base.total_opaque_hosts.saturating_sub(1);
            }
        }
        for (id, node) in self.upserted {
            if ns_state.nodes.insert(id, node).is_none() {
                base.total_nodes = base.total_nodes.saturating_add(1);
            }
        }
        for id in self.added_opaque {
            if ns_state.opaque_hosts.insert(id) {
                base.total_opaque_hosts = base.total_opaque_hosts.saturating_add(1);
            }
        }
        if self.mark_adopted {
            ns_state.has_adopted = true;
        }
    }
}

fn actor_matches_frame(actor_idx: u32, target_actor: u32, base: &DomBrokerState) -> bool {
    if actor_idx == SHARED_MULTI_ACTOR_SENTINEL {
        usize::try_from(target_actor).is_ok_and(|i| base.is_actor_live(i))
    } else {
        target_actor == actor_idx
    }
}

fn node_accessible_to_frame(actor_idx: u32, node_actor: u32, base: &DomBrokerState) -> bool {
    if actor_idx == SHARED_MULTI_ACTOR_SENTINEL {
        node_actor == SHARED_MULTI_ACTOR_SENTINEL
            || usize::try_from(node_actor).is_ok_and(|i| base.is_actor_live(i))
    } else {
        node_actor == actor_idx
    }
}

fn validate_patch_op(
    actor_idx: u32,
    op: u8,
    require_adopted: bool,
    dec: &mut RawDecoder<'_>,
    overlay: &mut StagedDomOverlay<'_>,
) -> Result<(), i32> {
    let is_shared = actor_idx == SHARED_MULTI_ACTOR_SENTINEL;
    match op {
        OP_MOUNT_ROOT => {
            let root_id = dec.read_u32()?;
            let frame_actor = dec.read_u32()?;
            let _actor_name = dec.read_str(MAX_WFRM_STR_BYTES)?;
            if !actor_matches_frame(actor_idx, frame_actor, overlay.base) || root_id == 0 {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            let Some((slot_idx, slot_id)) = overlay.base.lookup_default_actor_slot(frame_actor)
            else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            register_or_verify_root(overlay, root_id, frame_actor, slot_id, slot_idx, false)
        }
        OP_MOUNT_SLOT_ROOT => {
            let root_id = dec.read_u32()?;
            let frame_actor = dec.read_u32()?;
            let slot_name = dec.read_str(MAX_SLOT_NAME_BYTES)?;
            let _actor_name = dec.read_str(MAX_WFRM_STR_BYTES)?;
            if !actor_matches_frame(actor_idx, frame_actor, overlay.base) || root_id == 0 {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            let Some((slot_idx, slot_id)) = overlay.base.lookup_slot(slot_name, frame_actor) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            register_or_verify_root(overlay, root_id, frame_actor, slot_id, slot_idx, false)
        }
        OP_BIND_ROOT => {
            let root_id = dec.read_u32()?;
            let frame_actor = dec.read_u32()?;
            let _actor_name = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let _expected_children = dec.read_u32()?;
            if !actor_matches_frame(actor_idx, frame_actor, overlay.base) || root_id == 0 {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            let Some((slot_idx, slot_id)) = overlay.base.lookup_default_actor_slot(frame_actor)
            else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            register_or_verify_root(
                overlay,
                root_id,
                frame_actor,
                slot_id,
                slot_idx,
                require_adopted,
            )
        }
        OP_BIND_SLOT_ROOT => {
            let root_id = dec.read_u32()?;
            let frame_actor = dec.read_u32()?;
            let slot_name = dec.read_str(MAX_SLOT_NAME_BYTES)?;
            let _actor_name = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let _expected_children = dec.read_u32()?;
            if !actor_matches_frame(actor_idx, frame_actor, overlay.base) || root_id == 0 {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            let Some((slot_idx, slot_id)) = overlay.base.lookup_slot(slot_name, frame_actor) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            register_or_verify_root(
                overlay,
                root_id,
                frame_actor,
                slot_id,
                slot_idx,
                require_adopted,
            )
        }
        OP_CREATE_ELEMENT => {
            let node_id = dec.read_u32()?;
            let tag = dec.read_str(wodget_dom_vocab::MAX_TAG_NAME_BYTES)?;
            let is_svg = dec.read_bool()?;
            if node_id == 0
                || node_id >= SYNTH_ADOPT_NODE_ID_MIN
                || overlay.get_node(node_id).is_some()
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if !wodget_dom_vocab::is_allowed_tag(tag, is_svg) {
                return Err(ERR_DOM_DISALLOWED_TAG);
            }
            overlay.upsert(TrackedNode {
                node_id,
                actor_idx,
                slot_id: None,
                slot_idx: None,
                parent_id: None,
                kind: TrackedNodeKind::Element {
                    tag: tag.to_owned(),
                    is_svg,
                },
                is_opaque_host: false,
                adopted: false,
            });
            Ok(())
        }
        OP_CREATE_TEXT => {
            let node_id = dec.read_u32()?;
            let _text = dec.read_str(MAX_WFRM_STR_BYTES)?;
            if node_id == 0
                || node_id >= SYNTH_ADOPT_NODE_ID_MIN
                || overlay.get_node(node_id).is_some()
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            overlay.upsert(TrackedNode {
                node_id,
                actor_idx,
                slot_id: None,
                slot_idx: None,
                parent_id: None,
                kind: TrackedNodeKind::Text,
                is_opaque_host: false,
                adopted: false,
            });
            Ok(())
        }
        OP_SET_TEXT => {
            let node_id = dec.read_u32()?;
            let _text = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || !matches!(node.kind, TrackedNodeKind::Text)
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            Ok(())
        }
        OP_SET_ATTR => {
            let node_id = dec.read_u32()?;
            let name = dec.read_str(wodget_dom_vocab::MAX_ATTR_NAME_BYTES)?;
            let value = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base) {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            let TrackedNodeKind::Element { tag, is_svg } = &node.kind else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            wodget_dom_vocab::validate_attr(tag, *is_svg, name, value, AttrContext::WfrmPatch)
                .map_err(map_vocab_err)
        }
        OP_REMOVE_ATTR => {
            let node_id = dec.read_u32()?;
            let name = dec.read_str(wodget_dom_vocab::MAX_ATTR_NAME_BYTES)?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || !matches!(node.kind, TrackedNodeKind::Element { .. })
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            if wodget_dom_vocab::is_event_handler_attr(name) {
                return Err(ERR_DOM_EVENT_HANDLER_ATTR);
            }
            if wodget_dom_vocab::is_blocked_actor_attr(name, true) {
                return Err(ERR_DOM_RESERVED_ATTR);
            }
            Ok(())
        }
        OP_SET_PROP => {
            let node_id = dec.read_u32()?;
            let prop_kind = dec.read_u8()?;
            match prop_kind {
                0 => {
                    let _val = dec.read_str(MAX_WFRM_STR_BYTES)?;
                }
                1..=7 => {
                    let _b = dec.read_bool()?;
                }
                _ => return Err(ERR_INVALID_TAG),
            }
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || !matches!(node.kind, TrackedNodeKind::Element { .. })
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            Ok(())
        }
        OP_SET_EVENT_LISTENER => {
            let node_id = dec.read_u32()?;
            let event_name = dec.read_str(64)?;
            let _listener_id = dec.read_u32()?;
            let _policy_flags = dec.read_u8()?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || !matches!(node.kind, TrackedNodeKind::Element { .. })
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            if event_name.is_empty() || !event_name.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(ERR_DOM_UNSUPPORTED_OP);
            }
            Ok(())
        }
        OP_INSERT_CHILD => {
            let parent_id = dec.read_u32()?;
            let child_id = dec.read_u32()?;
            let before_id = dec.read_u32()?;
            let Some(parent) = overlay.get_node(parent_id).cloned() else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, parent.actor_idx, overlay.base) {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(parent_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            match &parent.kind {
                TrackedNodeKind::Text => return Err(ERR_DOM_OWNERSHIP_VIOLATION),
                TrackedNodeKind::Element { tag, is_svg: false }
                    if wodget_dom_vocab::is_html_void_element(tag) =>
                {
                    return Err(ERR_DOM_VOID_CHILD);
                }
                _ => {}
            }
            let Some(mut child) = overlay.get_node(child_id).cloned() else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, child.actor_idx, overlay.base)
                || matches!(child.kind, TrackedNodeKind::Root)
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if is_shared
                && parent.actor_idx != SHARED_MULTI_ACTOR_SENTINEL
                && child.actor_idx != SHARED_MULTI_ACTOR_SENTINEL
                && child.actor_idx != parent.actor_idx
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.has_opaque_ancestor(child_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            if child_id == parent_id || overlay.is_ancestor_of(child_id, parent_id) {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if before_id != 0 {
                let Some(before) = overlay.get_node(before_id) else {
                    return Err(ERR_DOM_OWNERSHIP_VIOLATION);
                };
                if before.parent_id != Some(parent_id)
                    || (!is_shared && before.actor_idx != actor_idx)
                    || (is_shared
                        && parent.actor_idx != SHARED_MULTI_ACTOR_SENTINEL
                        && before.actor_idx != SHARED_MULTI_ACTOR_SENTINEL
                        && before.actor_idx != parent.actor_idx)
                {
                    return Err(ERR_DOM_OWNERSHIP_VIOLATION);
                }
            }
            child.parent_id = Some(parent_id);
            if parent.actor_idx != SHARED_MULTI_ACTOR_SENTINEL {
                child.actor_idx = parent.actor_idx;
            }
            if parent.slot_id.is_some() {
                child.slot_id = parent.slot_id;
                child.slot_idx = parent.slot_idx;
            }
            overlay.upsert(child);
            Ok(())
        }
        OP_REMOVE_NODE => {
            let node_id = dec.read_u32()?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || matches!(node.kind, TrackedNodeKind::Root)
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.has_opaque_ancestor(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            overlay.remove_subtree(node_id);
            Ok(())
        }
        OP_SYNC_DIALOG => {
            let node_id = dec.read_u32()?;
            let _open = dec.read_bool()?;
            let _modal = dec.read_bool()?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base) {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            match &node.kind {
                TrackedNodeKind::Element { tag, is_svg: false }
                    if tag.eq_ignore_ascii_case("dialog") =>
                {
                    Ok(())
                }
                _ => Err(ERR_DOM_DISALLOWED_TAG),
            }
        }
        OP_SYNC_POPOVER => {
            let node_id = dec.read_u32()?;
            let _open = dec.read_bool()?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || !matches!(node.kind, TrackedNodeKind::Element { is_svg: false, .. })
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            Ok(())
        }
        OP_FOCUS_NODE => {
            let node_id = dec.read_u32()?;
            let _prevent_scroll = dec.read_bool()?;
            let Some(node) = overlay.get_node(node_id) else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || !matches!(node.kind, TrackedNodeKind::Element { .. })
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.is_opaque_or_inside(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            Ok(())
        }
        OP_SYNC_HOST => {
            let node_id = dec.read_u32()?;
            let operation = dec.read_str(256)?;
            let _listener_id = dec.read_u32()?;
            let _arg_json = dec.read_str(MAX_WFRM_STR_BYTES)?;
            if operation.is_empty() {
                return Err(ERR_DOM_UNSUPPORTED_OP);
            }
            let Some(mut node) = overlay.get_node(node_id).cloned() else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            if !node_accessible_to_frame(actor_idx, node.actor_idx, overlay.base)
                || !matches!(node.kind, TrackedNodeKind::Element { is_svg: false, .. })
            {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if overlay.has_opaque_ancestor(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            if !node.is_opaque_host && overlay.has_any_child(node_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            node.is_opaque_host = true;
            overlay.upsert(node);
            overlay.mark_opaque(node_id);
            Ok(())
        }
        OP_BIND_NODE => {
            let node_id = dec.read_u32()?;
            let parent_id = dec.read_u32()?;
            let _child_index = dec.read_u32()?;
            let kind = dec.read_u8()?;
            let tag_or_text = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let _expected_children = dec.read_u32()?;
            if node_id == 0 {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            let Some(parent) = overlay.get_node(parent_id).cloned() else {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            };
            let owner_actor = if is_shared {
                if !actor_matches_frame(actor_idx, parent.actor_idx, overlay.base) {
                    return Err(ERR_DOM_OWNERSHIP_VIOLATION);
                }
                parent.actor_idx
            } else {
                if parent.actor_idx != actor_idx {
                    return Err(ERR_DOM_OWNERSHIP_VIOLATION);
                }
                actor_idx
            };
            if overlay.is_opaque_or_inside(parent_id) {
                return Err(ERR_DOM_OPAQUE_HOST_VIOLATION);
            }
            match &parent.kind {
                TrackedNodeKind::Text => return Err(ERR_DOM_OWNERSHIP_VIOLATION),
                TrackedNodeKind::Element { tag, is_svg: false }
                    if wodget_dom_vocab::is_html_void_element(tag) =>
                {
                    return Err(ERR_DOM_VOID_CHILD);
                }
                _ => {}
            }
            let desired_kind = match kind {
                BIND_ELEMENT => {
                    if !wodget_dom_vocab::is_allowed_tag(tag_or_text, false) {
                        return Err(ERR_DOM_DISALLOWED_TAG);
                    }
                    TrackedNodeKind::Element {
                        tag: tag_or_text.to_owned(),
                        is_svg: false,
                    }
                }
                BIND_SVG => {
                    if !wodget_dom_vocab::is_allowed_tag(tag_or_text, true) {
                        return Err(ERR_DOM_DISALLOWED_TAG);
                    }
                    TrackedNodeKind::Element {
                        tag: tag_or_text.to_owned(),
                        is_svg: true,
                    }
                }
                BIND_TEXT | BIND_EMPTY_TEXT => TrackedNodeKind::Text,
                _ => return Err(ERR_INVALID_TAG),
            };
            if let Some(existing) = overlay.get_node(node_id) {
                // Ownership and adoption integrity checks fail closed as
                // ERR_DOM_OWNERSHIP_VIOLATION, never as a recoverable mismatch.
                if existing.actor_idx != owner_actor
                    || existing.parent_id != Some(parent_id)
                    || existing.slot_id != parent.slot_id
                    || (require_adopted && (!existing.adopted || !parent.adopted))
                {
                    return Err(ERR_DOM_OWNERSHIP_VIOLATION);
                }
                // Idempotent match when `broker_adopt_subtree` already bound this exact node.
                // When ownership and adoption are verified and ONLY the valid allowed tag or
                // element/text node kind disagrees during hydration, return the narrow
                // recoverable `ERR_DOM_HYDRATION_MISMATCH` status.
                if !node_kind_matches(&existing.kind, &desired_kind) {
                    return Err(if require_adopted && existing.adopted && parent.adopted {
                        ERR_DOM_HYDRATION_MISMATCH
                    } else {
                        ERR_DOM_OWNERSHIP_VIOLATION
                    });
                }
                return Ok(());
            }
            if require_adopted {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            overlay.upsert(TrackedNode {
                node_id,
                actor_idx: owner_actor,
                slot_id: parent.slot_id,
                slot_idx: parent.slot_idx,
                parent_id: Some(parent_id),
                kind: desired_kind,
                is_opaque_host: false,
                adopted: false,
            });
            Ok(())
        }
        _ => Err(ERR_DOM_UNSUPPORTED_OP),
    }
}

fn register_or_verify_root(
    overlay: &mut StagedDomOverlay<'_>,
    root_id: u32,
    actor_idx: u32,
    slot_id: u32,
    slot_idx: usize,
    require_adopted: bool,
) -> Result<(), i32> {
    if let Some(existing) = overlay.get_node(root_id) {
        if existing.actor_idx != actor_idx
            || existing.slot_id != Some(slot_id)
            || (require_adopted && !existing.adopted)
        {
            return Err(ERR_DOM_OWNERSHIP_VIOLATION);
        }
        if !matches!(existing.kind, TrackedNodeKind::Root) {
            return Err(if require_adopted && existing.adopted {
                ERR_DOM_HYDRATION_MISMATCH
            } else {
                ERR_DOM_OWNERSHIP_VIOLATION
            });
        }
        return Ok(());
    }
    if require_adopted {
        return Err(ERR_DOM_OWNERSHIP_VIOLATION);
    }
    overlay.upsert(TrackedNode {
        node_id: root_id,
        actor_idx,
        slot_id: Some(slot_id),
        slot_idx: Some(slot_idx),
        parent_id: None,
        kind: TrackedNodeKind::Root,
        is_opaque_host: false,
        adopted: false,
    });
    Ok(())
}

fn node_kind_matches(a: &TrackedNodeKind, b: &TrackedNodeKind) -> bool {
    match (a, b) {
        (TrackedNodeKind::Root, TrackedNodeKind::Root) => true,
        (TrackedNodeKind::Text, TrackedNodeKind::Text) => true,
        (
            TrackedNodeKind::Element {
                tag: ta,
                is_svg: sa,
            },
            TrackedNodeKind::Element {
                tag: tb,
                is_svg: sb,
            },
        ) => {
            sa == sb
                && if *sa {
                    ta == tb
                } else {
                    ta.eq_ignore_ascii_case(tb)
                }
        }
        _ => false,
    }
}

fn validate_effect_intent(
    actor_idx: u32,
    base: &DomBrokerState,
    dec: &mut RawDecoder<'_>,
    live: Option<&mut crate::host_session::Projection>,
) -> Result<(), i32> {
    use crate::host_effects::Intent;
    let tag = dec.read_u8()?;
    use crate::host_relay::{Relay, Write};
    if live.as_ref().is_some_and(|p| !p.relay_enabled)
        && !matches!(tag, EFFECT_CANCEL | EFFECT_TIMER | EFFECT_FETCH)
    {
        return Err(ERR_DOM_UNSUPPORTED_OP);
    }
    match tag {
        EFFECT_FETCH => {
            let local = dec.read_u32()?;
            let ef_actor = dec.read_u32()?;
            let op_kind = dec.read_u8()?;
            let op = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let body = dec.read_str(MAX_WFRM_STR_BYTES)?;
            if !actor_matches_frame(actor_idx, ef_actor, base) {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if op_kind > 3 {
                return Err(ERR_INVALID_TAG);
            }
            if let Some(intents) = live {
                intents.intents.push(Intent::Host {
                    resume: false,
                    local,
                    op_kind,
                    op: op.to_owned(),
                    body: body.to_owned(),
                });
            }
            Ok(())
        }
        EFFECT_CANCEL => {
            let local = dec.read_u32()?;
            if let Some(intents) = live {
                intents.intents.push(Intent::Cancel(local));
            }
            Ok(())
        }
        EFFECT_TIMER => {
            let local = dec.read_u32()?;
            let delay = dec.read_u32()?;
            if let Some(intents) = live {
                intents.intents.push(Intent::Timer { local, delay });
            }
            Ok(())
        }
        EFFECT_RELAY_STORE | EFFECT_RELAY_STORE_TX => {
            let ef_actor = dec.read_u32()?;
            let tx = if tag == EFFECT_RELAY_STORE_TX {
                dec.read_u32()?
            } else {
                0
            };
            let cap = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let store = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let field = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let value = dec.read_str(MAX_WFRM_STR_BYTES)?;
            if tag == EFFECT_RELAY_STORE_TX && tx == 0 {
                return Err(ERR_INVALID_TAG);
            }
            if !actor_matches_frame(actor_idx, ef_actor, base) {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if let Some(p) = live {
                p.relays.push(Relay::Write(
                    tx,
                    Write {
                        cap: cap.into(),
                        store: store.into(),
                        field: field.into(),
                        value: value.into(),
                    },
                ));
            }
            Ok(())
        }
        EFFECT_RELAY_INVALIDATE => {
            let ef_actor = dec.read_u32()?;
            let op = dec.read_str(MAX_WFRM_STR_BYTES)?;
            let when = if dec.read_bool()? {
                dec.read_str(MAX_WFRM_STR_BYTES)?
            } else {
                ""
            };
            if !actor_matches_frame(actor_idx, ef_actor, base) {
                return Err(ERR_DOM_OWNERSHIP_VIOLATION);
            }
            if let Some(p) = live {
                p.relays.push(Relay::Invalidate(op.into(), when.into()));
            }
            Ok(())
        }
        _ => Err(ERR_INVALID_TAG),
    }
}

fn is_decoy_slot_attr(name: &str) -> bool {
    name.eq_ignore_ascii_case("data-wodget-slot")
        || name.eq_ignore_ascii_case("data-actor-root")
        || name.eq_ignore_ascii_case("data-compartment")
        || name.eq_ignore_ascii_case("data-ifc-actor")
}

fn is_valid_slot_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_SLOT_NAME_BYTES {
        return false;
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
}

pub fn map_vocab_err(err: VocabError) -> i32 {
    match err {
        VocabError::InvalidTag => ERR_DOM_DISALLOWED_TAG,
        VocabError::EventHandlerAttr => ERR_DOM_EVENT_HANDLER_ATTR,
        VocabError::ReservedAttr => ERR_DOM_RESERVED_ATTR,
        VocabError::UnsafeUrl | VocabError::UnsafeSvgUrlRef => ERR_DOM_UNSAFE_URL,
        VocabError::UnsafeStyle => ERR_DOM_UNSAFE_STYLE,
        VocabError::InvalidAttrName | VocabError::DisallowedAttr | VocabError::AttrValueTooLong => {
            ERR_DOM_DISALLOWED_ATTR
        }
    }
}

// ---------------------------------------------------------------------------
// Wire decoding / encoding for `broker_init_dom_slots` & `broker_adopt_subtree`

pub(crate) struct RawDecoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> RawDecoder<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    pub(crate) fn finish(self) -> Result<(), i32> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(ERR_TRAILING_BYTES)
        }
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, i32> {
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(ERR_TRUNCATED);
        };
        self.pos += 1;
        Ok(b)
    }

    pub(crate) fn read_bool(&mut self) -> Result<bool, i32> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, i32> {
        let end = self.pos.checked_add(4).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let arr: [u8; 4] = slice.try_into().map_err(|_| ERR_TRUNCATED)?;
        self.pos = end;
        Ok(u32::from_le_bytes(arr))
    }

    pub(crate) fn read_usize(&mut self) -> Result<usize, i32> {
        usize::try_from(self.read_u32()?).map_err(|_| ERR_LIMIT_EXCEEDED)
    }

    pub(crate) fn read_count(&mut self, max: usize) -> Result<usize, i32> {
        let n = self.read_usize()?;
        if n > max {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        Ok(n)
    }

    pub(crate) fn read_str(&mut self, max_bytes: usize) -> Result<&'a str, i32> {
        let len = self.read_usize()?;
        if len > max_bytes {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        if len > self.remaining() {
            return Err(ERR_TRUNCATED);
        }
        let end = self.pos.checked_add(len).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let s = std::str::from_utf8(slice).map_err(|_| ERR_INVALID_TAG)?;
        self.pos = end;
        Ok(s)
    }
}

pub fn decode_init_dom_slots(bytes: &[u8]) -> Result<InitDomSlotsInput, i32> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut dec = RawDecoder::new(bytes);
    let actor_count = dec.read_count(MAX_VEC_LEN)?;
    let slot_count = dec.read_count(MAX_SLOTS)?;
    let mut slots = Vec::with_capacity(slot_count.min(dec.remaining() / 13));
    for _ in 0..slot_count {
        let slot_id = dec.read_usize()?;
        let actor_idx = dec.read_usize()?;
        let has_parent = dec.read_bool()?;
        let parent_slot = if has_parent {
            Some(dec.read_usize()?)
        } else {
            None
        };
        let slot_name = dec.read_str(MAX_SLOT_NAME_BYTES)?.to_owned();
        slots.push(DomSlotDecl {
            slot_id,
            actor_idx,
            parent_slot,
            slot_name,
        });
    }
    let nested_count = dec.read_count(MAX_VEC_LEN)?;
    let mut nested_pairs = Vec::with_capacity(nested_count.min(dec.remaining() / 8));
    for _ in 0..nested_count {
        let a = dec.read_usize()?;
        let b = dec.read_usize()?;
        nested_pairs.push((a, b));
    }
    dec.finish()?;
    Ok(InitDomSlotsInput {
        actor_count,
        slots,
        nested_pairs,
    })
}

pub fn try_encode_init_dom_slots(input: &InitDomSlotsInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_usize(&mut out, input.actor_count)?;
    if input.slots.len() > MAX_SLOTS {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    push_usize(&mut out, input.slots.len())?;
    for s in &input.slots {
        push_usize(&mut out, s.slot_id)?;
        push_usize(&mut out, s.actor_idx)?;
        match s.parent_slot {
            Some(p) => {
                out.push(1);
                push_usize(&mut out, p)?;
            }
            None => out.push(0),
        }
        push_str(&mut out, &s.slot_name)?;
    }
    if input.nested_pairs.len() > MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    push_usize(&mut out, input.nested_pairs.len())?;
    for &(a, b) in &input.nested_pairs {
        push_usize(&mut out, a)?;
        push_usize(&mut out, b)?;
    }
    Ok(out)
}

pub fn encode_init_dom_slots(input: &InitDomSlotsInput) -> Vec<u8> {
    try_encode_init_dom_slots(input).expect("dom slots wire encode overflow")
}

pub fn try_encode_adopt_subtree(input: &AdoptSubtreeInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_str(&mut out, &input.slot_name)?;
    out.extend_from_slice(&input.root_node_id.to_le_bytes());
    if input.nodes.len() > MAX_ADOPT_NODES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    push_usize(&mut out, input.nodes.len())?;
    for n in &input.nodes {
        out.extend_from_slice(&n.node_id.to_le_bytes());
        out.extend_from_slice(&n.parent_id.to_le_bytes());
        out.push(n.kind);
        out.push(u8::from(n.is_opaque));
        push_str(&mut out, &n.tag)?;
        if n.attrs.len() > MAX_ADOPT_ATTRS_PER_NODE {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        push_usize(&mut out, n.attrs.len())?;
        for (k, v) in &n.attrs {
            push_str(&mut out, k)?;
            push_str(&mut out, v)?;
        }
    }
    Ok(out)
}

pub fn encode_adopt_subtree(input: &AdoptSubtreeInput) -> Vec<u8> {
    try_encode_adopt_subtree(input).expect("adopt subtree wire encode overflow")
}

pub fn write_dom_ok_output(out: &mut Vec<u8>, count: u32) {
    out.clear();
    out.push(1);
    out.extend_from_slice(&count.to_le_bytes());
}

pub fn write_dom_err_output(out: &mut Vec<u8>, code: i32, failing_index: u32) {
    out.clear();
    out.push(0);
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&failing_index.to_le_bytes());
}

pub fn ensure_dom_initialized(
    state: &mut Option<DomBrokerState>,
) -> Result<&mut DomBrokerState, i32> {
    state.as_mut().ok_or(ERR_UNINITIALIZED)
}

fn push_usize(out: &mut Vec<u8>, v: usize) -> Result<(), i32> {
    let u = u32::try_from(v).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    out.extend_from_slice(&u.to_le_bytes());
    Ok(())
}

fn push_str(out: &mut Vec<u8>, s: &str) -> Result<(), i32> {
    push_usize(out, s.len())?;
    out.extend_from_slice(s.as_bytes());
    Ok(())
}
