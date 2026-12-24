//! Input-site declarations (IFC-FLOW2, LAB-041).
//!
//! `input="name"` on a view element names a user-input site (v1 section 3).
//! This pass runs on the source tree before any other check, in every
//! compilation, with or without a contract: it validates each declaration,
//! records which element it names, and removes the attribute, so that naming
//! a site reaches neither the typed view nor the emitted page.
use crate::Diagnostic;
use crate::ast::{Actor, Attribute, Node, Program, Span};
use std::collections::{BTreeMap, BTreeSet};

const ATTRIBUTE: &str = "input";

/// Identifies a source element across the compiler's own copies of it. It is
/// used only inside one compilation and is never part of an input ID.
type ElementKey = (Option<usize>, usize, usize, Option<(usize, usize)>);

fn key(span: Span) -> Option<ElementKey> {
    (!span.generated).then(|| {
        (
            span.file,
            span.line,
            span.column,
            span.range.map(|range| (range.start, range.end)),
        )
    })
}

/// The named input sites of one program.
#[derive(Clone, Debug, Default)]
pub struct Sites {
    elements: BTreeMap<ElementKey, String>,
    declared: BTreeMap<String, Span>,
    generic: BTreeMap<String, Option<ElementKey>>,
}

impl Sites {
    /// The input ID of the site the element at `span` declares, if any.
    pub fn at(&self, span: Span) -> Option<&str> {
        key(span)
            .and_then(|key| self.elements.get(&key))
            .map(String::as_str)
    }
    /// Every declared input ID with the span of its element.
    pub fn declared(&self) -> &BTreeMap<String, Span> {
        &self.declared
    }
    /// Whether `owner` is a component with type parameters. Its instances
    /// carry compiler-chosen names, so its sites are found by element only.
    pub fn generic(&self, owner: &str) -> bool {
        self.generic.contains_key(owner)
    }
    /// The source identity of the generic component declared at `span`.
    pub fn generic_at(&self, span: Span) -> Option<&str> {
        let at = key(span)?;
        let mut found = self
            .generic
            .iter()
            .filter(|(_, declared)| **declared == Some(at))
            .filter_map(|(owner, _)| owner.strip_prefix("component:"));
        let owner = found.next()?;
        found.next().is_none().then_some(owner)
    }
}

fn fault(text: &str, span: Span) -> Diagnostic {
    Diagnostic::new("INPUT_SITE", text, span.line, span.column).at_span(span)
}

struct Walk<'a> {
    sites: Sites,
    /// Components that declare a property called `input`; on their tags the
    /// attribute is that property and not a site declaration.
    input_properties: &'a BTreeSet<String>,
}

impl Walk<'_> {
    fn nodes(
        &mut self,
        owner: Option<&str>,
        names: &mut BTreeSet<String>,
        nodes: &mut [Node],
    ) -> Result<(), Diagnostic> {
        for node in nodes {
            match node {
                Node::Text { .. } => (),
                Node::Outlet { children, .. } => self.nodes(owner, names, children)?,
                Node::If { yes, no, .. } => {
                    self.nodes(owner, names, yes)?;
                    self.nodes(owner, names, no)?;
                }
                Node::Each { children, .. } => self.nodes(owner, names, children)?,
                Node::Element {
                    span,
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    self.element(owner, names, *span, tag, attributes)?;
                    self.nodes(owner, names, children)?;
                }
            }
        }
        Ok(())
    }

    fn element(
        &mut self,
        owner: Option<&str>,
        names: &mut BTreeSet<String>,
        span: Span,
        tag: &str,
        attributes: &mut Vec<Attribute>,
    ) -> Result<(), Diagnostic> {
        let component = tag.chars().next().is_some_and(|c| c.is_ascii_uppercase());
        if component && self.input_properties.contains(tag) {
            return Ok(());
        }
        let mut declared = None;
        for attribute in attributes.iter() {
            match attribute {
                Attribute::Static {
                    span, name, value, ..
                } if name == ATTRIBUTE => {
                    if declared.replace((*span, value.clone())).is_some() {
                        return Err(fault("an element declares at most one input site", *span));
                    }
                }
                Attribute::Dynamic { span, name, .. } if name == ATTRIBUTE => {
                    return Err(fault(
                        "an input site name is a static literal, not an expression",
                        *span,
                    ));
                }
                Attribute::Static { .. }
                | Attribute::Dynamic { .. }
                | Attribute::Types { .. }
                | Attribute::Bind { .. }
                | Attribute::Event { .. } => (),
            }
        }
        let Some((at, name)) = declared else {
            return Ok(());
        };
        let Some(owner) = owner else {
            return Err(fault(
                "a behavior body cannot declare an input site; name the site in the actor or component view",
                at,
            ));
        };
        if !super::contract::valid_input_name(&name) {
            return Err(fault(
                "an input site name is a lowercase letter followed by at most 63 lowercase letters, digits or underscores",
                at,
            ));
        }
        let eligible = if component || tag == "slot" {
            false
        } else if tag == "host" {
            attributes.iter().any(
                |attribute| matches!(attribute, Attribute::Static { name, .. } if name == "capability"),
            )
        } else {
            attributes.iter().any(|attribute| {
                matches!(attribute, Attribute::Bind { .. } | Attribute::Event { .. })
            })
        };
        if !eligible {
            return Err(fault(
                "an input site is a native control with a binding, a native element with an event handler, or a host view",
                at,
            ));
        }
        if !names.insert(name.clone()) {
            return Err(fault(
                "input site names are unique within their actor or component",
                at,
            ));
        }
        let Some(element) = key(span) else {
            return Err(fault("an input site is declared on a source element", at));
        };
        let id = format!("{owner}/{name}");
        if self.sites.elements.insert(element, id.clone()).is_some() {
            return Err(fault("an element declares at most one input site", at));
        }
        self.sites.declared.insert(id, span);
        attributes.retain(
            |attribute| !matches!(attribute, Attribute::Static { name, .. } if name == ATTRIBUTE),
        );
        Ok(())
    }

    fn actor(&mut self, owner: Option<&str>, actor: &mut Actor) -> Result<(), Diagnostic> {
        let mut names = BTreeSet::new();
        self.nodes(owner, &mut names, &mut actor.view)?;
        for surface in &mut actor.surfaces {
            self.nodes(owner, &mut names, &mut surface.view)?;
        }
        Ok(())
    }
}

/// Validate, record and remove every `input` attribute of `program`.
pub fn collect(program: &mut Program) -> Result<Sites, Diagnostic> {
    let input_properties = program
        .components
        .iter()
        .filter(|component| component.props.iter().any(|prop| prop.name == ATTRIBUTE))
        .map(|component| component.name.clone())
        .collect();
    let mut walk = Walk {
        sites: Sites::default(),
        input_properties: &input_properties,
    };
    for actor in &mut program.actors {
        let owner = format!("actor:{}", actor.name);
        walk.actor(Some(&owner), actor)?;
    }
    for component in &mut program.components {
        let owner = format!("component:{}", component.name);
        if !component.type_parameters.is_empty() {
            walk.sites
                .generic
                .insert(owner.clone(), key(component.span));
        }
        walk.nodes(Some(&owner), &mut BTreeSet::new(), &mut component.view)?;
    }
    for behavior in &mut program.behaviors {
        walk.actor(None, &mut behavior.body)?;
    }
    Ok(walk.sites)
}
