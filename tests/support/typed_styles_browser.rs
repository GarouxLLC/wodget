#[test]
#[ignore = "requires installed Chromium"]
fn typed_style_parameter_resize_and_rejection() {
    let source = r#"app "Typed layout"{layout workspace;style{@parameter --pane-width{unit:px;min:100;max:800;initial-value:300;}.pane{width:var(--pane-width);position:relative;left:var(--pane-width);}}actor main{state width:number=300;action widen(){set width=500;}action reject(){set width=801;}view{<section class="pane" style:--pane-width={width}>Content</section><button id="widen" on:click={widen()}>Widen</button><button id="reject" on:click={reject()}>Reject</button>}}}"#;
    let out = fixture::output(source);
    super::run_browser(
        out,
        r#"const q=s=>document.querySelector(s);expect(parseFloat(getComputedStyle(q('.pane')).width)===300,'initial numeric style');q('button[id$="widen"]').click();await new Promise(r=>setTimeout(r,80));expect(parseFloat(getComputedStyle(q('.pane')).width)===500,'updated numeric style');expect(parseFloat(getComputedStyle(q('.pane')).left)===500,'bounded positioning parameter');q('button[id$="reject"]').click();await new Promise(r=>setTimeout(r,80));expect(parseFloat(getComputedStyle(q('.pane')).width)===500,'invalid parameter retains previous view');expect(q('[data-compartment]').dataset.runtimeError==='VALUE_REJECTED','out-of-range parameter is a render rejection');"#,
    );
}
use super::fold_join_fixture as fixture;
