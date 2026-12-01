use super::{crm, replace_actor, run_browser, run_browser_profile};

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn crm_opportunities_board_table_create_edit_delete_and_undo() {
    run_browser(
        crm(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<220;i++){if(f())return;await pause(20);}throw Error(m);};
const actor=n=>document.querySelector('[data-compartment='+n+']'),state=n=>testActorConfig(n).state;
const input=(root,selector,value,event='input')=>{const el=root.querySelector(selector);expect(!!el,'missing '+selector);el.value=value;el.dispatchEvent(new Event(event,{bubbles:true}));};
actor('navigation').querySelector('[data-action=opportunities]').click();const board=actor('pipeline'),table=actor('opportunities'),creator=actor('opportunity_creator'),editor=actor('opportunity_editor');
await until(()=>board.querySelectorAll('.column').length===6&&board.textContent.includes('Alex Morgan'),'six columns and batched labels');
const first=()=>board.querySelector('.column');expect(first().querySelectorAll('.card').length===25,'bounded first stage');
first().querySelector('.load-more').click();await until(()=>first().querySelectorAll('.card').length===30,'load more retains prefix');
expect(first().textContent.includes('9007199254740991.99'),'large decimal preserved');
input(first().querySelector('.card'),'.stage-select','Meeting','change');await until(()=>board.querySelector('[aria-label="Meeting column"]')?.textContent.includes('Aster expansion'),'stage moved');
expect(first().querySelectorAll('.card').length===29,'source column refreshed');
board.querySelector('.table-tab').click();await until(()=>table.querySelectorAll('tbody tr').length===25&&table.textContent.includes('Avery Stone'),'table and relationship labels');
expect(!board.querySelector('.board'),'inactive board unmounted');table.querySelector('[data-action=next_page]').click();await until(()=>table.querySelectorAll('tbody tr').length===15,'second table page');
input(table,'[aria-label="Filter stage"]','Meeting','change');await until(()=>table.querySelectorAll('tbody tr').length===3,'stage filter resets page');
input(table,'.search','aster');await until(()=>table.querySelectorAll('tbody tr').length===1,'name search');
table.querySelector('.board-tab').click();await until(()=>board.querySelectorAll('.column').length===6,'return board');
board.querySelector('[aria-label="New opportunity in Proposal"]').click();await until(()=>creator.querySelector('dialog[open]')&&creator.querySelectorAll('[aria-label="Owner"] option').length===4,'drawer lookups');
expect(creator.querySelector('.stage-select').value==='Proposal','column prefills stage');
input(creator,'.opportunity-name','New synthetic deal');input(creator,'.opportunity-amount','1.001');
creator.querySelector('button[type=submit]').click();await until(()=>creator.querySelector('.error'),'invalid decimal rejected');expect(creator.querySelector('.opportunity-name').value==='New synthetic deal','failed create preserves draft');
input(creator,'.opportunity-amount','9007199254740991.99');input(creator,'.opportunity-date','2028-02-29');
input(creator,'select[aria-label="Company"]','company-01','change');input(creator,'select[aria-label="Point of contact"]','person-01','change');input(creator,'select[aria-label="Owner"]','member-01','change');
input(creator,'[aria-label="Find Company"]','no matches');await until(()=>creator.querySelectorAll('select[aria-label="Company"] option').length===2,'selected relationship pinned');
creator.querySelector('button[type=submit]').click();await until(()=>editor.querySelector('.opportunity-name')?.value==='New synthetic deal','created detail');
await until(()=>!creator.querySelector('dialog[open]')&&editor.querySelectorAll('[aria-label="Owner"] option').length===4,'drawer closed and detail ready');
expect(location.pathname==='/opportunities/opportunity-41'&&editor.querySelector('.opportunity-amount').value==='9007199254740991.99','route and decimal round trip');
input(editor,'.opportunity-amount','-0.01');input(editor,'.opportunity-date','');input(editor,'select[aria-label="Owner"]','','change');
editor.querySelector('button[type=submit]').click();await until(()=>state('opportunity_editor').saved.value&&state('opportunity_editor').draft.value.version===2,'save');
expect(state('opportunity_editor').draft.value.close_date===null&&state('opportunity_editor').draft.value.owner_id===null,'nullable fields');
await until(()=>editor.textContent.includes('Opportunity created'),'timeline');editor.querySelector('.page-header .danger').click();
await until(()=>location.pathname==='/opportunities'&&document.querySelector('.toast.info button'),'delete notification');document.querySelector('.toast.info button').click();
await until(()=>location.pathname==='/opportunities/opportunity-41'&&state('opportunity_editor').draft.value.version===4,'undo restores revision');
expect(editor.querySelector('.opportunity-amount').value==='-0.01','restored value');editor.querySelector('.open-person').click();await until(()=>actor('person_editor').querySelector('.person-first')?.value==='Avery','relationship navigation');
actor('navigation').querySelector('[data-action=opportunities]').click();await until(()=>board.querySelector('.new-opportunity'),'back to board');board.querySelector('.new-opportunity').click();
await until(()=>creator.querySelector('dialog[open]'),'new drawer');expect(creator.querySelector('.opportunity-name').value===''&&creator.querySelector('.stage-select').value==='New','fresh initial values');
input(creator,'.opportunity-name','Another');expect(creator.querySelector('[aria-label="Find Company"]').value==='','old lookup search stays reset after first edit');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn crm_opportunities_stale_stage_move_refreshes_without_overwriting() {
    run_browser(
        crm(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<200;i++){if(f())return;await pause(20);}throw Error(m);};
document.querySelector('[data-action=opportunities]').click();const board=document.querySelector('[data-compartment=pipeline]');await until(()=>board.querySelector('.card .stage-select'),'board');
const post=(name,value)=>fetch('/demo-api/'+name,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(value)});
const original=fetch;let request;window.fetch=async(url,init)=>{if(url==='/demo-api/move_opportunity')request=JSON.parse(init.body);return original(url,init);};
await post('move_opportunity',{id:'opportunity-01',expected:{tag:'New',value:null},to:{tag:'Lost',value:null},before:null,order_revision:1});
const select=board.querySelector('.card .stage-select');select.value='Meeting';select.dispatchEvent(new Event('change',{bubbles:true}));
await until(()=>board.querySelector('[aria-label="Lost column"]')?.textContent.includes('Aster expansion')&&document.querySelector('.toast.error'),'conflict refresh and notice');
expect(request.expected.tag==='New'&&request.to.tag==='Meeting','move uses observed stage');
expect(!board.querySelector('[aria-label="Meeting column"]').textContent.includes('Aster expansion'),'no lost update');
expect((await (await post('get_opportunity',{id:'opportunity-01'})).json()).stage.tag==='Lost','server retains concurrent move');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn crm_opportunities_actor_grants_reject_cross_role_mutation() {
    for (actor, operation, selector) in [
        ("opportunities", "move_opportunity", ".opportunity-link"),
        ("pipeline", "update_opportunity", ".card-title"),
    ] {
        let code = format!(
            r#"(()=>{{const original=$ORIGINAL;return harden({{...original,actions:{{...original.actions,choose:(token,id)=>api.mutate(token,'{operation}',{{id}})}}}});}})()"#
        );
        let body = format!(
            r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{{for(let i=0;i<200;i++){{if(f())return;await pause(20);}}throw Error(m);}};
document.querySelector('[data-action=opportunities]').click();await until(()=>document.querySelector('[data-compartment=pipeline] .card-title'),'board');
if('{actor}'==='opportunities')document.querySelector('[data-compartment=pipeline] .table-tab').click();
const root=document.querySelector('[data-compartment={actor}]');await until(()=>root.querySelector('{selector}'),'actor loaded');let writes=0;const original=fetch;window.fetch=(url,init)=>{{if(url==='/demo-api/{operation}')writes++;return original(url,init);}};
root.querySelector('{selector}').click();await pause(80);expect(writes===0&&location.pathname==='/opportunities','no cross-role request reaches provider');
"#
        );
        run_browser(replace_actor(crm(), actor, &code), &body);
    }
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn crm_opportunities_responsive_board_and_drawer() {
    for (viewport, dark) in [((1280, 900), false), ((390, 844), true)] {
        for drawer in [false, true] {
            let mut body = String::from(
                r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f,m)=>{for(let i=0;i<200;i++){if(f())return;await pause(20);}throw Error(m);};
const nav=document.querySelector(innerWidth<=760?'.mobile-nav [data-action=opportunities]':'.sidebar [data-action=opportunities]');expect(nav.getBoundingClientRect().width>0,'visible nav');nav.click();
const root=document.querySelector('[data-compartment=pipeline]');await until(()=>root.querySelectorAll('.column').length===6&&root.textContent.includes('Alex Morgan'),'board');
const board=root.querySelector('.board'),header=root.querySelector('.page-header'),bounds=header.getBoundingClientRect();
expect(document.documentElement.scrollWidth<=innerWidth,'page has no overflow');expect(board.scrollWidth>board.clientWidth,'columns scroll within board');
for(const button of header.querySelectorAll('button')){const b=button.getBoundingClientRect();expect(b.left>=0&&b.right<=innerWidth&&b.bottom<=bounds.bottom,'header controls fit');}
board.scrollLeft=board.scrollWidth;expect(board.scrollLeft>0,'last stages reachable');board.scrollLeft=0;
"#,
            );
            if drawer {
                body.push_str(r#"
root.querySelector('.new-opportunity').click();await until(()=>document.querySelector('dialog:modal [aria-label="Owner"] option:nth-child(4)'),'drawer');
const dialog=document.querySelector('dialog'),b=dialog.getBoundingClientRect();expect(b.left>=0&&b.right<=innerWidth&&b.bottom<=innerHeight,'drawer fits');expect(dialog.querySelector('.drawer-footer').getBoundingClientRect().bottom<=b.bottom,'footer visible');
const input=dialog.querySelector('.opportunity-name');input.focus();input.value='Synthetic deal';input.dispatchEvent(new Event('input',{bubbles:true}));expect(document.activeElement===input,'focus retained');
"#);
            }
            body.push_str("await new Promise(resolve=>setTimeout(resolve,350));");
            run_browser_profile(crm(), &body, true, viewport, dark);
        }
    }
}
