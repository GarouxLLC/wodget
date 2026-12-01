//! Closed document service contracts. Reader/editor presentation lives in
//! separate target modules; these operations only convert admitted values.
use super::service_contracts::{enumeration, fields, result};
use crate::{Diagnostic, ast::*, providers::Binding};

fn unsigned_count(p: &Program, ty: &Type) -> bool {
    let Type::Record(name) = ty else { return false };
    matches!(
        p.scalars.get(name),
        Some(crate::values::Scalar::Integer {
            bits: 32,
            signed: false
        })
    )
}

pub(crate) fn admit(p: &Program, op: &Operation, binding: &Binding) -> Result<Binding, Diagnostic> {
    let adapter = binding.adapter.as_deref().unwrap_or("");
    let parse = adapter == "document_parse";
    let config = binding.configuration.as_ref();
    let configuration = config.is_none()
        || config.is_some_and(|v| {
            v.as_object().is_some_and(|o| {
                o.len() == 1
                    && o.get("references")
                        .is_some_and(serde_json::Value::is_boolean)
            })
        });
    let input = fields(p, &op.input);
    let input_valid = input.as_ref().is_some_and(|f| {
        f.len() == 2
            && f.get(if parse { "source" } else { "document" })
                == Some(if parse {
                    &Type::DocText
                } else {
                    &Type::Document
                })
            && f.get("format")
                .is_some_and(|t| enumeration(p, t, &["markdown", "plain"]))
    });
    let output_valid = result(p, &op.output, |t| {
        let Some(f) = fields(p, t) else { return false };
        if !parse {
            return f.len() == 1 && f.get("text") == Some(&Type::DocText);
        }
        if f.len() != 3
            || f.get("document") != Some(&Type::Document)
            || !f
                .get("omitted_warnings")
                .is_some_and(|t| unsigned_count(p, t))
        {
            return false;
        }
        let Some(Type::List(warning)) = f.get("warnings") else {
            return false;
        };
        let Some(w) = fields(p, warning) else {
            return false;
        };
        w.len() == 3
            && w.get("code").is_some_and(|t| {
                enumeration(
                    p,
                    t,
                    &[
                        "unsupported_syntax",
                        "raw_html",
                        "link_rejected",
                        "image_rejected",
                        "reference_invalid",
                        "table_irregular",
                        "depth_flattened",
                    ],
                )
            })
            && ["line", "column"]
                .iter()
                .all(|k| w.get(*k).is_some_and(|t| t == &Type::Number))
    });
    if !p.native_profile
        || !matches!(adapter, "document_parse" | "document_export")
        || op.kind != OperationKind::Query
        || !binding.path.is_empty()
        || !configuration
        || !input_valid
        || !output_valid
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "document services require the UIX-07 typed parse/export ServiceResult contract and optional references:boolean configuration",
            0,
            0,
        ));
    }
    Ok(binding.clone())
}

pub(crate) const SOURCE: &str = r#"
function documentServiceRequest(op,arg,signal,context){
 if(!context||context.actor.config.name!==op.actor)fail('DOCUMENT_OWNER');
 if(signal.aborted||!context.live())fail('CANCELLED');
 const a=context.actor,transaction={},entry=contentRoot(a,transaction),options={references:!!op.provider.configuration?.references},policy=context.policy??documentLinkPolicy(a);
 try{
  let value;
  if(op.provider.adapter==='document_parse')value=contentStore.parse(entry.owner,entry.root,arg.source,arg.format,policy,options);
  else value={text:contentStore.exportText(entry.owner,entry.root,arg.document,arg.format,policy,options)};
  // Exact integer scalars use canonical decimal strings in actor values.
  if(op.provider.adapter==='document_parse')value={...value,omitted_warnings:String(value.omitted_warnings),warnings:value.warnings};
  const reply=typedLocal(a,{tag:'Ok',value},op.output);
  if(signal.aborted||!context.live())fail('CANCELLED');contentAdopt(a,context.holder,transaction);return reply;
 }catch(e){
  if(e.code)throw e;
  const code=['Limit','limit_exceeded'].includes(e.message)?'limit_exceeded':e.message==='Owner'||e.message==='Retired'?'stale_owner':'invalid_input';
  return typedLocal(a,{tag:'Error',value:{code,retry:'never',message:code==='limit_exceeded'?'Document limit exceeded.':'Document could not be converted.'}},op.output);
 }finally{contentRelease(a,transaction);}
}
"#;
