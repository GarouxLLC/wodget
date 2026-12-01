use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    ast::*,
    check::{self, Policy},
    parser,
    providers::{Binding, Transport},
    web::{self, profile::Profile},
};

pub const SOURCE: &str = r#"app "Registered scrolling" { layout workspace;
 type ScrollBlock=enum {values:["start","center","end","nearest"];};
 type ScrollBehavior=enum {values:["instant","smooth"];};
 type ScrollStatus=enum {values:["applied","not_mounted"];};
 type ErrorCode=enum {values:["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"];};
 type Retry=enum {values:["never","explicit","reconcile"];};
 type Message=text {max_utf8_bytes:512;};
 record Problem {code:ErrorCode;retry:Retry;message:Message;}
 record ScrollInput {target:element_ref<element>;block:ScrollBlock;behavior:ScrollBehavior;}
 union ScrollReply {Ok(ScrollStatus);Error(Problem);}
 capability scroll mutation(ScrollInput)->ScrollReply;
 actor main {
  uses scroll;
  ref scroller:element_ref<scroll_container>;
  ref target:element_ref<element>;
  ref absent:element_ref<element>;
  ref outside:element_ref<element>;
  state status:text="Ready";
  state mounted:bool=true;
  action toggle(){set mounted=!mounted;}
  action move(t:element_ref<element>,block:ScrollBlock,behavior:ScrollBehavior) concurrency latest lifetime actor {
   set status="Pending";
   let result=await scroll(ScrollInput{target:t,block:block,behavior:behavior});
   match(result){Ok(value)=>{set status=text(value);}Error(problem)=>{set status=text(problem.code);}}
  }
  view {
   <button class="start" on:click={move(target,ScrollBlock::literal("start"),ScrollBehavior::literal("instant"))}>Start</button>
   <button class="center" on:click={move(target,ScrollBlock::literal("center"),ScrollBehavior::literal("instant"))}>Center</button>
   <button class="end" on:click={move(target,ScrollBlock::literal("end"),ScrollBehavior::literal("instant"))}>End</button>
   <button class="nearest" on:click={move(target,ScrollBlock::literal("nearest"),ScrollBehavior::literal("instant"))}>Nearest</button>
   <button class="smooth" on:click={move(target,ScrollBlock::literal("start"),ScrollBehavior::literal("smooth"))}>Smooth</button>
   <button class="absent" on:click={move(absent,ScrollBlock::literal("start"),ScrollBehavior::literal("instant"))}>Absent</button>
   <button class="outside" on:click={move(outside,ScrollBlock::literal("start"),ScrollBehavior::literal("instant"))}>Outside</button>
   <button class="toggle" on:click={toggle()}>Toggle</button>
   <p class="status" role="status">{status}</p>
   <div ref={outside}>Outside</div>
   <div class="outer"><div class="scroller" ref={scroller} scroll-root="true">
    <div class="before">Before</div>
    {#if mounted}<div class="target" ref={target}>Target</div>{/if}
    <div class="after">After</div>
   </div></div>
  }
 }
 style {
  .outer {height:150px;overflow:auto;}
  .scroller {height:100px;overflow:auto;}
  .before {height:300px;}
  .target {height:20px;}
  .after {height:300px;}
 }
}"#;

pub fn policy(p: &Program) -> Policy {
    let mut policy = crate::uix_service_policy::schemas(p);
    let op = &p.operations[0];
    policy.actors.get_mut("main").unwrap().uses = vec![op.name.clone()];
    policy.operations.insert(
        op.name.clone(),
        check::OperationPolicy {
            invalidates: vec![],
            kind: op.kind,
            input: op.input.clone(),
            output: op.output.clone(),
            binding: "browser-scroll".into(),
        },
    );
    policy.providers.insert(
        "browser-scroll".into(),
        Binding {
            transport: Transport::Host,
            adapter: Some("scroll_to".into()),
            path: String::new(),
            configuration: None,
        },
    );
    policy
}

pub fn checked(source: &str) -> Result<Artifacts, Diagnostic> {
    let p = parser::parse(source)?;
    let policy = policy(&p);
    Ok(web::emit(&check::check_profile(
        &p,
        &policy,
        Profile::Uix1,
    )?))
}
pub fn compile(source: &str) -> Artifacts {
    checked(source).unwrap()
}
