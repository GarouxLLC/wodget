use wodget::{
    check, parser,
    web::{self, profile::Profile},
};
fn compile(source: &str) -> wodget::artifacts::Artifacts {
    let p = parser::parse(source).unwrap();
    let policy: check::Policy =
        serde_json::from_str(include_str!("../../examples/uix-native-policy.json")).unwrap();
    web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap())
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_slots_repeated_outlets_and_keyed_fill_cells_have_owned_lifetimes() {
    super::run_browser(
        compile(include_str!("../../examples/uix-slots.wodget")),
        r#"
      const rows=()=>[...document.querySelectorAll('.row')],buttons=r=>[...r.querySelectorAll('button')];
      const [alpha,beta]=rows();buttons(alpha)[0].click();buttons(beta)[1].click();buttons(beta)[1].click();
      const labels=[...document.querySelectorAll('.row label')],inputs=[...document.querySelectorAll('.row input')];expect(new Set(inputs.map(i=>i.id)).size===4,'each outlet owns its ID namespace');expect(labels.every((label,i)=>label.control===inputs[i]),'labels resolve to their own outlet target');labels[3].click();expect(document.activeElement===inputs[3],'native label activation focuses the correct outlet input');
      expect(buttons(alpha)[0].textContent==='Alpha: 1'&&buttons(alpha)[1].textContent==='Alpha: 0','outlets have independent fill cells');
      document.querySelector('.reverse').click();expect(rows()[0]===beta&&rows()[1]===alpha,'typed keys retain rows');expect(buttons(beta)[1].textContent==='Beta: 2','fill cell retained on reorder');
      const retired=buttons(alpha)[0];document.querySelector('.empty').click();expect(!!document.querySelector('.fallback')&&rows().length===0,'fallback after removal');retired.click();
      document.querySelector('.reset').click();expect(buttons(rows()[0])[0].textContent==='Alpha: 0','remount has fresh instance state');
    "#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_slots_fallback_and_explicit_empty_fill_have_distinct_presence() {
    let source = r#"app "Fallback"{layout workspace;component Card{prop title:text;slot item(value:option<text>);view{<section class="card"><slot name="item" value={title}><p>{value_or(value,"none")}</p></slot></section>}}actor main{state title:text="A";action change(){set title="B";}view{<button on:click={change()}>Change</button><Card title={title}></Card><Card title={title}><fill name="item"></fill></Card><Card title={title}><fill name="item" let:value="caption"><h2>{value_or(caption,"none")}</h2></fill></Card>}}}"#;
    super::run_browser(
        compile(source),
        r#"
      const cards=()=>[...document.querySelectorAll('.card')];expect(cards()[0].textContent==='A'&&cards()[1].textContent===''&&cards()[2].textContent==='A','fallback only on omission');document.querySelector('button').click();expect(cards()[0].textContent==='B'&&cards()[1].textContent===''&&cards()[2].textContent==='B','fallback and scoped arguments react to inputs');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_slots_forwarding_keeps_current_values_and_caller_actions() {
    let source = r#"app "Forwarding"{layout workspace;
      component Leaf{prop text:text;slot inner(value:option<text>) required;view{<slot name="inner" value={text}></slot>}}
      component Relay{prop text:text;slot out(value:option<text>) required;view{<Leaf text={text}><fill name="inner" let:value="forwarded"><slot name="out" value={forwarded}></slot></fill></Leaf>}}
      actor main{state text:text="A";state result:text="";action change(){set text="B";}action receive(value:text){set result=value;}view{<button class="change" on:click={change()}>Change</button><Relay text={text}><fill name="out" let:value="caption"><button class="receive" on:click={receive(value_or(caption,"none"))}>{value_or(caption,"none")}</button></fill></Relay><p>{result}</p>}}}"#;
    super::run_browser(
        compile(source),
        r#"const q=s=>document.querySelector(s);q('.receive').click();expect(q('p').textContent==='A','forwarded value reaches caller');q('.change').click();expect(q('.receive').textContent==='B','forwarded view updates');q('.receive').click();expect(q('p').textContent==='B','caller action captures current forwarded value');"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_slots_conditional_and_iteration_outlets_keep_distinct_native_radio_owners() {
    let source = r#"app "Radio outlets"{layout workspace;component Pair{slot item;view{{#if true}<slot name="item"></slot>{/if}{#if true}<slot name="item"></slot>{/if}{#each ["a","b"] as key key key}<slot name="item"></slot>{/each}{#each ["a","b"] as key key key}<slot name="item"></slot>{/each}}}actor main{state selected:option<text>=null;view{<Pair><fill name="item"><input type="radio" group="g" option={"one"} bind:selected={selected}></fill></Pair>}}}"#;
    super::run_browser(
        compile(source),
        r#"const radios=[...document.querySelectorAll('input')];expect(radios.length===6&&new Set(radios.map(r=>r.name)).size===6,'sibling branch and iteration outlets have distinct radio ownership');radios[0].click();expect(radios.every(r=>r.checked),'each independent group reflects shared selected value');"#,
    );
}
