use super::uix_fixture as fixture;
#[path = "formatting.rs"]
mod source;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_formatting_compiled_source_updates_and_rejects_invalid_options_in_both_execution_modes() {
    for static_mode in [false, true] {
        let program = source::SOURCE.replace(
            "set max_fraction=2;",
            // Only update the amount. The rejected precision must already be gone.
            "set amount=Amount::literal(\"24.00\");",
        );
        let artifacts = source::compile(&program, static_mode).unwrap();
        let expected = serde_json::to_string(&source::EXPECTED).unwrap();
        super::run_browser(
            artifacts,
            &format!(
                r#"
          const wait=async f=>{{for(let i=0;i<150;i++){{if(f())return;await new Promise(r=>setTimeout(r,20));}}throw Error('formatting timeout');}};
          await wait(()=>document.documentElement.dataset.ready==='true');
          const text=name=>document.querySelector('.'+name).textContent;
          for(const [name,value]of {expected})expect(text(name)===value,name+': '+text(name));
          const decimal=document.querySelector('.decimal');
          document.querySelector('.change').click();
          await wait(()=>text('currency')==='$12.00');
          expect(text('time')==='11:05:09 AM','explicit selected zone');
          expect(text('decimal')==='12.00','typed exact amount update');
          expect(document.querySelector('.decimal')===decimal,'retained text element');
          document.querySelector('.invalid').click();
          await new Promise(r=>setTimeout(r,100));
          expect(text('decimal')==='12.00','invalid candidate retains previous view');
          expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'formatter recovery clears the notice without a repair action');
          document.querySelector('.recover').click();
          await wait(()=>text('decimal')==='24.00');
          expect(text('currency')==='$24.00','valid formatting recovers and commits');
        "#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_formatting_runtime_nominal_parsing_uses_selected_currency_and_zone_tables() {
    let source = r#"app "Closed formatting values"{layout workspace;actor main {
      state raw:text="Asia/Tokyo";
      state code:text="ZZZ";
      action valid(){set raw="Europe/London";set code="USD";}
      view{<p class="zone">{has_value(Zone(raw))}</p><p class="currency">{has_value(CurrencyCode(code))}</p>
      <button on:click={valid()}>Use selected values</button>}
    }}"#;
    super::run_browser(
        source::compile(source, false).unwrap(),
        r#"
      const wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('nominal parsing timeout');};
      await wait(()=>document.documentElement.dataset.ready==='true');
      expect(document.querySelector('.zone').textContent==='false','unselected zone rejected');
      expect(document.querySelector('.currency').textContent==='false','unknown currency rejected');
      document.querySelector('button').click();
      await wait(()=>document.querySelector('.zone').textContent==='true');
      expect(document.querySelector('.currency').textContent==='true','selected currency accepted');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_formatting_compiled_constants_equal_dynamic_output() {
    let artifacts = source::compile(&source::constant_source(), false).unwrap();
    let expected = serde_json::to_string(&source::EXPECTED).unwrap();
    super::run_browser(
        artifacts,
        &format!(
            r#"
      expect(document.documentElement.dataset.ready==='true','compiled constants mounted');
      for(const [name,value]of {expected})expect(document.querySelector('.'+name).textContent===value,'folded '+name);
    "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_formatting_target_matches_all_shared_golden_bytes_without_ambient_services() {
    use wodget::{values::formatting, web::profile::Profile};
    let artifacts = fixture::compile("<p>Formatting core</p>", Profile::Uix1).unwrap();
    let routines = formatting::javascript();
    let tables = include_str!("../../fixtures/formatting/tables.json");
    let cases = include_str!("../../fixtures/formatting/goldens.json");
    let script = format!(
        r#"
      {routines}
      const tables={tables},cases={cases};
      // Any accidental ambient service use in the target routines must fail.
      const savedIntl=globalThis.Intl,savedDate=globalThis.Date;
      globalThis.Intl=new Proxy({{}},{{get(){{throw Error('ambient Intl');}}}});
      globalThis.Date=class{{constructor(){{throw Error('ambient Date');}}static now(){{throw Error('ambient clock');}}}};
      try{{
        for(let i=0;i<cases.length;i++){{const row=cases[i];let result,error;
          try{{result=formatValue(row.function,row.args,tables);}}catch(e){{error=e.message;}}
          if(Object.hasOwn(row,'expected'))expect(error===undefined&&result===row.expected,'golden '+i+': '+JSON.stringify({{result,error,row}}));
          else expect(error===row.error,'golden rejection '+i+': '+JSON.stringify({{result,error,row}}));
        }}
        for(const [name,args]of [['format_integer',['1\n','plain']],['format_decimal',['1.0\n',{{min_fraction:0,max_fraction:2,rounding:'down',grouping:'plain'}}]],['format_date',['2026-10-30\n','iso']],['format_time',['2026-10-30T00:00:00Z\n','utc','h24']]]){{
          let rejected=false;try{{formatValue(name,args,tables);}}catch(e){{rejected=e.message==='invalid_input';}}expect(rejected,'no newline lexical aliases');
        }}
        let touched=false;try{{formatValue('format_decimal',['1',{{get min_fraction(){{touched=true;return 0;}},max_fraction:2,rounding:'down',grouping:'plain'}}],tables);}}catch(e){{expect(e.message==='invalid_input','accessor rejection');}}expect(!touched,'format options cannot execute accessors');
      }}finally{{globalThis.Intl=savedIntl;globalThis.Date=savedDate;}}
    "#
    );
    super::run_browser(artifacts, &script);
}
