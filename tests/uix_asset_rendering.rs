#[path = "support/assets.rs"]
mod assets;
#[path = "support/flow_contract.rs"]
mod flow_contract;
#[path = "support/navigation.rs"]
mod navigation;

#[test]
fn asset_extension_composes_with_text_keyboard_feature() {
    use wodget::web::{self, profile::Profile};
    let source = r#"app "Combined features"{layout workspace;
      asset red:image from "./red.png";
      actor main{state entry:text="";action read(value:TextKeyEvent){}
        view{<img src={red} alt="Red"><input bind:value={entry} on:textkeydown={read(event)}>}
      }}"#;
    let linked = assets::link(source, "module {}").unwrap();
    let policy = assets::policy();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    for (out, script) in [
        (web::emit(&checked), "app.js"),
        (
            web::static_execution::emit(&checked, None).unwrap(),
            "app.js",
        ),
    ] {
        let features: serde_json::Value =
            serde_json::from_str(&out.files["features.json"]).unwrap();
        for feature in ["UIX-04.v1", "UIX-02.text-key"] {
            assert!(
                features["required_features"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|value| value == feature)
            );
            assert!(out.files[script].contains(&format!("'{feature}'")));
        }
    }
}

#[test]
fn asset_free_programs_omit_asset_runtime_and_event_schema() {
    use wodget::web::{self, profile::Profile};
    let source = r#"app "Plain"{layout workspace;actor main{view{<p>Plain</p>}}}"#;
    let linked = assets::link(source, "module {}").unwrap();
    let policy = assets::policy();
    for profile in [Profile::Legacy, Profile::Uix1] {
        let out = web::emit(&linked.check_profile(&policy, profile).unwrap());
        let script = &out.files["app.js"];
        for code in [
            "installImage",
            "activateImages",
            "const assetBase",
            "ImageEvent",
            "ASSET_VALUE",
            "\"assets\":",
            "UIX-04.v1",
        ] {
            assert!(!script.contains(code), "{profile:?}: {code}");
        }
        // The document reader and editor runtimes are part of every page.
        // Each names `assetBase` once, on the path that loads an image of a
        // document; such an image is an `asset<image>` value, which only a
        // program that declares assets has. The asset runtime that defines
        // `assetBase` is the part omitted here.
        assert_eq!(script.matches("assetBase").count(), 2, "{profile:?}");
        for path in [
            "image.src=new URL(asset.path,assetBase).href",
            "imageSource:symbol=>new URL(program.assets[symbol].path,assetBase).href",
        ] {
            assert!(script.contains(path), "{profile:?}: {path}");
        }
        assert!(!out.files.contains_key("assets.json"));
    }
    let events = source.replace(
        "actor main{",
        "actor main{state image:ImageEvent={loaded:false};",
    );
    let out = assets::compile(&events, "module {}").unwrap();
    assert!(out.files["app.js"].contains("ImageEvent"));
    assert!(out.files["features.json"].contains("UIX-04.v1"));
}

