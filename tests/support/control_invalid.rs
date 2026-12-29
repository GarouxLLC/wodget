#![allow(dead_code)]
pub fn source(tag: &str, bound: bool) -> String {
    let control = format!(
        "<{tag} class=\"entry\" {}={{draft}} on:input={{changed(event.value)}} on:valuerejected={{rejected(event)}}>{}",
        if bound { "bind:value" } else { "value" },
        if tag == "textarea" { "</textarea>" } else { "" },
    );
    r#"app "Control refusals" {layout workspace;
actor main {
 state draft:text="old valid"; state submitted:text=""; state error:bool=false;
 state code:text=""; state refusals:number=0;
 action changed(value:text){set draft=value;set error=false;}
 action rejected(value:FormValidationEvent){set error=true;set code=join(map(value.issues,issue=>issue.code),",");set refusals=refusals+1;}
 action submit(){set submitted=draft;}
 action replace(){set draft="replacement";set error=false;}
 view {
  <form on:submit={submit()}>CONTROL<button class="send" type="submit">Send</button></form>
  <button class="replace" on:click={replace()}>Replace</button>
  <p class="model">{draft}</p><p class="submitted">{submitted}</p>
  <p class="error">{if error then "rejected" else "ok"}</p>
  <p class="code">{code}</p><p class="refusals">{refusals}</p>
 }
}}
"#.replace("CONTROL", &control)
}

pub fn wide_source(extra_wide: bool) -> String {
    let state = if extra_wide {
        "state draft:VeryWide=\"\";derive size:number=length(draft);"
    } else {
        "state draft:Wide=\"\";derive size:number=length(draft);"
    };
    r#"app "Atomic control admission" {layout workspace;type Wide=text{max_utf8_bytes:10000;};type VeryWide=text{max_utf8_bytes:20000;};
actor main {STATE
 state accepted:text="";state refused:number=0;
 action accept(value:text){set accepted=value;}
 action reject(){set refused=refused+1;}
 view{<textarea class="entry" bind:value={draft} on:input={accept("valid")} on:valuerejected={reject()}></textarea>
 <p class="size">{size}</p><p class="accepted">{accepted}</p><p class="refused">{refused}</p>}
}}"#.replace("STATE",state)
}

pub const SHORT_SOURCE: &str = r#"app "Short draft containment" {layout workspace;type Short=text{max_utf8_bytes:4;};
actor main {
 state draft:Short="old";state seen:text="";state refused:number=0;state gestures:number=0;
 action observe(value:text){set seen=value;}action reject(){set refused=refused+1;}action gesture(){set gestures=gestures+1;}
 view{<textarea class="entry" bind:value={draft} on:valuerejected={reject()} on:blur={observe(event.value)} on:focus={observe(event.value)} on:textkeydown={observe(event.value)} on:keyup={gesture()}></textarea>
 <button class="away">Away</button><p class="model">{draft}</p><p class="seen">{seen}</p><p class="refused">{refused}</p><p class="gestures">{gestures}</p>}
}}"#;

pub const REPLACEMENT_SOURCE: &str = r#"app "Refusal replacement" {layout workspace;type Short=text{max_utf8_bytes:4;};
actor main {
 state draft:Short="old";state refusals:number=0;state inputs:number=0;
 action reject(){set draft=Short::literal("new");set refusals=refusals+1;}
 action ordinary(){set inputs=inputs+1;}
 view{<textarea class="entry" bind:value={draft} on:valuerejected={reject()} on:input={ordinary()}></textarea>
 <p class="model">{draft}</p><p class="refusals">{refusals}</p><p class="inputs">{inputs}</p>}
}}"#;

pub fn replacement_source(bound: bool) -> String {
    if bound {
        REPLACEMENT_SOURCE.into()
    } else {
        REPLACEMENT_SOURCE
            .replace("state draft:Short=\"old\"", "state draft:text=\"old\"")
            .replace("set draft=Short::literal(\"new\")", "set draft=\"new\"")
            .replace("bind:value={draft}", "value={draft}")
            .replace(
                "action ordinary(){set inputs=inputs+1;}",
                "action ordinary(value:text){set draft=value;set inputs=inputs+1;}",
            )
            .replace("on:input={ordinary()}", "on:input={ordinary(event.value)}")
    }
}

pub fn aggregate_source() -> String {
    let numbers = (0..1000)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    r#"app "Enclosing state admission" {layout workspace;type Big=text{max_utf8_bytes:400000;};
record Bundle{padding:list<Big>;draft:text;}
fn big()->Big=join::<Big>(map([NUMBERS],n=>"CHUNK"),"");
actor main {
 state bundle:Bundle={padding:[],draft:""};state refusals:number=0;
 action prime(){set bundle=Bundle{padding:[big(),big(),big(),big(),big()],draft:""};}
 action reject(){set refusals=refusals+1;}
 view{<button class="prime" on:click={prime()}>Prime</button><textarea class="entry" bind:value={bundle.draft} on:valuerejected={reject()}></textarea>
 <p class="model">{bundle.draft}</p><p class="refusals">{refusals}</p><p class="padding">{length(bundle.padding)}</p>}
}}"#.replace("NUMBERS",&numbers).replace("CHUNK",&"x".repeat(400))
}
