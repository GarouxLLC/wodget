//! Lexical checking context. A component definition has no actor or authority.
use crate::ast::*;

#[derive(Clone, Copy)]
pub(crate) struct Environment<'a> {
    pub references: &'a [Reference],
    pub interactions: &'a [Interaction],
    pub name: &'a str,
    pub reads: &'a [String],
    pub uses: &'a [String],
    pub state: &'a [State],
    pub derived: &'a [Derived],
    pub resources: &'a [Resource],
    pub actions: &'a [Action],
    pub outputs: &'a [Parameter],
    pub slots: &'a [Slot],
    pub component: bool,
}
impl<'a> Environment<'a> {
    pub fn function(function: &'a Function) -> Self {
        Self {
            references: &[],
            interactions: &[],
            name: &function.name,
            reads: &[],
            uses: &[],
            state: &[],
            derived: &[],
            resources: &[],
            actions: &[],
            outputs: &[],
            slots: &[],
            component: false,
        }
    }
    pub fn actor(actor: &'a Actor) -> Self {
        Self {
            references: &actor.references,
            interactions: &actor.interactions,
            name: &actor.name,
            reads: &actor.reads,
            uses: &actor.uses,
            state: &actor.state,
            derived: &actor.derived,
            resources: &actor.resources,
            actions: &actor.actions,
            outputs: &[],
            slots: &[],
            component: false,
        }
    }
    pub fn component(component: &'a Component) -> Self {
        Self {
            references: &component.references,
            interactions: &[],
            name: &component.name,
            reads: &[],
            uses: &[],
            state: &component.state,
            derived: &[],
            resources: &[],
            actions: &component.actions,
            outputs: &component.events,
            slots: &component.slots,
            component: true,
        }
    }
    pub fn parameters(&self, name: &str) -> Option<&'a [Parameter]> {
        self.actions
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.parameters.as_slice())
            .or_else(|| {
                self.outputs
                    .iter()
                    .find(|e| e.name == name)
                    .map(std::slice::from_ref)
            })
    }
}