#[test]
fn asset_route_names_are_reserved_only_when_payloads_are_declared() {
    use wodget::web::{self, navigation::Plan, profile::Profile};
    let mut policy = navigation::policy();
    for provider in policy.providers.values_mut() {
        provider.configuration.as_mut().unwrap()["routes"]["Item"]["path"] = "/:id".into();
    }
    for declarations in ["", r#"asset red:image from "./red.png";"#] {
        let source = navigation::SOURCE.replace(
            "layout workspace;",
            &format!("layout workspace;{declarations}"),
        );
        let linked = assets::link(&source, "module {}").unwrap();
        let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
        let out = web::emit(&checked);
        let plans: Vec<Plan> = serde_json::from_str(&out.files["routes.json"]).unwrap();
        for name in ["assets", "licenses", "assets.json", "bundle.json"] {
            assert_eq!(
                plans[0].matches_path(&format!("/{name}")),
                declarations.is_empty()
            );
            assert_eq!(
                plans[0].parse(&format!("/{name}")).is_some(),
                declarations.is_empty()
            );
        }
        assert_eq!(
            out.files["routes.json"].contains("asset_paths"),
            !declarations.is_empty()
        );
    }
    for provider in policy.providers.values_mut() {
        provider.configuration.as_mut().unwrap()["routes"]["New"]["path"] = "/assets/new".into();
    }
    let linked = assets::link(navigation::SOURCE, "module {}").unwrap();
    for profile in [Profile::Legacy, Profile::Uix1] {
        linked.check_profile(&policy, profile).unwrap();
    }
    let source = navigation::SOURCE.replace(
        "layout workspace;",
        r#"layout workspace;asset red:image from "./red.png";"#,
    );
    assert_eq!(
        assets::link(&source, "module {}")
            .unwrap()
            .check_profile(&policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "ROUTE_SCHEMA"
    );
}

#[test]
fn application_bases_are_closed_and_do_not_change_asset_identity() {
    use wodget::web::{self, ApplicationBase, profile::Profile};
    for invalid in [
        "",
        "apps/x/",
        "//",
        "/apps/x",
        "/apps//x/",
        "/./",
        "/../",
        "/a/%2f/",
        "/a?b/",
        "/a#b/",
        "/a\\b/",
        "/é/",
        "https://example.test/",
    ] {
        assert!(ApplicationBase::parse(invalid).is_err(), "{invalid}");
    }
    let linked = assets::link(r#"app "Base"{layout workspace;asset red:image from "./red.png";
      asset body:font from "./body.ttf";font Body{regular:body;weight:400;style:normal;display:swap;}
      actor main{view{<img src={red} alt="Base">}}}"#, "module {}").unwrap();
    let policy = assets::policy();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    let root = web::emit(&checked);
    let base = ApplicationBase::parse("/apps/example/").unwrap();
    let nested = web::emit_at(&checked, &base);
    assert_eq!(root.files["assets.json"], nested.files["assets.json"]);
    assert_eq!(root.files["app.css"], nested.files["app.css"]);
    assert!(!root.files.contains_key("application.json"));
    assert!(nested.files["index.html"].contains("src=\"/apps/example/app.js\""));
    assert!(nested.files["index.html"].contains("href=\"/apps/example/assets/"));
    assert!(nested.files["app.js"].contains("routeParse(plan,applicationLocation())"));
    let static_out = web::static_execution::emit_at(&checked, None, &base).unwrap();
    assert!(!static_out.files["index.html"].contains("unsafe-eval"));
    assert_eq!(static_out.files["assets.json"], root.files["assets.json"]);
}

#[test]
fn typed_images_compile_through_imports_functions_defaults_and_optional_props() {
    let library = r#"module {
      export asset red: image from "../red.png";
      export fn select(value:option<asset<image>>) -> asset<image> = value_or(value,red);
      export component Picture {prop image:option<asset<image>> = red;
        view{<img src={select(image)} alt="Red" width="1" height="1">}}
    }"#;
    let app = r#"app "Assets" {layout workspace;
      import {red,Picture,select} from "./ui/library.ifc";
      actor main {derive chosen:option<asset<image>> = red;
        view{<Picture></Picture><Picture image={red}></Picture><img src={select(chosen)} alt="" loading="lazy">}}}"#;
    let out = assets::compile(app, library).unwrap();
    assert_eq!(out.binary_files.len(), 1);
    assert!(out.files["features.json"].contains("UIX-04.v1"));
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    let formatted = wodget::language::formatter::format(app).unwrap();
    assert_eq!(
        wodget::language::formatter::format(&formatted).unwrap(),
        formatted
    );
    assert_eq!(
        assets::compile(&formatted, library)
            .unwrap()
            .binary_files
            .len(),
        1
    );
}

