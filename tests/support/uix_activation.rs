use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    ast::*,
    check::{self, Policy},
    parser,
    providers::{Binding, Transport},
    web::{self, profile::Profile},
};

pub const SOURCE: &str = r#"app "Trusted activation" {layout workspace;
 type ClipboardText=text{max_utf8_bytes:400000;};
 type CopyStatus=enum{values:["copied"];};
 type PrintStatus=enum{values:["requested"];};
 type ErrorCode=enum{values:["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"];};
 type Retry=enum{values:["never","explicit","reconcile"];};
 type Message=text{max_utf8_bytes:512;};
 record Problem{code:ErrorCode;retry:Retry;message:Message;}
 record CopyInput{text:ClipboardText;}
 record PrintInput{}
 union CopyReply{Ok(CopyStatus);Error(Problem);}
 union PrintReply{Ok(PrintStatus);Error(Problem);}
 capability copy mutation(CopyInput)->CopyReply;
 capability print mutation(PrintInput)->PrintReply;
 actor main{uses copy,print;
  state content:ClipboardText="Synthetic 😀";
  state copy_status:text="Ready";
  state print_status:text="Ready";
  state follow:text="Ready";
  state mounted:bool=true;
  action toggle(){set mounted=!mounted;}
  action change(){set content=ClipboardText::literal("Changed");}
  action ordinary(){let result=await copy(CopyInput{text:content});match(result){Ok(value)=>{set follow="unexpected";}Error(error)=>{set follow=text(error.code);}}}
  action copied(result:outcome<CopyReply>){
   match(result){
    Returned(reply)=>{match(reply){Ok(value)=>{set copy_status=text(value);let follow_reply=await copy(CopyInput{text:content});match(follow_reply){Ok(follow_value)=>{set follow="unexpected";}Error(problem)=>{set follow=text(problem.code);}}}Error(error)=>{set copy_status=text(error.code);}}}
    Failed(error)=>{set copy_status=text(error.code);}
    Unknown(error)=>{set copy_status="unknown";}
    Cancelled=>{set copy_status="cancelled";}
   }
  }
  action printed(result:outcome<PrintReply>){
   match(result){Returned(reply)=>{match(reply){Ok(value)=>{set print_status=text(value);}Error(error)=>{set print_status=text(error.code);}}}Failed(error)=>{set print_status=text(error.code);}Unknown(error)=>{set print_status="unknown";}Cancelled=>{set print_status="cancelled";}}
  }
  view{
   {#if mounted}<button class="copy" activate:click={copy(CopyInput{text:content})} on:activation={copied(event)}>Copy</button>{/if}
   <button class="print" activate:click={print(PrintInput{})} on:activation={printed(event)}>Print</button>
   <button class="ordinary" on:click={ordinary()}>Ordinary call</button>
   <button class="toggle" on:click={toggle()}>Toggle</button>
   <button class="change" on:click={change()}>Change</button>
   <p class="copy-status">{copy_status}</p><p class="print-status">{print_status}</p><p class="follow">{follow}</p>
  }
 }
}"#;

pub fn policy(p: &Program) -> Policy {
    let mut policy = crate::uix_service_policy::schemas(p);
    policy.actors.get_mut("main").unwrap().uses =
        p.operations.iter().map(|op| op.name.clone()).collect();
    for op in &p.operations {
        let name = op.name.clone();
        policy.operations.insert(
            name.clone(),
            check::OperationPolicy {
                invalidates: vec![],
                kind: op.kind,
                input: op.input.clone(),
                output: op.output.clone(),
                binding: name.clone(),
            },
        );
        policy.providers.insert(
            name,
            Binding {
                transport: Transport::Host,
                adapter: Some(
                    if op.name == "print" {
                        "print_page"
                    } else {
                        "clipboard_write"
                    }
                    .into(),
                ),
                path: String::new(),
                configuration: None,
            },
        );
    }
    policy
}
pub fn compile(source: &str) -> Result<Artifacts, Diagnostic> {
    let p = parser::parse(source)?;
    let policy = policy(&p);
    Ok(web::emit(&check::check_profile(
        &p,
        &policy,
        Profile::Uix1,
    )?))
}

pub fn clipboard_only(p: &mut Program) {
    p.operations.retain(|op| op.name != "print");
    let main = p.actors.iter_mut().find(|a| a.name == "main").unwrap();
    main.uses.retain(|name| name != "print");
    main.actions.retain(|action| action.name != "printed");
    main.view.retain(|node|!matches!(node,Node::Element{attributes,..} if attributes.iter().any(|a|matches!(a,Attribute::Static{name,value,..} if name=="class"&&value=="print"))));
}
