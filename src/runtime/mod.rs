//! Generated execution support; browser DOM effects are supplied by the web host.
mod authority;
mod broker;
mod document_wire;
mod documents;
mod execution;
mod instances;
mod invalidation;
mod lifetime;
mod outcomes;
mod outputs;
pub(crate) mod provider;
mod provider_relays;
pub(crate) mod provider_transport;
mod queries;
mod reference_registry;
mod references;
pub mod resource_state;
mod resources;
mod scheduler;
mod state;
mod values;
pub(crate) use values::TYPE_TABLES;
pub(crate) fn emit(documents: bool) -> String {
    emit_parts(
        Parts {
            broker: broker::SOURCE,
            session: "",
            outcomes: outcomes::SOURCE,
            resources: resources::SOURCE,
            queries: queries::SOURCE,
            authority: authority::SOURCE,
            invalidation: invalidation::SOURCE,
        },
        documents,
    )
}

pub(crate) fn emit_provider(documents: bool) -> String {
    emit_parts(
        Parts {
            broker: provider::BROKER,
            session: provider::SESSION,
            outcomes: outcomes::PROVIDER,
            resources: resources::PROVIDER,
            queries: queries::PROVIDER,
            authority: authority::PROVIDER,
            invalidation: provider_relays::SOURCE,
        },
        documents,
    )
}

struct Parts<'a> {
    broker: &'a str,
    session: &'a str,
    outcomes: &'a str,
    resources: &'a str,
    queries: &'a str,
    authority: &'a str,
    invalidation: &'a str,
}
fn emit_parts(parts: Parts<'_>, has_documents: bool) -> String {
    let Parts {
        broker,
        session,
        outcomes,
        resources,
        queries,
        authority,
        invalidation,
    } = parts;
    let store_js = if has_documents {
        crate::values::documents::store_javascript()
    } else {
        "function createDocumentValueStore(){fail('DOCUMENT_TYPE');}".to_owned()
    };
    [
        resource_state::emit().as_str(),
        crate::execution::outcome::emit().as_str(),
        crate::execution::session::emit().as_str(),
        values::SOURCE,
        store_js.as_str(),
        documents::SOURCE,
        document_wire::SOURCE,
        crate::forms::javascript::SOURCE,
        crate::values::javascript::SOURCE,
        lifetime::SOURCE,
        scheduler::SOURCE,
        state::SOURCE,
        instances::SOURCE,
        references::SOURCE,
        reference_registry::SOURCE,
        broker,
        session,
        outcomes,
        invalidation,
        authority,
        execution::SOURCE,
        outputs::SOURCE,
        resources,
        crate::resources::javascript::SOURCE,
        queries,
    ]
    .join("\n")
}
