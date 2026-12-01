use wodget::{check, language::formatter, parser, web};

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn formatted_source_preserves_dom_text_css_and_typed_actions() {
    let source = r#"app "Formatting"{layout workspace;style{.sample{color:rgb(12, 34, 56);white-space:pre-wrap;}}actor main{state count:number=0;action add(){set count=count+1;}view{<p class="sample" title="A &quot;quoted&quot; title"> Hello <span>😀</span> !
  retained line  </p><button class="counter" on:click={add()}>{count}</button>}}}"#;
    for source in [source.to_string(), formatter::format(source).unwrap()] {
        let program = parser::parse(&source).unwrap();
        let policy: check::Policy =
            serde_json::from_str(include_str!("../../examples/uix-native-policy.json")).unwrap();
        let artifacts = web::emit(&check::check(&program, &policy).unwrap());
        super::run_browser(
            artifacts,
            r#"
          const p=document.querySelector('.sample');
          expect(p.textContent===' Hello 😀 !\n  retained line  ','literal text remains exact');
          expect(p.title==='A "quoted" title','quoted attributes retain entity semantics');
          expect(getComputedStyle(p).color==='rgb(12, 34, 56)','CSS retains meaning');
          const button=document.querySelector('.counter');button.click();button.click();
          expect(button.textContent==='2','typed event action still updates the view');
        "#,
        );
    }
}
