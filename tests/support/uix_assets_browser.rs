#[path = "assets.rs"]
pub(super) mod assets;
use super::navigation_fixture as navigation;

fn compile(app: &str) -> wodget::artifacts::Artifacts {
    let policy = assets::policy();
    assets::compile_with_policy(app, "module {}", &policy).unwrap()
}

const APP: &str = r#"app "Images" {layout workspace;
  asset red:image from "./red.png"; asset blue:image from "./blue.png";
  actor main {
    state alternate:bool=false;state visible:bool=true;
    state loads:number=0;state failures:number=0;
    action flip(){set alternate=!alternate;}
    action hide(){set visible=false;}
    action show(){set visible=true;}
    action loaded(event:ImageEvent){set loads=loads+1;}
    action failed(event:ImageEvent){set failures=failures+1;}
    view{{#if visible}<img class="photo" src={if alternate then blue else red} alt="Synthetic color" width="16" height="16" on:load={loaded(event)} on:error={failed(event)}>{/if}
      <button class="flip" on:click={flip()}>Flip</button><button class="hide" on:click={hide()}>Hide</button><button class="show" on:click={show()}>Show</button>
      <p class="loads">{loads}</p><p class="failures">{failures}</p>}
  }}"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_font_aliases_preserve_native_custom_property_tokens() {
    use wodget::web;
    let linked = assets::link(assets::FONT_TOKEN_SOURCE, "module {}").unwrap();
    let policy = assets::policy();
    let checked = linked
        .check_profile(&policy, web::profile::Profile::Uix1)
        .unwrap();
    for static_mode in [false, true] {
        let output = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        super::run_browser(
            output,
            r#"
          await document.fonts.ready;
          const style=getComputedStyle(document.querySelector('.sample'));
          expect(style.width==='12px','font px does not rewrite a length unit');
          expect(style.color==='rgba(255, 170, 204, 0.933)','font face does not rewrite a hex color');
          expect(style.fontFamily.startsWith('ifc-font-')&&style.fontFamily.split(',').length===2,'standalone aliases still resolve');
          expect(document.fonts.check('16px '+style.fontFamily.split(',')[0]),'resolved alias loads font');
          const root=getComputedStyle(document.documentElement);
          for(const [name,value] of [['--negative','-12px'],['--exponent','1e3px'],['--fraction','.5px']])expect(root.getPropertyValue(name).trim()===value,'numeric token '+name);
        "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO; records synthetic fixture candidates in result.html"]
fn uix_assets_fixture_encoder_records_synthetic_image_candidates() {
    let out = compile(
        r#"app "Synthetic fixtures"{layout workspace;actor main{view{<p>Fixture encoder</p>}}}"#,
    );
    super::run_browser(
        out,
        r#"
      const canvas=document.createElement('canvas');canvas.width=16;canvas.height=12;
      const context=canvas.getContext('2d');
      context.fillStyle='#ff0000';context.fillRect(0,0,8,12);
      context.fillStyle='#0000ff';context.fillRect(8,0,8,12);
      const fixtures={encoder:navigator.userAgent,width:16,height:12};
      for(const [name,mime]of [['synthetic.jpg','image/jpeg'],['synthetic.webp','image/webp']]){
        const data=canvas.toDataURL(mime,0.9);expect(data.startsWith('data:'+mime+';base64,'),'browser supports '+mime);
        fixtures[name]=data.split(',')[1];
      }
      const result=document.createElement('pre');result.id='synthetic-image-candidates';result.textContent=JSON.stringify(fixtures);document.body.append(result);
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_nested_base_survives_client_navigation_and_rejects_outside_paths() {
    use wodget::web::{self, ApplicationBase, profile::Profile};
    let linked = assets::link(APP, "module {}").unwrap();
    let policy = assets::policy();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    let mut out = web::emit_at(&checked, &ApplicationBase::parse("/apps/example/").unwrap());
    // The trusted test driver probes HTTP admission independently of app grants.
    let html = out.files.get_mut("index.html").unwrap();
    *html = html.replace("connect-src 'none'", "connect-src 'self'");
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s),until=async f=>{for(let i=0;i<200;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('base timeout');};
      await until(()=>q('.loads').textContent==='1');
      expect(q('.photo').src.includes('/apps/example/assets/'),'image resolves at selected base');
      history.replaceState(history.state,'','/apps/example/records/detail');q('.flip').click();
      await until(()=>q('.loads').textContent==='2');
      expect(q('.photo').src.includes('/apps/example/assets/'),'route does not change asset base');
      expect((await fetch('/assets/missing.png')).status===404,'root namespace closed');
      expect((await fetch('/app.js')).status===404,'root script namespace closed');
      expect((await fetch('/apps/example2/app.js')).status===404,'prefix alias closed');
      expect((await fetch('/apps/example/not-a-route')).status===404,'unknown paths are not document fallbacks');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_history_links_and_deep_link_document_use_selected_base() {
    use wodget::web::{self, ApplicationBase, profile::Profile};
    let app = navigation::SOURCE
        .replace(
            "layout workspace;",
            r#"layout workspace;asset red:image from "./red.png";"#,
        )
        .replace(
            "view {",
            r#"view {<img class="photo" src={red} alt="Route image">"#,
        );
    let linked = assets::link(&app, "module {}").unwrap();
    let policy = navigation::policy();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    let mut out = web::emit_at(&checked, &ApplicationBase::parse("/apps/gallery/").unwrap());
    let html = out.files.get_mut("index.html").unwrap();
    *html = html.replace("connect-src 'none'", "connect-src 'self'");
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
      const until=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('history timeout');};
      await until(()=>q('.photo').naturalWidth===1&&q('.route').textContent==='home');
      q('button').click();await until(()=>q('.route').textContent==='a/b %☃');
      expect(location.pathname.startsWith('/apps/gallery/items/'),'history mutation stays inside base');
      const documentResponse=await fetch(location.pathname);const html=await documentResponse.text();
      expect(documentResponse.status===200&&html.includes('src="/apps/gallery/app.js"'),'deep-link reload serves base-addressed document');
      expect(q('.photo').src.includes('/apps/gallery/assets/'),'image stays at bundle base');
      [...document.querySelectorAll('button')][2].click();await until(()=>q('.route').textContent==='home');
      expect(location.pathname==='/apps/gallery/','replace returns to application root');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_decode_switch_and_teardown_have_owned_delivery() {
    super::run_browser(
        compile(APP),
        r#"
      const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
      const until=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('image timeout');};
      await until(()=>q('.loads').textContent==='1');
      const original=q('.photo');expect(original.naturalWidth===1&&original.naturalHeight===1,'valid PNG decoded');
      expect(original.width===16&&original.alt==='Synthetic color','typed attributes applied');
      const source=original.src;q('.flip').click();await until(()=>q('.loads').textContent==='2');
      expect(q('.photo')===original&&original.src!==source,'source switches without replacing element');
      expect(q('.failures').textContent==='0','no spurious failures');
      // Hold browser decode completion to exercise stale source and teardown races.
      const decode=HTMLImageElement.prototype.decode,held=[];
      HTMLImageElement.prototype.decode=function(){return new Promise((resolve,reject)=>held.push({resolve,reject,element:this}));};
      q('.flip').click();q('.flip').click();expect(held.length===2,'two pending revisions');
      held[0].resolve();await pause();expect(q('.loads').textContent==='2','retired revision suppressed');
      q('.hide').click();held[1].reject(Error('retired'));await pause();
      expect(q('.failures').textContent==='0'&&!original.hasAttribute('src'),'removed image retires decode delivery and source');
      HTMLImageElement.prototype.decode=decode;q('.show').click();await until(()=>q('.loads').textContent==='3');
      expect(q('.photo')!==original,'new lifetime on remount');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_missing_and_corrupt_delivery_reaches_error_handlers() {
    let mut out = compile(APP);
    // Host fault injection after checked admission; preserve the manifest and
    // delivered bytes. Only the runtime descriptor selects bad/missing content.
    let manifest: serde_json::Value = serde_json::from_str(&out.files["assets.json"]).unwrap();
    let red = manifest["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["symbol"] == "app.ifc::red")
        .unwrap()["path"]
        .as_str()
        .unwrap();
    let blue = manifest["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["symbol"] == "app.ifc::blue")
        .unwrap()["path"]
        .as_str()
        .unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js = js
        .replace(red, "assets/missing.png")
        .replace(blue, "app.css");
    super::run_browser(
        out,
        r#"
      const q=s=>document.querySelector(s),until=async f=>{for(let i=0;i<200;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('error timeout');};
      await until(()=>q('.failures').textContent==='1');expect(q('.loads').textContent==='0','missing payload never reports loaded');
      q('.flip').click();await until(()=>q('.failures').textContent==='2');
      expect(q('.photo').naturalWidth===0&&q('.loads').textContent==='0','nonimage response rejected by decoder');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_rejected_candidate_does_not_start_an_image_request() {
    let app=APP.replace("state alternate:","state size:number=16;state alternate:")
      .replace("action flip()", "action bad(){set alternate=!alternate;set size=0;}action repair(){set size=16;}action flip()")
      .replace("width=\"16\"", "width={size}")
      .replace("<button class=\"flip\"", "<button class=\"bad\" on:click={bad()}>Bad</button><button class=\"repair\" on:click={repair()}>Repair</button><button class=\"flip\"");
    super::run_browser(
        compile(&app),
        r#"
      const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
      const until=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('candidate timeout');};
      await until(()=>q('.loads').textContent==='1');const image=q('.photo'),original=image.src;
      const decode=HTMLImageElement.prototype.decode;let started=0;
      HTMLImageElement.prototype.decode=function(){started++;return decode.call(this);};
      q('.bad').click();await pause();
      expect(q('[data-runtime-error]')&&image.src===original&&started===0,'rejected dimensions preserve source without initiating decode');
      q('.repair').click();await until(()=>q('.loads').textContent==='2');
      expect(image.src!==original&&started===1,'repaired candidate initiates one request');
      HTMLImageElement.prototype.decode=decode;
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_font_failure_keeps_readable_fallback() {
    let app = r#"app "Font fallback"{layout workspace;asset body:font from "./body.ttf";
      font Body{regular:body;weight:400;style:normal;display:swap;}
      style{.caption{font-family:Body,serif;}}
      actor main{view{<p class="caption">Synthetic local text remains readable</p>}}}"#;
    let mut out = compile(app);
    let manifest: serde_json::Value = serde_json::from_str(&out.files["assets.json"]).unwrap();
    let path = manifest["assets"][0]["path"].as_str().unwrap();
    let css = out.files.get_mut("app.css").unwrap();
    *css = css.replace(path, "assets/missing-font.ttf");
    super::run_browser(
        out,
        r#"
      await document.fonts.ready;
      const caption=document.querySelector('.caption');
      expect([...document.fonts].some(f=>f.status==='error'),'font request fails explicitly');
      expect(caption.textContent==='Synthetic local text remains readable'&&caption.getBoundingClientRect().height>0,'fallback remains rendered');
      expect(!document.querySelector('[data-runtime-error]'),'font fallback is not an actor failure');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_decode_events_do_not_make_button_images_interactive_children() {
    let app = r#"app "Image button"{layout workspace;asset red:image from "./red.png";
      actor main{state loaded:bool=false;state count:number=0;
        action ready(){set loaded=true;}action click(){set count=count+1;}
        view{<button on:click={click()}><img src={red} alt="Red button" on:load={ready()}></button><p>{loaded}</p><output>{count}</output>}}}"#;
    super::run_browser(
        compile(app),
        r#"
      for(let i=0;i<200&&document.querySelector('p').textContent!=='true';i++)await new Promise(r=>setTimeout(r,20));
      expect(document.querySelector('p').textContent==='true','nested image load event delivered');
      document.querySelector('img').click();expect(document.querySelector('output').textContent==='1','image click reaches owning button');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_lazy_image_waits_for_viewport_and_font_loads() {
    let app = r#"app "Lazy"{layout workspace;asset red:image from "./red.png";
      asset body:font from "./body.ttf" licenses ["./OFL.txt"];
      font Body {regular:body;weight:400;style:normal;display:swap;}
      style{.spacer{height:4000px;}.caption{font-family:Body,sans-serif;}}
      actor main {state loaded:bool=false;
        action done(event:ImageEvent){set loaded=event.loaded;}
        view{<p class="caption">Synthetic font sample</p><div class="spacer"></div>
        <img class="lazy" src={red} alt="Lazy" loading="lazy" width="16" height="16" on:load={done(event)}><p class="loaded">{loaded}</p>}}}"#;
    super::run_browser(
        compile(app),
        r#"
      const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
      await document.fonts.ready;
      const family=getComputedStyle(q('.caption')).fontFamily.split(',')[0];
      expect(family.includes('ifc-font-')&&document.fonts.check('16px '+family),'module font loaded');
      expect([...document.fonts].some(f=>f.status==='loaded'),'actual font face decoded');
      await pause(100);expect(q('.loaded').textContent==='false','lazy completion waits outside viewport');
      q('.lazy').scrollIntoView();
      for(let i=0;i<200&&q('.loaded').textContent!=='true';i++)await pause(20);
      expect(q('.lazy').naturalWidth===1&&q('.loaded').textContent==='true','lazy image decodes after scroll');
    "#,
    );
}

const FORMATS: &str = r#"app "Presentation formats"{layout workspace;
  type Amount=decimal{precision:18;scale:2;};
  asset png:image from "./red.png";
  asset jpeg:image from "./synthetic.jpg";
  asset webp:image from "./synthetic.webp";
  asset body:font from "./body.ttf" licenses ["./OFL.txt"];
  asset mono:font from "./mono.woff2" licenses ["./RobotoMono-LICENSE.txt"];
  font Body{regular:body;weight:400;style:normal;display:swap;}
  font Mono{regular:mono;weight:400;style:normal;display:swap;}
  style{.body{font:14px/1.5 Body,serif;}.mono{font:14px/1.5 Mono,monospace;}}
  actor main{state amount:Amount="12.00";state loads:number=0;state failures:number=0;
    action loaded(){set loads=loads+1;}action failed(){set failures=failures+1;}
    view{<p class="price">{format_currency(amount,CurrencyCode::literal("USD"),CurrencyFormat {fraction:FractionRule::currency_default(),rounding:Rounding::literal("half_even")})}</p>
      <p class="body">Synthetic text in a static TTF</p><p class="mono">Synthetic text in a static WOFF2</p>
      <img class="png" src={png} alt="Red PNG" on:load={loaded()} on:error={failed()}>
      <img class="jpeg" src={jpeg} alt="Red and blue JPEG" on:load={loaded()} on:error={failed()}>
      <img class="webp" src={webp} alt="Red and blue WebP" on:load={loaded()} on:error={failed()}>
      <p class="loads">{loads}</p><p class="failures">{failures}</p>}}
}"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_all_required_image_and_font_formats_decode_in_ses_and_static_modes() {
    use wodget::web::{self, profile::Profile};
    let linked = assets::link(FORMATS, "module {}").unwrap();
    let policy = assets::policy();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    for static_mode in [false, true] {
        let out = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        super::run_browser(
            out,
            r#"
          const q=s=>document.querySelector(s),until=async f=>{for(let i=0;i<200;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('format decoder timeout');};
          await until(()=>q('.loads').textContent==='3');
          expect(q('.failures').textContent==='0','all image formats decoded');
          expect(q('.price').textContent==='$12.00','formatting and binary asset extensions compose');
          expect(q('.png').naturalWidth===1&&q('.png').naturalHeight===1,'PNG dimensions');
          const canvas=document.createElement('canvas');canvas.width=16;canvas.height=12;const ctx=canvas.getContext('2d');
          for(const name of ['jpeg','webp']){
            const img=q('.'+name);expect(img.naturalWidth===16&&img.naturalHeight===12,name+' dimensions');
            ctx.drawImage(img,0,0);const red=ctx.getImageData(2,5,1,1).data,blue=ctx.getImageData(13,5,1,1).data;
            expect(red[0]>200&&red[2]<60&&blue[2]>200&&blue[0]<60,name+' decoded synthetic pixels');
          }
          await document.fonts.ready;
          expect([...document.fonts].length===2&&[...document.fonts].every(f=>f.status==='loaded'),'both actual font decoders loaded');
          for(const name of ['body','mono']){const element=q('.'+name),family=getComputedStyle(element).fontFamily.split(',')[0];expect(document.fonts.check('16px '+family)&&element.getBoundingClientRect().height>0,name+' rendered');}
          expect(document.querySelectorAll('link[rel=preload][as=font]').length===2,'font preloads are deduplicated');
        "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_assets_route_namespace_matches_rust_without_restricting_asset_free_apps() {
    use wodget::web::{self, navigation::Plan, profile::Profile};
    let mut policy = navigation::policy();
    for provider in policy.providers.values_mut() {
        provider.configuration.as_mut().unwrap()["routes"]["Item"]["path"] = "/:id".into();
    }
    for (profile, payload) in [
        (Profile::Legacy, false),
        (Profile::Uix1, false),
        (Profile::Uix1, true),
    ] {
        let source = if payload {
            navigation::SOURCE.replace(
                "layout workspace;",
                r#"layout workspace;asset red:image from "./red.png";"#,
            )
        } else {
            navigation::SOURCE.into()
        };
        let linked = assets::link(&source, "module {}").unwrap();
        let checked = linked.check_profile(&policy, profile).unwrap();
        let mut out = web::emit(&checked);
        let plans: Vec<Plan> = serde_json::from_str(&out.files["routes.json"]).unwrap();
        let cases: Vec<_> = [
            "/assets",
            "/licenses",
            "/assets.json",
            "/bundle.json",
            "/ordinary",
        ]
        .iter()
        .map(|url| serde_json::json!([url, plans[0].parse(url)]))
        .collect();
        let js = out.files.get_mut("app.js").unwrap();
        *js=js.replacen("try{\n for(const d of Object.values(program.data))","globalThis.assetRouteTest={routeParse,plan:program.providers.go.configuration};\ntry{\n for(const d of Object.values(program.data))",1);
        super::run_browser(
            out,
            &format!(
                r#"
          expect(document.documentElement.dataset.ready==='true','route codec startup');
          for(const [url,expected]of {})expect(JSON.stringify(assetRouteTest.routeParse(assetRouteTest.plan,url))===JSON.stringify(expected),'route namespace parity '+url);
        "#,
                serde_json::to_string(&cases).unwrap()
            ),
        );
    }
}
