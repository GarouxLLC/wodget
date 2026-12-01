use wodget::{
    check, parser,
    web::{self, profile::Profile},
};

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_defaults_recompute_omissions_and_preserve_explicit_values() {
    let program = parser::parse(include_str!("../../examples/uix-defaults.wodget")).unwrap();
    let policy: check::Policy =
        serde_json::from_str(include_str!("../../examples/uix-native-policy.json")).unwrap();
    super::run_browser(
        web::emit(&check::check_profile(&program, &policy, Profile::Uix1).unwrap()),
        r#"
      const panels=()=>[...document.querySelectorAll('.panel')];
      const verify=title=>{const [a,b]=panels();expect(a.querySelector('h2').textContent===title+' panel','omitted caption derives from earlier prop');expect(a.classList.contains('compact')&&a.querySelector('.amount').textContent==='7','default bool and number');expect(a.querySelector('.subtitle').textContent==='No subtitle'&&a.querySelector('.note').textContent==='Default note','optional omission and option default');expect(b.querySelector('h2').textContent===''&&b.classList.contains('roomy')&&b.querySelector('.amount').textContent==='0','explicit empty false and zero win');expect(b.querySelector('.subtitle').textContent==='Explicit subtitle'&&b.querySelector('.note').textContent==='No note','explicit optional and null win');};
      verify('First');document.querySelector('button').click();verify('Second');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_defaults_nested_components_capture_current_defaults_for_actions() {
    let source = r#"app "Nested defaults"{layout workspace;
      component Inner{prop value:option<number>=3;event changed:number;view{<button on:click={changed(value_or(value,0))}>Send</button>}}
      component Outer{prop base:number;prop value:option<number>=base+1;event changed:number;view{<Inner value={value} on:changed={changed(event)}></Inner>}}
      actor main{state base:number=1;state result:number=0;action change(){set base=4;}action receive(value:number){set result=value;}view{<button class="change" on:click={change()}>Change</button><Outer base={base} on:changed={receive(event)}></Outer><p>{result}</p>}}}"#;
    let program = parser::parse(source).unwrap();
    super::run_browser(
        web::emit(
            &check::check_profile(&program, &super::uix_fixture::policy(), Profile::Uix1).unwrap(),
        ),
        r#"
      const inner=()=>document.querySelectorAll('button')[1],result=()=>document.querySelector('p').textContent;
      inner().click();expect(result()==='2','default reaches typed output');document.querySelector('.change').click();inner().click();expect(result()==='5','updated default reaches nested output');
    "#,
    );
}