#[test]
fn asset_globals_keep_defining_scope_when_callers_shadow_names() {
    let library = r#"module {export asset red:image from "../red.png";
      export fn logo() -> asset<image> = red;
      export component Picture {view{<img src={red} alt="Library">}}}"#;
    let app = r#"app "Scope" {layout workspace; import {logo,Picture} from "./ui/library.ifc";
      actor main {state red:text="secret";view{<Picture></Picture><img src={logo()} alt="App">}}}"#;
    assets::compile(app, library).unwrap();
}

#[test]
fn asset_bindings_do_not_capture_actor_metadata_or_behavior_aliases() {
    let library = r#"module {export asset red:image from "../red.png";
      export behavior Counter(){state count:number=3;output value:number=count;expose increment;action increment(){set count=count+1;}}}"#;
    for (imports, body) in [
        (
            "red as run",
            r#"action run(){} view{<p>{run.pending}</p><button on:click={run()}>Run</button>}"#,
        ),
        (
            "red as value,red as increment,Counter",
            r#"use counter=Counter() lifetime actor {output value=value;action increment=increment;} view{<p>{value}{increment.pending}</p><button on:click={increment()}>Increment</button>}"#,
        ),
        (
            "red as transfer",
            r#"interaction transfer{source text;target text;placement container;keyboard linear-horizontal;accept(item,destination)=item!=destination;drop moved;}action moved(item:text,destination:text){}view{<div drag:surface={transfer}><section drag:target={transfer} drag:key={"target"} drag:value={"target"} drag:label={"Target"}><button drag:source={transfer} drag:key={"source"} drag:value={"source"} drag:label={"Source"}>Move</button></section></div>}"#,
        ),
    ] {
        let app = format!(
            r#"app "Bindings"{{layout workspace;import {{{imports}}} from "./ui/library.ifc";actor main{{{body}}}}}"#
        );
        let policy = assets::policy();
        if let Err(error) = assets::compile_with_policy(&app, library, &policy) {
            panic!("{imports}: {error}");
        }
    }
}

#[test]
fn font_aliases_preserve_dimension_and_hash_tokens_in_custom_properties() {
    let output = assets::compile(assets::FONT_TOKEN_SOURCE, "module {}").unwrap();
    let css = &output.files["app.css"];
    for declaration in [
        "--spacing:12px;",
        "--negative:-12px;",
        "--exponent:1e3px;",
        "--fraction:.5px;",
        "--color:#face;",
    ] {
        assert!(css.contains(declaration), "{declaration}");
    }
    assert!(css.contains("--family:ifc-font-"));
    assert!(!css.contains("--family:px,face"));
}

#[test]
fn imported_font_symbols_compose_with_custom_properties_without_family_collisions() {
    use sha2::{Digest, Sha256};
    let library = r#"module {export asset body:font from "../body.ttf";
      export font Body{regular:body;weight:400;style:normal;display:swap;}
      style{.library{font-family:Body,sans-serif;}.library-short{font:13px/1.5 Body,sans-serif;}}}"#;
    let app = r#"app "Fonts"{layout workspace;import {body,Body as Imported} from "./ui/library.ifc";
      font Body{regular:body;weight:700;style:normal;display:fallback;}
      style{:root{--body:Imported;}.local{font-family:Body,sans-serif;}.imported{font-family:var(--body,Imported),sans-serif;}.short{font:italic 700 13px/1.5 Body,sans-serif;}}
      actor main{view{<p class="local imported">Local</p>}}}"#;
    let out = assets::compile(app, library).unwrap();
    let imported = format!(
        "ifc-font-{}",
        format_args!("{:x}", Sha256::digest(b"M$ui/library.ifc::Body"))
    );
    let local = format!(
        "ifc-font-{}",
        format_args!("{:x}", Sha256::digest(b"M$app.ifc::Body"))
    );
    assert_ne!(local, imported);
    let css = &out.files["app.css"];
    assert!(css.contains(&format!("--body:{imported};")));
    assert!(css.contains(&format!("var(--body,{imported})")));
    assert!(css.contains(&format!(".local{{font-family:{local},sans-serif;")));
    assert!(css.contains(&format!(
        ".short{{font:italic 700 13px/1.5 {local},sans-serif;"
    )));
    assert!(css.contains(&format!(
        ".library-short{{font:13px/1.5 {imported},sans-serif;"
    )));
    assert_eq!(out.binary_files.len(), 1);

    let ambiguous = app
        .replace("font:italic 700 13px/1.5 Body", "font:var(--size) Body")
        .replace("--body:Imported;", "--body:Imported;--size:13px;");
    assert_eq!(
        assets::compile(&ambiguous, library).err().unwrap().code,
        "ASSET_FONT_SHORTHAND"
    );

    let keyword = app
        .replace("font Body{", "font italic{")
        .replace("font-family:Body,", "font-family:italic,")
        .replace("13px/1.5 Body,", "13px/1.5 italic,");
    let output = assets::compile(&keyword, library).unwrap();
    let name = format!("ifc-font-{:x}", Sha256::digest(b"M$app.ifc::italic"));
    assert!(
        output.files["app.css"].contains(&format!("font:italic 700 13px/1.5 {name},sans-serif;"))
    );
}

