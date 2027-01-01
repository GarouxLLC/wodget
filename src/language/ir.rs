//! Typed, resolved expression and template IR produced only during admission.
//! Dependency metadata is compile-time information, never attached to runtime values.
use crate::ast;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Programs without default matches retain the two FLOW4 versions (row S6):
/// [`SCHEMA_VERSION`] for a program without provider-neutral resolutions and
/// [`PN_SCHEMA_VERSION`] for one with them. Defaults select 40/41 instead.
/// Label-era compilers wrote versions 22 to 37, every one with an
/// expression `label`: 22 to 34 were feature tiers, and 35, 36 and 37 the
/// editor, provider-neutral and private-presentation versions. None of them
/// is written again, so a version says whether a label-era compiler wrote a
/// file. A host contract declaration selects no version.
pub const SCHEMA_VERSION: u32 = 38;
pub const PN_SCHEMA_VERSION: u32 = 39;
/// Default-pattern matches require aware consumers; legacy programs retain
/// their existing schema versions and named-arm serialization.
pub const MATCH_SCHEMA_VERSION: u32 = 40;
pub const PN_MATCH_SCHEMA_VERSION: u32 = 41;
pub const FOLD_SCHEMA_VERSION: u32 = 42;
pub const PN_FOLD_SCHEMA_VERSION: u32 = 43;
pub const COLLECTION_SCHEMA_VERSION: u32 = 44;
pub const PN_COLLECTION_SCHEMA_VERSION: u32 = 45;
pub const INTERACTION_SCHEMA_VERSION: u32 = 46;
pub const PN_INTERACTION_SCHEMA_VERSION: u32 = 47;
/// Cumulative motion/refusal syntax tier; feature IDs negotiate each independently.
pub const UI_EXTENSION_SCHEMA_VERSION: u32 = 48;
pub const PN_UI_EXTENSION_SCHEMA_VERSION: u32 = 49;
pub const ANCHOR_SCHEMA_VERSION: u32 = 50;
pub const PN_ANCHOR_SCHEMA_VERSION: u32 = 51;
pub const LIMITS_SCHEMA_VERSION: u32 = 52;
pub const PN_LIMITS_SCHEMA_VERSION: u32 = 53;
/// Programs emitting local `ExprKind::Let` parameter bindings.
pub const LET_SCHEMA_VERSION: u32 = 54;
pub const PN_LET_SCHEMA_VERSION: u32 = 55;
/// Programs emitting shared `ir.functions` definitions and `ExprKind::UserCall`.
pub const FUNCTION_SCHEMA_VERSION: u32 = 56;
pub const PN_FUNCTION_SCHEMA_VERSION: u32 = 57;
/// Programs emitting Tier 1–3 type conversion calls.
pub const CONVERSION_SCHEMA_VERSION: u32 = 58;
pub const PN_CONVERSION_SCHEMA_VERSION: u32 = 59;
/// Programs with static layout skeletons, named actor surfaces, or headless actors.
pub const LAYOUT_SCHEMA_VERSION: u32 = 60;
pub const PN_LAYOUT_SCHEMA_VERSION: u32 = 61;
/// Private reviewed transfer IR. Neutral transfer IR (63) remains reserved.
pub const TRANSFER_SCHEMA_VERSION: u32 = 62;

