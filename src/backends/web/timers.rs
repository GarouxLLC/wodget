//! Typed, owned one-shot lifecycle service. Admission is pure; timer IO is emitted.
use crate::{
    Diagnostic,
    ast::{Operation, OperationKind, Program, Type},
    providers::Binding,
};
use std::collections::BTreeMap;

pub(crate) fn admit(
    program: &Program,
    op: &Operation,
    binding: &Binding,
) -> Result<Binding, Diagnostic> {
    let fields = |ty: &Type| -> Option<BTreeMap<&str, &Type>> {
        let Type::Record(name) = ty else { return None };
        Some(
            program
                .records
                .iter()
                .find(|r| &r.name == name)?
                .fields
                .iter()
                .map(|f| (f.name.as_str(), &f.ty))
                .collect(),
        )
    };
    let input = BTreeMap::from([("milliseconds", &Type::Number), ("token", &Type::Text)]);
    if op.kind != OperationKind::View
        || binding.configuration.is_some()
        || fields(&op.input).as_ref() != Some(&input)
        || fields(&op.output).is_none_or(|f| !f.is_empty())
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "timer_once requires view({milliseconds:number, token:text}) -> an empty record, without configuration",
            1,
            1,
        ));
    }
    Ok(binding.clone())
}

pub(crate) const SOURCE: &str = r#"
hostAdapters.timer_once={
 validate(value){if(!Number.isSafeInteger(value.milliseconds)||value.milliseconds<0||value.milliseconds>__IFC_LIMIT_countdown_ms__)fail('TIMER_RANGE');},
 create:(root,emit,{signal,onDispose})=>{
   let active=false,disposed=false,handle=null,current=null;
   const cancel=()=>{clearTimeout(handle);handle=null;};
   const restart=()=>{cancel();if(active&&!disposed&&current)handle=setTimeout(()=>{handle=null;if(!disposed&&!signal.aborted)emit({});},current.milliseconds);};
   onDispose(cancel);
   return {update(value){current=value;restart();},activate(){active=true;restart();},dispose(){disposed=true;cancel();}};
 }
};
"#;