#[test]
fn asset_type_containment_is_local_and_never_a_portable_wire_value() {
    let prefix = r#"app "Schemas"{layout workspace;asset red:image from "./red.png";
      record Payload{image:option<asset<image>>;} union Choice{Empty; Present(Payload);} "#;
    // Each program has one actor: a program without one is refused by the
    // actor count (`ACTORS`) before any schema is examined. A declared
    // operation is refused as unapproved (`CAP_AUTHORITY`) before its schema
    // is examined, so the two capability cases are checked with a policy
    // that approves them; the approval does not admit the asset value.
    let actor = "actor main{view{<p>Schema</p>}}";
    let approved = || -> wodget::check::Policy {
        serde_json::from_value(serde_json::json!({
            "schema_version": 3, "data": {}, "capabilities": {},
            "records": {"Payload": {"image": {"option": {"asset": "image"}}}},
            "unions": {"Choice": {"Empty": null, "Present": {"record": "Payload"}}},
            "operations": {
                "send": {"kind": "mutation", "input": {"record": "Payload"}, "output": "bool", "binding": "api"},
                "read": {"kind": "query", "input": "bool", "output": {"record": "Choice"}, "binding": "api"}
            },
            "providers": {"api": {"transport": "json", "path": "/api/schemas"}},
            "actors": {"main": {"reads": [], "uses": []}}
        }))
        .unwrap()
    };
    for (extra, policy) in [
        (
            format!("capability send mutation(Payload) -> bool;{actor}"),
            approved(),
        ),
        (
            format!("capability read query(bool) -> Choice;{actor}"),
            approved(),
        ),
        (
            format!("data store {{image:option<asset<image>>=null;}}{actor}"),
            assets::policy(),
        ),
        (
            "actor main{form editor:Payload={image:null};view{<p>Form</p>}}".to_owned(),
            assets::policy(),
        ),
    ] {
        let app = format!("{prefix}{extra}}}");
        let error = assets::compile_with_policy(&app, "module {}", &policy)
            .err()
            .unwrap();
        assert_eq!(error.code, "ASSET_LOCAL_ONLY", "{extra}: {error}");
    }
    let app = format!(
        r#"{prefix}actor main{{state current:option<asset<image>>=null;
      action choose(value:asset<image>){{set current=value;}}
      view{{<button on:click={{choose(red)}}>Select</button><img src={{value_or(current,red)}} alt="Selected">}}}}}}"#
    );
    assets::compile(&app, "module {}").unwrap();
}

#[test]
fn images_reject_text_font_and_implicit_string_coercion() {
    for view in [
        r#"<img src="/red.png" alt="Wrong">"#,
        r#"<img src={"app.ifc::red"} alt="Wrong">"#,
        r#"<img src={font} alt="Wrong">"#,
        r#"<img src={red}>"#,
        r#"<img src={red} alt="Wrong" loading="automatic">"#,
        r#"<img src={red} alt="Wrong" width="0">"#,
        r#"<p>{red}</p>"#,
        r#"<p>{text(red)}</p>"#,
    ] {
        let app = format!(
            r#"app "Rejected" {{layout workspace; asset red:image from "./red.png";
          asset font:font from "./body.ttf";actor main {{view{{{view}}}}}}}"#
        );
        assert!(assets::compile(&app, "module {}").is_err(), "{view}");
    }
}

