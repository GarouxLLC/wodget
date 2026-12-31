//! Conditional UIX-13 target integration; no formatting payload for other programs.
pub(crate) fn runtime(mut source: String) -> String {
    let helpers = format!(
        "{}\n{}\nconst apiFor=a=>harden({{\n format:(name,args)=>formatBuiltin(a,name,args),",
        crate::values::formatting::javascript(),
        include_str!("formatting.js"),
    );
    for (hook, replacement) in [
        ("const apiFor=a=>harden({", helpers.as_str()),
        ("setState(a,path,value);", "formatSetState(a,t,path,value);"),
        (
            "const key=setScope(a,path,field,value);",
            "const key=formatSetScope(a,t,path,field,value);",
        ),
        (
            "flushResources(a);refresh(a);",
            "flushResources(a);formatRefresh(a);",
        ),
    ] {
        assert_eq!(
            source.matches(hook).count(),
            1,
            "formatting hook changed: {hook}"
        );
        source = source.replacen(hook, replacement, 1);
    }
    source
        .replacen("if(t.kind==='text')return",r#"if(name==='CurrencyCode'&&!Object.hasOwn(formattingData.tables.currencies,s))return null;
 if(name==='Zone'&&formatOffset(s)===null&&!Object.hasOwn(formattingData.tables.zones,s))return null;
 if(t.kind==='text')return"#,1)
        .replacen("'UIX-14.v1'","'UIX-13.v1','UIX-14.v1'",1)
        .replacen("const features=program.features;",r#"const features=program.features;
 if(!features.formatting||features.formatting.locale!==formattingData.locale||features.formatting.data_version!==formattingData.tables.version||formattingData.profile!=='UIX-13.v1'||!features.required_features.includes('UIX-13.v1'))fail('UIX_PROFILE');"#,1)
}
pub(crate) fn artifacts(
    checked: &crate::check::Checked<'_>,
    files: &mut std::collections::BTreeMap<String, String>,
) {
    if let Some(data) = &checked.formatting {
        files.insert(
            "formatting.json".into(),
            data.json().expect("checked formatting data"),
        );
        files.insert(
            "formatting-license.txt".into(),
            include_str!("../../../fixtures/formatting/jiff-tzdb-LICENSE-MIT.txt").into(),
        );
    }
}
