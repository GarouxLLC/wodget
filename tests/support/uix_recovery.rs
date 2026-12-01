use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    check::{self, Policy},
    parser, web,
};
pub const SOURCE: &str = r#"app "Actor recovery"{layout workspace;
style{.box{min-height:240px;padding:20px;border:1px solid #333;} .healthy{min-height:80px;} button{font-size:16px;} dialog{width:400px;min-height:240px;} .counter{margin:20px;} }
actor before{state count:number=0;action tick(){set count=count+1;}view{<section class="healthy before"><button on:click={tick()}>Before</button><p>{count}</p></section>}}
actor main{
 state bad:bool=false;state count:number=0;state open:bool=false;state popup:bool=false;state draft:text="Initial draft";
 action fail_view(){set bad=true;}action recover(){set bad=false;}action tick(){set count=count+1;}action modal(){set open=true;}action close(){set open=false;}action show_popup(){set popup=true;}action hide_popup(){set popup=false;}
 view{<section class="box"><p class="candidate">{if bad then substring("x",-1,1) else "Accepted"}</p><p class="counter">{count}</p><input class="draft" bind:value={draft}><button class="tick" on:click={tick()}>Increment</button><button class="fail" on:click={fail_view()}>Fail</button><button class="recover" on:click={recover()}>Recover</button><button class="modal" on:click={modal()}>Modal</button><button id="anchor" class="popup" on:click={show_popup()}>Popup</button>
 <dialog open={open} aria-label="Actor draft" on:cancel={close()}><p>Draft in modal</p><button class="modal-fail" on:click={fail_view()}>Fail inside</button><button class="modal-recover" on:click={recover()}>Recover inside</button><button on:click={close()}>Close</button></dialog>
 <section class="popup-panel" popover={popup} anchor="anchor" on:cancel={hide_popup()}><p>Popup content</p><button class="popup-fail" on:click={fail_view()}>Fail popup</button><button class="popup-recover" on:click={recover()}>Recover popup</button></section></section>}}
actor after{state count:number=0;state open:bool=false;action tick(){set count=count+1;}action modal(){set open=true;}action close(){set open=false;}view{<section class="healthy after"><button class="after-tick" on:click={tick()}>After</button><p class="after-count">{count}</p><button class="after-modal" on:click={modal()}>Other modal</button><dialog open={open} aria-label="Other draft" on:cancel={close()}><button class="after-close" on:click={close()}>Close other</button></dialog></section>}}
}"#;
pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"before":{"reads":[],"uses":[]},"main":{"reads":[],"uses":[]},"after":{"reads":[],"uses":[]}}})).unwrap()
}
pub fn compile(source: &str, static_mode: bool) -> Result<Artifacts, Diagnostic> {
    compile_policy(source, static_mode, &policy())
}
pub fn compile_policy(
    source: &str,
    static_mode: bool,
    policy: &Policy,
) -> Result<Artifacts, Diagnostic> {
    let program = parser::parse(source)?;
    let checked = check::check_profile(&program, policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}