/// The status and dependency kind of the rule forbidding the `pick` input site
/// from reaching an asset request, for a view placed beside the bound control.
/// The same program is first compiled with no contract.
fn pick_to_asset_request(
    view: &str,
) -> (
    wodget::flow_contract::RuleStatus,
    Option<wodget::flow_contract::vocabulary::DependencyKind>,
) {
    use wodget::{check::ContractOptions, flow_contract::Contract, web::profile::Profile};
    let app = format!(
        r#"app "Flow" {{layout workspace; asset red:image from "./red.png";
          asset blue:image from "./blue.png";actor main {{state pick:text="";view{{<input type="text" input="pick" bind:value={{pick}}>{view}}}}}}}"#
    );
    let linked = assets::link(&app, "module {}").unwrap();
    let policy = assets::policy();
    if let Err(error) = linked.check_profile(&policy, Profile::Uix1) {
        panic!("{view}: {error}");
    }
    let text = flow_contract::contract(
        vec![
            flow_contract::input("pick", "actor:main/pick"),
            flow_contract::effect("assets", "asset_request"),
        ],
        &[("r1", "pick", "assets")],
    );
    let contract = Contract::from_boundary(Some(&text)).unwrap();
    let report = match linked.check_profile_with_contract(
        &policy,
        Profile::Uix1,
        ContractOptions::new(&contract),
    ) {
        Ok(checked) => checked.flow_contract().clone(),
        Err(failure) => {
            assert_eq!(
                failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION",
                "{view}: {}",
                failure.diagnostic
            );
            *failure.report.expect("a violation carries the report")
        }
    };
    (
        flow_contract::status(&report, "r1"),
        report.rules[0].dependency,
    )
}

/// F1 asset-load sink, converted: what chooses an asset, or whether it is
/// requested, reaches `asset_request`. Both are reported as a control
/// dependency, including the `if` expression that picks the asset: its
/// condition selects which constant asset is requested. The last two programs
/// were rejected by the retired layout and commit observations (I10-I14,
/// `removed`): an image's width, and text rendered beside an image, are
/// reported as not reaching the request.
#[test]
fn asset_request_contract_follows_what_chooses_or_gates_an_asset() {
    use wodget::flow_contract::{RuleStatus, vocabulary::DependencyKind};
    assert_eq!(
        [
            r#"<img src={if pick=="" then red else blue} alt="Choice">"#,
            r#"{#if pick==""}<img src={red} alt="Conditional">{/if}"#,
            r#"<img src={red} alt="Size" width={if pick=="" then 1 else 2}>"#,
            r#"<img src={red} alt="Image"><p>{pick}</p>"#,
        ]
        .map(pick_to_asset_request),
        [
            (RuleStatus::Violated, Some(DependencyKind::Control)),
            (RuleStatus::Violated, Some(DependencyKind::Control)),
            (RuleStatus::Passed, None),
            (RuleStatus::Passed, None),
        ]
    );
}

/// I10-I14 are retired (`removed`): the lazy-layout observation that rejected
/// an image beside another actor's rendered state is gone, so both loading
/// modes compile.
#[test]
fn eager_and_lazy_images_compile_beside_another_actors_rendered_state() {
    for loading in ["eager", "lazy"] {
        let app = format!(
            r#"app "Layout" {{layout workspace;asset red:image from "./red.png";
          actor main {{view{{<img src={{red}} alt="Layout" loading="{loading}">}}}}
          actor other {{state note:text="synthetic";view{{<p>{{note}}</p>}}}}}}"#
        );
        if let Err(error) = assets::compile(&app, "module {}") {
            panic!("{loading}: {error}");
        }
    }
}
