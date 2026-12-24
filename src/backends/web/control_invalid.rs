//! Opt-in native control refusal events; unchanged runtime for older programs.
use crate::ir::{Node, Program};

pub(crate) fn present(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Element {
            tag,
            events,
            children,
            ..
        } => {
            (["input", "textarea"].contains(&tag.as_str()) && events.contains_key("valuerejected"))
                || present(children)
        }
        Node::Fragment { children, .. }
        | Node::Scope { children, .. }
        | Node::Each { children, .. } => present(children),
        Node::Slot { fallback, .. } => present(fallback),
        Node::If { yes, no, .. } => present(yes) || present(no),
        _ => false,
    })
}

pub(crate) fn runtime(program: &Program, mut source: String) -> String {
    if !program.actors.iter().any(|a| a.all_views().any(present)) {
        return source;
    }
    assert_eq!(
        source.matches("event==='invalid'||").count(),
        1,
        "control event hook changed"
    );
    source = source.replacen(
        "event==='invalid'||",
        "event==='invalid'||event==='valuerejected'||",
        1,
    );
    // Keep the established native runtime sources byte-stable. These exact,
    // feature-gated hooks also apply to embedded and static execution bundles.
    for (old, new) in [
        (
            "if(name==='invalid')return {issues:e.issues};",
            "if(name==='invalid'||name==='valuerejected')return {issues:e.issues};",
        ),
        (
            "const controlStates=new WeakMap();",
            r#"const controlStates=new WeakMap();
function controlValueRejected(a,r,deliver){
 if(!r.n.events.valuerejected||!['input','textarea'].includes(r.n.tag))return;
 if(!admitInteraction(a,r,null,null,true))return;
 const c=controlStates.get(r.el);if(!c)return;
 c.draft=true;c.invalid=true;
 setStatus(a,'Input rejected: INPUT_REJECTED');
 deliver('valuerejected',{issues:[{index:0,code:'value_rejected'}]},null,false,true);
}
function controlInputPreflight(r){
 if(!r.n.events.valuerejected)return;
 for(const name of ['input','change']){const binding=r.n.events[name];if(binding)typed(interactionPayload(name,{},r.el),binding.payload);}
}"#,
        ),
        (
            "const b=n.binding;if(!b)return;",
            "const b=n.binding;if(!b){if(!n.events.valuerejected||el.readOnly||!admitInteraction(a,r,null,null,true))return;try{controlInputPreflight(r);}catch{controlValueRejected(a,r,deliver);return false;}return;}",
        ),
        (
            "try{\n    if(uix&&n.tag==='select')",
            "try{\n    controlInputPreflight(r);\n    if(uix&&n.tag==='select')",
        ),
        (
            "catch{contentRelease(a,contentOwner);c.invalid=true;if(overBytes())setStatus(a,'Input rejected: INPUT_REJECTED');return;}",
            "catch{contentRelease(a,contentOwner);c.invalid=true;if(overBytes())setStatus(a,'Input rejected: INPUT_REJECTED');controlValueRejected(a,r,deliver);return n.events.valuerejected?false:undefined;}",
        ),
        (
            "{contentRelease(a,contentOwner);c.invalid=true;return;}",
            "{contentRelease(a,contentOwner);c.invalid=true;controlValueRejected(a,r,deliver);return n.events.valuerejected?false:undefined;}",
        ),
        (
            "try{setState(a,b.state.split('.'),value);c.model=value;c.invalid=false;render(a);schedule();}",
            "if(n.events.valuerejected){try{setState(a,b.state.split('.'),value);}catch{contentRelease(a,contentOwner);controlValueRejected(a,r,deliver);return false;}c.model=value;c.invalid=false;try{render(a);schedule();}finally{contentRelease(a,contentOwner);}return;}\n   try{setState(a,b.state.split('.'),value);c.model=value;c.invalid=false;render(a);schedule();}",
        ),
        (
            "publish();c.suppress={raw:el.value,rejected:false};deliver('input',e);",
            "const refused=publish()===false;c.suppress=refused?{raw,rejected:false,refusal:{value:el.value,model:c.model}}:{raw:el.value,rejected:false};if(refused)r.skippedInput=e;deliver('input',e);",
        ),
        (
            "if(c.suppress!==null){const {raw,rejected}=c.suppress;const duplicate=raw===el.value||rejected&&controlText(r,c.model)===el.value;c.suppress=null;if(duplicate){if(rejected)restore();r.skippedInput=e;return;}}",
            "if(c.suppress!==null){const {raw,rejected,refusal}=c.suppress;const duplicate=raw===el.value||rejected&&controlText(r,c.model)===el.value||refusal&&(refusal.value===el.value||!Object.is(refusal.model,c.model)&&c.model!==undefined&&controlText(r,c.model)===el.value);c.suppress=null;if(duplicate){if(rejected)restore();else if(refusal){const value=Object.is(refusal.model,c.model)?refusal.value:controlText(r,c.model);if(el.value!==value)el.value=value;}r.skippedInput=e;return;}}",
        ),
        (
            "   publish();\n });",
            "   if(publish()===false)r.skippedInput=e;\n });",
        ),
        (
            "if(textEdit&&c.echoes.size&&!c.invalid)return;restore();});",
            "if(textEdit&&c.echoes.size&&!c.invalid)return;if(n.events.valuerejected&&c.invalid)return;restore();});",
        ),
        (
            "function deliver(event,e,activationContext=null,commitExit=false){",
            "function deliver(event,e,activationContext=null,commitExit=false,controlRefusal=false){",
        ),
        (
            "let inspectionPayload;",
            "if(n.events.valuerejected){const c=controlStates.get(el);if(['focus','blur','textkeydown'].includes(event)&&(binding.reads_payload||binding.policy)&&(c?.invalid||c?.composing||e.isComposing))return;if(['input','change'].includes(event)){if(c?.composing||e.isComposing||n.binding&&c?.invalid)return;if(!admitInteraction(a,r,null,null,true))return;try{controlInputPreflight(r);}catch{controlValueRejected(a,r,deliver);return;}}}\n     let inspectionPayload;",
        ),
        (
            "inspectionPayload,['input','change','textkeydown'].includes(event),commitExit)",
            "inspectionPayload,controlRefusal||['input','change','textkeydown'].includes(event),commitExit)",
        ),
        (
            "binding.payload):null;}catch{return;}\n     const admit=",
            "binding.payload):null;}catch{if(['input','change'].includes(event))controlValueRejected(a,r,deliver);return;}\n     const admit=",
        ),
        (
            "commitExit);if(!admit())return;\n     if(binding.policy)",
            "commitExit);if(!admit())return;\n     if(['input','change'].includes(event)&&n.events.valuerejected){const c=controlStates.get(el);if(c)c.invalid=false;}\n     if(binding.policy)",
        ),
    ] {
        assert_eq!(
            source.matches(old).count(),
            1,
            "control refusal runtime hook changed: {old}"
        );
        source = source.replacen(old, new, 1);
    }
    source
}
