//! Closed host plans. Slots contain typed values; nodes describe identities and host operations.
use crate::ast::Type;
use serde::Serialize;
use std::collections::BTreeMap;
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    Fragment {
        id: usize,
        children: Vec<Node>,
    },
    Host {
        operation: String,
        slot: usize,
        event: Event,
        attrs: BTreeMap<String, String>,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        dynamic: BTreeMap<String, usize>,
    },
    Text {
        slot: usize,
    },
    Scope {
        instance: usize,
        definition: usize,
        slot: usize,
        name: String,
        #[serde(rename = "referenceAliases", skip_serializing_if = "Vec::is_empty")]
        reference_aliases: Vec<[usize; 2]>,
        children: Vec<Node>,
    },
    If {
        slot: usize,
        yes: Vec<Node>,
        no: Vec<Node>,
    },
    Each {
        slot: usize,
        body: Vec<Node>,
    },
    Element {
        tag: String,
        attrs: BTreeMap<String, String>,
        binding: Option<Binding>,
        events: BTreeMap<String, Event>,
        dynamic: BTreeMap<String, usize>,
        children: Vec<Node>,
    },
}
#[derive(Serialize)]
pub struct Binding {
    pub property: String,
    pub state: String,
    pub slot: usize,
    #[serde(rename = "type")]
    pub ty: Type,
}
#[derive(Serialize)]
pub struct Event {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation: Option<Activation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<EventPolicy>,
    pub reads_payload: bool,
    pub action: String,
    pub evaluator: usize,
    pub captures: Vec<usize>,
    pub payload: Type,
}
#[derive(Serialize)]
pub struct Activation {
    pub operation: String,
    pub evaluator: usize,
    pub captures: Vec<usize>,
}
#[derive(Serialize)]
pub struct EventPolicy {
    pub evaluator: usize,
    pub captures: Vec<usize>,
}
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Descriptor {
    Scope {
        instance: usize,
        body: Vec<Descriptor>,
    },
    Value {
        #[serde(rename = "type")]
        ty: Type,
    },
    If {
        yes: Vec<Descriptor>,
        no: Vec<Descriptor>,
    },
    Each {
        #[serde(rename = "keyType")]
        key_type: Type,
        body: Vec<Descriptor>,
    },
}
