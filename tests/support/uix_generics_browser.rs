#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_generics_share_code_but_preserve_keyed_instance_lifetimes() {
    use wodget::{
        check, parser,
        web::{self, profile::Profile},
    };
    let source = include_str!("../../examples/uix-generics.wodget");
    let p = parser::parse(source).unwrap();
    let policy: check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    for static_mode in [false, true] {
        let out = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        super::run_browser(
            out,
            r#"
          const rows=()=>[...document.querySelectorAll('.generic-cell')],pause=()=>new Promise(r=>setTimeout(r,30));
          const [a,b]=rows(),ab=a.querySelector('button'),bb=b.querySelector('button');
          ab.click();await pause();bb.click();await pause();bb.click();await pause();
          expect(ab.textContent==='1'&&bb.textContent==='2','generic instances have separate state');
          document.querySelector('.reorder').click();await pause();
          expect(rows()[0]===b&&rows()[1]===a,'keyed reorder retains nodes');
          expect(rows()[0].querySelector('button').textContent==='2','keyed state retained');
          document.querySelector('.remove').click();await pause();
          ab.click();await pause();
          expect(rows().length===1&&rows()[0]===b&&bb.textContent==='2','removed generic instance cannot affect survivor');
        "#,
        );
    }
}
