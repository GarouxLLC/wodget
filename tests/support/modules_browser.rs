#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn imported_components_preserve_types_events_local_state_slots_and_disposal() {
    let linked = wodget::modules::link("app.wodget", &super::modules_fixture::sources()).unwrap();
    super::run_browser_capture(
        linked
            .compile(&super::modules_fixture::policy(), false)
            .unwrap(),
        r#"
const first=document.querySelector('[data-compartment=first]'),second=document.querySelector('[data-compartment=second]');
expect(first.querySelector('h2').textContent==='Library: Reusable card','library private function and record alias');
expect(first.textContent.includes('Caller-owned content'),'caller slot retains scope');
first.querySelector('.increment').click();first.querySelector('.increment').click();
expect(first.querySelector('.count').textContent==='2'&&second.querySelector('.count').textContent==='0','library component instances have isolated state');
first.querySelector('.use-count').click();expect(first.querySelector('.chosen-count').textContent==='2'&&second.querySelector('.chosen-count').textContent==='0','typed output reaches owning actor');
first.querySelector('.choose').click();expect(first.querySelector('.selection').textContent==='Library: Reusable card','record output through re-export');
expect(getComputedStyle(first.querySelector('.ui-counter')).borderTopColor==='rgb(32, 128, 91)','library CSS admitted once');
const old=first.querySelector('.increment');first.querySelector('.toggle-counter').click();old.click();expect(!first.querySelector('.ui-counter'),'disposed imported component');first.querySelector('.toggle-counter').click();
expect(first.querySelector('.count').textContent==='0'&&first.querySelector('.increment')!==old,'remount creates new instance state');
second.querySelector('.increment').click();second.querySelector('.use-count').click();expect(second.querySelector('.chosen-count').textContent==='1'&&first.querySelector('.chosen-count').textContent==='2','actor reuse is independent');
expect(!document.querySelector('[data-runtime-error]'),'no module runtime error');
"#,
        true,
    );
}