#[derive(Clone, Debug, Serialize)]
pub struct Program {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_limits: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_bindings: BTreeMap<String, crate::providers::neutral::admission::Resolution>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<Function>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layout_nodes: Vec<ast::LayoutNode>,
    pub span: ast::Span,
    pub sources: BTreeMap<usize, super::source::SourceFile>,
    pub scalars: BTreeMap<String, crate::values::Scalar>,
    pub schema_version: u32,
    #[serde(skip)]
    pub base_schema_version: u32,
    pub components: Vec<Component>,
    pub actors: Vec<Actor>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Function {
    pub span: ast::Span,
    pub name: String,
    pub parameters: Vec<ast::Parameter>,
    pub result: ast::Type,
    pub body: Expr,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DefinitionId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct UseId(pub usize);
#[derive(Clone, Debug, Serialize)]
pub struct Component {
    pub span: ast::Span,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ast::Reference>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub exported_references: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub optional_outputs: BTreeSet<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scoped_slots: Vec<ast::Slot>,
    pub state: Vec<ast::State>,
    pub actions: Vec<Action>,
    pub id: DefinitionId,
    pub name: String,
    pub props: Vec<ast::Parameter>,
    pub outputs: Vec<ast::Parameter>,
    pub slots: Vec<String>,
    pub view: Vec<Node>,
}
#[derive(Clone, Debug, Serialize)]
pub struct SurfaceView {
    pub span: ast::Span,
    pub slot: String,
    pub view: Vec<Node>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Actor {
    pub span: ast::Span,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ast::Reference>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scope_references: BTreeMap<usize, BTreeMap<usize, ast::Reference>>,
    pub behavior_scopes: Vec<ast::BehaviorScope>,
    pub interactions: Vec<Interaction>,
    pub scope_fields: BTreeMap<usize, Vec<ast::State>>,
    pub name: String,
    pub reads: Vec<String>,
    pub uses: Vec<String>,
    pub state: Vec<ast::State>,
    pub derived: Vec<Derived>,
    pub actions: Vec<Action>,
    pub resources: Vec<Resource>,
    pub view: Vec<Node>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<SurfaceView>,
    pub reactivity: crate::analysis::dependencies::Reactivity,
}
impl Actor {
    pub fn all_views(&self) -> impl Iterator<Item = &[Node]> {
        std::iter::once(self.view.as_slice())
            .filter(|v| !v.is_empty())
            .chain(self.surfaces.iter().map(|s| s.view.as_slice()))
    }
    pub fn has_any_view(&self) -> bool {
        !self.view.is_empty() || !self.surfaces.is_empty()
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Interaction {
    pub span: ast::Span,
    pub name: String,
    pub source: ast::Type,
    pub target: ast::Type,
    pub placement: String,
    pub keyboard: String,
    pub preview: String,
    pub action: String,
    pub accept: Expr,
    pub arguments: Vec<Expr>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Derived {
    pub span: ast::Span,
    pub name: String,
    pub value: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub struct Action {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<super::source::Origin>,
    pub span: ast::Span,
    pub scope: Option<UseId>,
    pub concurrency: ast::Concurrency,
    pub lifetime: ast::Lifetime,
    pub name: String,
    pub parameters: Vec<ast::Parameter>,
    pub body: Vec<Statement>,
    pub dependencies: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct MatchArm<T> {
    pub span: ast::Span,
    pub variant: MatchPattern,
    pub binding: Option<String>,
    pub body: T,
}
/// Named patterns retain their existing wire spelling; `_` is reserved for the
/// default. Rust consumers must handle the distinction explicitly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchPattern {
    Named(String),
    Default,
}
impl MatchPattern {
    pub(crate) fn from_source(name: &str) -> Self {
        if name == "_" {
            Self::Default
        } else {
            Self::Named(name.into())
        }
    }
}
impl From<&str> for MatchPattern {
    fn from(name: &str) -> Self {
        Self::from_source(name)
    }
}
impl Serialize for MatchPattern {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Named(name) => name,
            Self::Default => "_",
        })
    }
}
#[derive(Clone, Debug, Serialize)]
pub enum Statement {
    Emit {
        span: ast::Span,
        binding: String,
        target: Option<String>,
        parameters: Vec<String>,
        argument: Expr,
        arguments: Vec<Expr>,
    },
    For {
        span: ast::Span,
        binding: String,
        items: Expr,
        limit: usize,
        body: Vec<Statement>,
    },
    ResourceCommand {
        span: ast::Span,
        command: String,
        name: String,
        key: Option<Expr>,
    },
    Invalidate {
        span: ast::Span,
        query: String,
        input: String,
        result: String,
        predicate: Expr,
        targets: Vec<String>,
    },
    InvokeUpdate {
        span: ast::Span,
        capability: CapabilityRef,
        binding: String,
        current: Expr,
        value: Expr,
    },
    Update {
        span: ast::Span,
        scope: Option<UseId>,
        path: Vec<String>,
        binding: String,
        current: Expr,
        value: Expr,
    },
    Set {
        span: ast::Span,
        scope: Option<UseId>,
        path: Vec<String>,
        value: Expr,
    },
    Invoke {
        span: ast::Span,
        capability: CapabilityRef,
        argument: Expr,
    },
    Await {
        span: ast::Span,
        settled: bool,
        effect: ast::OperationKind,
        name: Option<String>,
        operation: String,
        argument: Expr,
    },
    Refresh(String, ast::Span),
    Cancel(String, ast::Span),
    CancelAction(String, ast::Span),
    Match {
        span: ast::Span,
        value: Expr,
        arms: Vec<MatchArm<Vec<Statement>>>,
    },
    If {
        span: ast::Span,
        condition: Expr,
        yes: Vec<Statement>,
        no: Vec<Statement>,
    },
}
impl Statement {
    pub fn span(&self) -> ast::Span {
        match self {
            Self::Emit { span, .. }
            | Self::For { span, .. }
            | Self::ResourceCommand { span, .. }
            | Self::Invalidate { span, .. }
            | Self::InvokeUpdate { span, .. }
            | Self::Update { span, .. }
            | Self::Set { span, .. }
            | Self::Invoke { span, .. }
            | Self::Await { span, .. }
            | Self::Match { span, .. }
            | Self::If { span, .. }
            | Self::Refresh(_, span)
            | Self::Cancel(_, span)
            | Self::CancelAction(_, span) => *span,
        }
    }
    pub fn span_mut(&mut self) -> &mut ast::Span {
        match self {
            Self::Emit { span, .. }
            | Self::For { span, .. }
            | Self::ResourceCommand { span, .. }
            | Self::Invalidate { span, .. }
            | Self::InvokeUpdate { span, .. }
            | Self::Update { span, .. }
            | Self::Set { span, .. }
            | Self::Invoke { span, .. }
            | Self::Await { span, .. }
            | Self::Match { span, .. }
            | Self::If { span, .. }
            | Self::Refresh(_, span)
            | Self::Cancel(_, span)
            | Self::CancelAction(_, span) => span,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Resource {
    pub span: ast::Span,
    pub query: Option<String>,
    pub options: ast::QueryOptions,
    pub name: String,
    pub ty: ast::Type,
    pub operation: String,
    pub argument: Expr,
    pub when: Option<Expr>,
    pub watch: Option<Expr>,
    pub ready: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub span: ast::Span,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation: Option<Activation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<Box<[Expr; 2]>>,
    pub payload: ast::Type,
    pub action: String,
    pub arguments: Vec<Expr>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Activation {
    pub operation: String,
    pub argument: Expr,
    pub output: ast::Type,
}
#[derive(Clone, Debug, Serialize)]
pub struct Binding {
    pub span: ast::Span,
    pub property: String,
    pub path: Vec<String>,
    pub value: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub struct CapabilityRef {
    pub index: usize,
    pub name: String,
    pub store: String,
    pub field: String,
}
#[derive(Clone, Debug, Serialize)]
pub enum SourceRef {
    Interaction {
        event: String,
    },
    Resource {
        name: String,
        member: String,
    },
    Action {
        name: String,
        member: String,
    },
    Local {
        name: String,
    },
    State {
        scope: Option<UseId>,
        index: usize,
        name: String,
    },
    Data {
        store_index: usize,
        field_index: usize,
        store: String,
        field: String,
    },
}
/// Compact copy-on-write sorted set of names.
/// Empty sets allocate zero heap bytes; identical sets share via `Arc::clone`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameSet(Option<Arc<Vec<String>>>);

impl NameSet {
    pub const fn new() -> Self {
        Self(None)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |v| v.len())
    }

    fn as_slice(&self) -> &[String] {
        self.0.as_deref().map_or(&[][..], Vec::as_slice)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.as_slice()
            .binary_search_by(|s| s.as_str().cmp(name))
            .is_ok()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.as_slice().iter()
    }

    pub fn insert(&mut self, name: String) -> bool {
        match &mut self.0 {
            None => {
                self.0 = Some(Arc::new(vec![name]));
                true
            }
            Some(arc) => match arc.binary_search(&name) {
                Ok(_) => false,
                Err(pos) => {
                    Arc::make_mut(arc).insert(pos, name);
                    true
                }
            },
        }
    }

    pub fn extend_from_set(&mut self, other: &Self) {
        let Some(other_arc) = &other.0 else {
            return;
        };
        let Some(self_arc) = &mut self.0 else {
            self.0 = Some(Arc::clone(other_arc));
            return;
        };
        if Arc::ptr_eq(self_arc, other_arc) {
            return;
        }
        if other_arc.len() <= self_arc.len()
            && other_arc.iter().all(|s| self_arc.binary_search(s).is_ok())
        {
            return;
        }
        if self_arc.len() <= other_arc.len()
            && self_arc.iter().all(|s| other_arc.binary_search(s).is_ok())
        {
            *self_arc = Arc::clone(other_arc);
            return;
        }
        let b = other_arc.as_slice();
        let exact_len = {
            let a = self_arc.as_slice();
            let mut count = 0usize;
            let (mut i, mut j) = (0, 0);
            while i < a.len() && j < b.len() {
                match a[i].cmp(&b[j]) {
                    std::cmp::Ordering::Less => i += 1,
                    std::cmp::Ordering::Greater => j += 1,
                    std::cmp::Ordering::Equal => {
                        i += 1;
                        j += 1;
                    }
                }
                count += 1;
            }
            count + (a.len() - i) + (b.len() - j)
        };
        let mut merged = Vec::with_capacity(exact_len);
        if let Some(self_vec) = Arc::get_mut(self_arc) {
            let old = std::mem::take(self_vec);
            let mut a_iter = old.into_iter().peekable();
            let mut j = 0;
            while let (Some(a_item), true) = (a_iter.peek(), j < b.len()) {
                match a_item.cmp(&b[j]) {
                    std::cmp::Ordering::Less => merged.push(a_iter.next().unwrap()),
                    std::cmp::Ordering::Greater => {
                        merged.push(b[j].clone());
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        merged.push(a_iter.next().unwrap());
                        j += 1;
                    }
                }
            }
            merged.extend(a_iter);
            merged.extend_from_slice(&b[j..]);
            *self_vec = merged;
        } else {
            let a = self_arc.as_slice();
            let (mut i, mut j) = (0, 0);
            while i < a.len() && j < b.len() {
                match a[i].cmp(&b[j]) {
                    std::cmp::Ordering::Less => {
                        merged.push(a[i].clone());
                        i += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        merged.push(b[j].clone());
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        merged.push(a[i].clone());
                        i += 1;
                        j += 1;
                    }
                }
            }
            merged.extend_from_slice(&a[i..]);
            merged.extend_from_slice(&b[j..]);
            *self_arc = Arc::new(merged);
        }
    }

    fn is_subset_of(&self, other: &Self) -> bool {
        let a = self.as_slice();
        if a.is_empty() {
            return true;
        }
        let b = other.as_slice();
        if a.len() > b.len() {
            return false;
        }
        if let (Some(aa), Some(ba)) = (&self.0, &other.0)
            && Arc::ptr_eq(aa, ba)
        {
            return true;
        }
        a.iter().all(|s| b.binary_search(s).is_ok())
    }
}

impl Serialize for NameSet {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let items = self.as_slice();
        let mut seq = serializer.serialize_seq(Some(items.len()))?;
        for item in items {
            seq.serialize_element(item)?;
        }
        seq.end()
    }
}

impl Extend<String> for NameSet {
    fn extend<T: IntoIterator<Item = String>>(&mut self, iter: T) {
        for item in iter {
            self.insert(item);
        }
    }
}

impl FromIterator<String> for NameSet {
    fn from_iter<T: IntoIterator<Item = String>>(iter: T) -> Self {
        let mut items: Vec<String> = iter.into_iter().collect();
        if items.is_empty() {
            return Self(None);
        }
        items.sort();
        items.dedup();
        items.shrink_to_fit();
        Self(Some(Arc::new(items)))
    }
}

impl<'a> IntoIterator for &'a NameSet {
    type Item = &'a String;
    type IntoIter = std::slice::Iter<'a, String>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Compact copy-on-write sorted map of expression dependencies.
/// Empty maps allocate zero heap bytes; single-child merges share via
/// `Arc::clone` in O(1); non-empty maps store an exact-fit sorted slice.
#[derive(Clone, Debug, Default)]
pub struct DepMap(Option<Arc<Vec<(String, Dependency)>>>);

pub enum DepEntry<'a> {
    Occupied(&'a mut Dependency),
    Vacant {
        map: &'a mut DepMap,
        key: String,
        pos: usize,
    },
}

impl<'a> DepEntry<'a> {
    pub fn or_insert_with<F: FnOnce() -> Dependency>(self, default: F) -> &'a mut Dependency {
        match self {
            Self::Occupied(dep) => dep,
            Self::Vacant { map, key, pos } => {
                let dep = default();
                let arc = map.0.get_or_insert_with(|| Arc::new(Vec::with_capacity(1)));
                let vec = Arc::make_mut(arc);
                vec.insert(pos, (key, dep));
                &mut vec[pos].1
            }
        }
    }
}

impl DepMap {
    pub const fn new() -> Self {
        Self(None)
    }

    pub fn single(key: String, dep: Dependency) -> Self {
        Self(Some(Arc::new(vec![(key, dep)])))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |v| v.len())
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    fn as_slice(&self) -> &[(String, Dependency)] {
        self.0.as_deref().map_or(&[][..], Vec::as_slice)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.as_slice()
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .is_ok()
    }

    pub fn get(&self, key: &str) -> Option<&Dependency> {
        let slice = self.as_slice();
        let pos = slice.binary_search_by(|(k, _)| k.as_str().cmp(key)).ok()?;
        Some(&slice[pos].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Dependency> {
        let arc = self.0.as_mut()?;
        let pos = arc.binary_search_by(|(k, _)| k.as_str().cmp(key)).ok()?;
        Some(&mut Arc::make_mut(arc)[pos].1)
    }

    pub fn insert(&mut self, key: String, value: Dependency) -> Option<Dependency> {
        match &mut self.0 {
            None => {
                self.0 = Some(Arc::new(vec![(key, value)]));
                None
            }
            Some(arc) => match arc.binary_search_by(|(k, _)| k.cmp(&key)) {
                Ok(pos) => Some(std::mem::replace(&mut Arc::make_mut(arc)[pos].1, value)),
                Err(pos) => {
                    Arc::make_mut(arc).insert(pos, (key, value));
                    None
                }
            },
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Dependency> {
        let pos = self
            .0
            .as_ref()?
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .ok()?;
        let arc = self.0.as_mut().unwrap();
        let (_, dep) = Arc::make_mut(arc).remove(pos);
        if arc.is_empty() {
            self.0 = None;
        }
        Some(dep)
    }

    pub fn retain<F: FnMut(&String, &mut Dependency) -> bool>(&mut self, mut f: F) {
        let Some(arc) = self.0.as_mut() else {
            return;
        };
        let vec = Arc::make_mut(arc);
        vec.retain_mut(|(k, v)| f(k, v));
        if vec.is_empty() {
            self.0 = None;
        }
    }

    pub fn entry(&mut self, key: String) -> DepEntry<'_> {
        let pos = match self
            .as_slice()
            .binary_search_by(|(k, _)| k.as_str().cmp(key.as_str()))
        {
            Ok(pos) => {
                let vec = Arc::make_mut(self.0.as_mut().unwrap());
                return DepEntry::Occupied(&mut vec[pos].1);
            }
            Err(pos) => pos,
        };
        DepEntry::Vacant {
            map: self,
            key,
            pos,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Dependency)> {
        self.as_slice().iter().map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.as_slice().iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &Dependency> {
        self.as_slice().iter().map(|(_, v)| v)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Dependency> {
        let slice = match &mut self.0 {
            Some(arc) => Arc::make_mut(arc).as_mut_slice(),
            None => &mut [][..],
        };
        slice.iter_mut().map(|(_, v)| v)
    }

    /// Merges `other` into `self` with exact first-seen `source`/`span`
    /// semantics while sharing `Arc` storage whenever possible.
    pub fn merge_from(&mut self, other: &Self, control: bool) {
        let Some(other_arc) = &other.0 else {
            return;
        };
        let Some(self_arc) = &mut self.0 else {
            if !control || other_arc.iter().all(|(_, d)| d.control) {
                self.0 = Some(Arc::clone(other_arc));
                return;
            }
            let mut v = Vec::with_capacity(other_arc.len());
            for (k, d) in other_arc.iter() {
                let mut d = d.clone();
                d.control = true;
                v.push((k.clone(), d));
            }
            self.0 = Some(Arc::new(v));
            return;
        };
        if Arc::ptr_eq(self_arc, other_arc) {
            if !control || self_arc.iter().all(|(_, d)| d.control) {
                return;
            }
            for (_, d) in Arc::make_mut(self_arc) {
                d.control = true;
            }
            return;
        }
        // Fast check: scan `other` against `self` to detect no-op merges or
        // in-place flag/via updates when no new keys are added.
        let mut exact_len = 0usize;
        let mut all_existing = true;
        let mut changed = false;
        {
            let (a, b) = (self_arc.as_slice(), other_arc.as_slice());
            let (mut i, mut j) = (0, 0);
            while i < a.len() && j < b.len() {
                match a[i].0.cmp(&b[j].0) {
                    std::cmp::Ordering::Less => i += 1,
                    std::cmp::Ordering::Greater => {
                        all_existing = false;
                        changed = true;
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        let sd = &a[i].1;
                        let od = &b[j].1;
                        if (control || od.control) && !sd.control
                            || (od.capture && !sd.capture)
                            || !od.via.is_subset_of(&sd.via)
                        {
                            changed = true;
                        }
                        i += 1;
                        j += 1;
                    }
                }
                exact_len += 1;
            }
            if j < b.len() {
                all_existing = false;
                changed = true;
            }
            exact_len += (a.len() - i) + (b.len() - j);
        }
        if !changed {
            return;
        }
        // If every key in `other` is already present and `self` is uniquely owned,
        // update flags and `via` in place with zero allocations.
        if all_existing && let Some(self_vec) = Arc::get_mut(self_arc) {
            let b = other_arc.as_slice();
            let (mut i, mut j) = (0, 0);
            while i < self_vec.len() && j < b.len() {
                match self_vec[i].0.cmp(&b[j].0) {
                    std::cmp::Ordering::Less => i += 1,
                    std::cmp::Ordering::Equal => {
                        let sd = &mut self_vec[i].1;
                        let od = &b[j].1;
                        sd.control |= control || od.control;
                        sd.capture |= od.capture;
                        sd.via.extend_from_set(&od.via);
                        i += 1;
                        j += 1;
                    }
                    std::cmp::Ordering::Greater => unreachable!("all_existing verified"),
                }
            }
            return;
        }
        // Linear O(N + M) sorted two-pointer merge with exact pre-sized capacity.
        let b = other_arc.as_slice();
        let mut merged = Vec::with_capacity(exact_len);
        if let Some(self_vec) = Arc::get_mut(self_arc) {
            let old = std::mem::take(self_vec);
            let mut a_iter = old.into_iter().peekable();
            let mut j = 0;
            while let (Some((ak, _)), true) = (a_iter.peek(), j < b.len()) {
                match ak.cmp(&b[j].0) {
                    std::cmp::Ordering::Less => merged.push(a_iter.next().unwrap()),
                    std::cmp::Ordering::Greater => {
                        let (k, mut d) = b[j].clone();
                        d.control |= control;
                        merged.push((k, d));
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        let (k, mut d) = a_iter.next().unwrap();
                        let od = &b[j].1;
                        d.control |= control || od.control;
                        d.capture |= od.capture;
                        d.via.extend_from_set(&od.via);
                        merged.push((k, d));
                        j += 1;
                    }
                }
            }
            merged.extend(a_iter);
            for (k, od) in &b[j..] {
                let mut d = od.clone();
                d.control |= control;
                merged.push((k.clone(), d));
            }
            *self_vec = merged;
        } else {
            let a = self_arc.as_slice();
            let (mut i, mut j) = (0, 0);
            while i < a.len() && j < b.len() {
                match a[i].0.cmp(&b[j].0) {
                    std::cmp::Ordering::Less => {
                        merged.push(a[i].clone());
                        i += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        let (k, mut d) = b[j].clone();
                        d.control |= control;
                        merged.push((k, d));
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        let (k, mut d) = a[i].clone();
                        let od = &b[j].1;
                        d.control |= control || od.control;
                        d.capture |= od.capture;
                        d.via.extend_from_set(&od.via);
                        merged.push((k, d));
                        i += 1;
                        j += 1;
                    }
                }
            }
            merged.extend_from_slice(&a[i..]);
            for (k, od) in &b[j..] {
                let mut d = od.clone();
                d.control |= control;
                merged.push((k.clone(), d));
            }
            *self_arc = Arc::new(merged);
        }
    }
}

impl Serialize for DepMap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let entries = self.as_slice();
        let mut map = serializer.serialize_map(Some(entries.len()))?;
        for (k, v) in entries {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

impl<const N: usize> From<[(String, Dependency); N]> for DepMap {
    fn from(arr: [(String, Dependency); N]) -> Self {
        arr.into_iter().collect()
    }
}

impl std::ops::Index<&str> for DepMap {
    type Output = Dependency;
    fn index(&self, key: &str) -> &Self::Output {
        self.get(key).expect("no entry found for key")
    }
}

impl Extend<(String, Dependency)> for DepMap {
    fn extend<T: IntoIterator<Item = (String, Dependency)>>(&mut self, iter: T) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl FromIterator<(String, Dependency)> for DepMap {
    fn from_iter<T: IntoIterator<Item = (String, Dependency)>>(iter: T) -> Self {
        let mut map = Self::new();
        map.extend(iter);
        if let Some(arc) = &mut map.0
            && let Some(vec) = Arc::get_mut(arc)
        {
            vec.shrink_to_fit();
        }
        map
    }
}

impl IntoIterator for DepMap {
    type Item = (String, Dependency);
    type IntoIter = std::vec::IntoIter<(String, Dependency)>;
    fn into_iter(self) -> Self::IntoIter {
        match self.0 {
            None => Vec::new().into_iter(),
            Some(arc) => match Arc::try_unwrap(arc) {
                Ok(vec) => vec.into_iter(),
                Err(arc) => (*arc).clone().into_iter(),
            },
        }
    }
}

impl<'a> IntoIterator for &'a DepMap {
    type Item = (&'a String, &'a Dependency);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (String, Dependency)>,
        fn(&'a (String, Dependency)) -> (&'a String, &'a Dependency),
    >;
    fn into_iter(self) -> Self::IntoIter {
        fn pair((k, v): &(String, Dependency)) -> (&String, &Dependency) {
            (k, v)
        }
        self.as_slice().iter().map(pair)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Dependency {
    /// Include this read in action freshness guards. Provenance always includes it.
    pub capture: bool,
    pub source: SourceRef,
    pub span: ast::Span,
    pub via: NameSet,
    pub control: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct Expr {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<super::source::Origin>,
    pub kind: ExprKind,
    pub ty: ast::Type,
    pub span: ast::Span,
    pub dependencies: DepMap,
    pub computed_fields: NameSet,
    pub derived_depth: u32,
    pub evaluation_depth: u32,
}
#[derive(Clone, Debug, Serialize)]
pub enum ExprKind {
    Let {
        bindings: Vec<(String, Expr)>,
        body: Box<Expr>,
    },
    PairTransform {
        name: String,
        items: Box<Expr>,
        other: Option<Box<Expr>>,
        first: String,
        second: String,
        body: Box<Expr>,
    },
    Fold {
        items: Box<Expr>,
        initial: Box<Expr>,
        accumulator: String,
        binding: String,
        body: Box<Expr>,
    },
    Reference {
        owner: Option<Box<Expr>>,
        declaration: usize,
        key: Option<Box<Expr>>,
    },
    Transform {
        name: String,
        items: Box<Expr>,
        binding: String,
        body: Box<Expr>,
    },
    Match {
        value: Box<Expr>,
        arms: Vec<MatchArm<Expr>>,
    },
    Literal(ast::Value),
    Source(SourceRef),
    Derived {
        index: usize,
        name: String,
    },
    Binary(ast::BinaryOp, Box<Expr>, Box<Expr>),
    Unary(ast::UnaryOp, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Length(Box<Expr>),
    Record(Vec<(String, Expr)>),
    List(Vec<Expr>),
    Field(Box<Expr>, String),
    Call(String, Vec<Expr>),
    UserCall {
        name: String,
        arguments: Vec<Expr>,
    },
}
#[derive(Clone, Debug, Serialize)]
pub struct ReferenceAlias {
    pub consumer: Expr,
    pub exported: Expr,
}
#[derive(Clone, Debug, Serialize)]
pub enum Node {
    Fragment {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        children: Vec<Node>,
    },
    Host {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        operation: String,
        argument: Expr,
        event: Box<Event>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reference: Option<Expr>,
        attributes: BTreeMap<String, String>,
    },
    Slot {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        name: String,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        arguments: BTreeMap<String, Expr>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        fallback: Vec<Node>,
    },
    Scope {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        name: String,
        definition: DefinitionId,
        instance: UseId,
        props: BTreeMap<String, Expr>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        reference_aliases: Vec<ReferenceAlias>,
        children: Vec<Node>,
    },
    If {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        condition: Expr,
        yes: Vec<Node>,
        no: Vec<Node>,
    },
    Each {
        span: ast::Span,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        items: Expr,
        name: String,
        key: Expr,
        children: Vec<Node>,
    },
    Text {
        value: Expr,
    },
    Element {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        origins: Vec<super::source::Origin>,
        span: ast::Span,
        attribute_spans: BTreeMap<String, ast::Span>,
        tag: String,
        attributes: BTreeMap<String, String>,
        binding: Option<Binding>,
        events: BTreeMap<String, Event>,
        dynamic: BTreeMap<String, Expr>,
        children: Vec<Node>,
    },
}

impl Node {
    pub fn span(&self) -> ast::Span {
        match self {
            Self::Text { value } => value.span,
            Self::Slot { span, .. }
            | Self::Scope { span, .. }
            | Self::Host { span, .. }
            | Self::Fragment { span, .. }
            | Self::If { span, .. }
            | Self::Each { span, .. }
            | Self::Element { span, .. } => *span,
        }
    }
    pub fn span_mut(&mut self) -> &mut ast::Span {
        match self {
            Self::Text { value } => &mut value.span,
            Self::Slot { span, .. }
            | Self::Scope { span, .. }
            | Self::Host { span, .. }
            | Self::Fragment { span, .. }
            | Self::If { span, .. }
            | Self::Each { span, .. }
            | Self::Element { span, .. } => span,
        }
    }
    pub fn origins(&self) -> &[super::source::Origin] {
        match self {
            Self::Text { value } => &value.origins,
            Self::Slot { origins, .. }
            | Self::Scope { origins, .. }
            | Self::Host { origins, .. }
            | Self::Fragment { origins, .. }
            | Self::If { origins, .. }
            | Self::Each { origins, .. }
            | Self::Element { origins, .. } => origins,
        }
    }
    pub fn origins_mut(&mut self) -> &mut Vec<super::source::Origin> {
        match self {
            Self::Text { value } => &mut value.origins,
            Self::Slot { origins, .. }
            | Self::Scope { origins, .. }
            | Self::Host { origins, .. }
            | Self::Fragment { origins, .. }
            | Self::If { origins, .. }
            | Self::Each { origins, .. }
            | Self::Element { origins, .. } => origins,
        }
    }
}
pub(crate) use super::resolver::Resolver;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn dep(name: &str, line: usize, capture: bool, control: bool, via: &[&str]) -> Dependency {
        Dependency {
            capture,
            source: SourceRef::Local {
                name: name.to_owned(),
            },
            span: ast::Span {
                line,
                column: 1,
                ..ast::Span::default()
            },
            via: via.iter().map(|s| (*s).to_owned()).collect(),
            control,
        }
    }

    #[test]
    fn ir_expr_and_metadata_stay_compact() {
        assert_eq!(std::mem::size_of::<DepMap>(), std::mem::size_of::<usize>());
        assert_eq!(std::mem::size_of::<NameSet>(), std::mem::size_of::<usize>());
        assert!(std::mem::size_of::<Dependency>() <= 144);
        assert!(std::mem::size_of::<Expr>() <= 240);
    }

    #[test]
    fn name_set_serializes_identically_to_btree_set_and_shares_arcs() {
        let empty = NameSet::new();
        assert_eq!(
            serde_json::to_string(&empty).unwrap(),
            serde_json::to_string(&BTreeSet::<String>::new()).unwrap()
        );

        let a: NameSet = ["b", "a", "b"].into_iter().map(str::to_owned).collect();
        let b: NameSet = ["c", "a"].into_iter().map(str::to_owned).collect();
        let mut shared_target = NameSet::new();
        shared_target.extend_from_set(&a);
        assert!(Arc::ptr_eq(
            shared_target.0.as_ref().unwrap(),
            a.0.as_ref().unwrap()
        ));

        // Shared merge allocates a fresh sorted union without mutating `a`.
        shared_target.extend_from_set(&b);
        assert_eq!(a.len(), 2);
        assert_eq!(shared_target.len(), 3);

        // Uniquely owned merge reuses storage cleanly.
        let c: NameSet = ["d", "a"].into_iter().map(str::to_owned).collect();
        shared_target.extend_from_set(&c);
        let expected: BTreeSet<String> = ["a", "b", "c", "d"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(
            serde_json::to_string(&shared_target).unwrap(),
            serde_json::to_string(&expected).unwrap()
        );
    }

    #[test]
    fn dep_map_serializes_identically_and_preserves_first_seen_merge() {
        let mut left = DepMap::single("x".to_owned(), dep("first", 10, false, false, &["d1"]));
        let left_snapshot = left.clone();
        let right = DepMap::from([
            ("x".to_owned(), dep("second", 20, true, false, &["d2"])),
            ("a".to_owned(), dep("added", 30, false, false, &[])),
        ]);

        // Merging into a shared DepMap must not mutate `left_snapshot`.
        left.merge_from(&right, true);
        assert!(!left_snapshot["x"].control);
        assert!(!left_snapshot["x"].capture);
        assert_eq!(left_snapshot.len(), 1);

        // First-seen span/source wins; flags and `via` union; keys stay sorted.
        assert_eq!(left["x"].span.line, 10);
        assert!(left["x"].capture);
        assert!(left["x"].control);
        assert!(left["x"].via.contains("d1"));
        assert!(left["x"].via.contains("d2"));
        assert!(left["a"].control);

        // Second merge into now-uniquely-owned `left` updates in place.
        let extra = DepMap::single("a".to_owned(), dep("ignored", 99, true, false, &["d3"]));
        left.merge_from(&extra, false);
        assert_eq!(left["a"].span.line, 30);
        assert!(left["a"].capture);
        assert!(left["a"].via.contains("d3"));

        let mut expected = BTreeMap::new();
        for (k, v) in &left {
            expected.insert(k.clone(), v.clone());
        }
        assert_eq!(
            serde_json::to_string(&left).unwrap(),
            serde_json::to_string(&expected).unwrap()
        );
    }
}
