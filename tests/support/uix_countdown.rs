use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    check::{self, Policy},
    parser, web,
};
pub const SOURCE: &str = r#"app "Owned countdown"{layout workspace;
record Deadline{milliseconds:number;token:text;paused:bool;}record Tick{token:text;}
capability alarm view(Deadline)->Tick;
actor main{uses alarm;
 state visible:bool=false;state paused:bool=false;state token:text="first";state delay:number=200;state hits:number=0;state last:text="";state entered:number=0;state left:number=0;state caption:text="Initial";
 action show(){set visible=true;}action hide(){set visible=false;}action pause(){set paused=true;}action resume(){set paused=false;}action reset(){set token="second";}action zero(){set delay=0;}action invalid(){set delay=0.5;}action valid(){set delay=200;}action change(){set caption="Changed";}
 action tick(value:text){set hits=hits+1;set last=value;}
 action enter(){set paused=true;set entered=entered+1;}action leave(){set paused=false;set left=left+1;}
 view{<section class="hover" on:pointerenter={enter()} on:pointerleave={leave()}><span class="first">First child</span><span class="second">Second child</span></section>
 <button class="show" on:click={show()}>Show</button><button class="hide" on:click={hide()}>Hide</button><button class="pause" on:click={pause()}>Pause</button><button class="resume" on:click={resume()}>Resume</button><button class="reset" on:click={reset()}>Reset</button><button class="zero" on:click={zero()}>Zero</button><button class="invalid" on:click={invalid()}>Invalid</button><button class="valid" on:click={valid()}>Valid</button><button class="change" on:click={change()}>Change</button>
 <p class="hits">{hits}</p><p class="last">{last}</p><p class="entered">{entered}</p><p class="left">{left}</p><p>{caption}</p>
 {#if visible}<host capability="alarm" value={Deadline{milliseconds:delay,token:token,paused:paused}} on:event={tick(event.token)}></host>{/if}}
}}"#;
pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"records":{"Deadline":{"milliseconds":"number","token":"text","paused":"bool"},"Tick":{"token":"text"}},"actors":{"main":{"reads":[],"uses":["alarm"]}},"operations":{"alarm":{"kind":"view","input":{"record":"Deadline"},"output":{"record":"Tick"},"binding":"alarm"}},"providers":{"alarm":{"transport":"host","adapter":"timer_countdown"}}})).unwrap()
}
pub fn concurrent(concurrency: &str) -> (String, Policy) {
    let source = SOURCE
        .replace("actor main{uses alarm;", "capability wait mutation(number)->number;actor main{uses alarm;uses wait;")
        .replace("delay:number=200", "delay:number=40")
        .replace("action tick(value:text){", &format!("action tick(value:text) concurrency {concurrency} lifetime actor{{let result=await wait(0);"))
        .replace("<button class=\"show\"", "<button class=\"manual\" on:click={tick(\"manual\")}>Manual</button><button class=\"show\"");
    let mut raw = serde_json::to_value(policy()).unwrap();
    raw["actors"]["main"]["uses"] = serde_json::json!(["alarm", "wait"]);
    raw["operations"]["wait"] =
        serde_json::json!({"kind":"mutation","input":"number","output":"number","binding":"wait"});
    raw["providers"]["wait"] = serde_json::json!({"transport":"json","path":"/wait"});
    (source, serde_json::from_value(raw).unwrap())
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
