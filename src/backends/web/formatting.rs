//! Conditional UIX-13 target integration; no formatting payload for other programs.
pub(crate) fn runtime(source: String) -> String {
    let helpers = format!(
        "const formattingData=JSON.parse(program.formatting);\n{}\n{}\n",
        crate::values::formatting::javascript(),
        r#"
function formatBuiltin(name,args){
 try{
 if(name==='format_currency'){
   const option=formatObject(args[2],['fraction','rounding']),fraction=formatObject(option.fraction,['tag','value']);
   const rule=fraction.tag==='currency_default'?{kind:'currency_default'}:{kind:fraction.tag,value:fraction.value};
   args=[args[0],args[1],{fraction:rule,rounding:option.rounding}];
 }
 return formatValue(name,args,formattingData);
 }catch(error){throw Object.assign(new Error(error.message),{code:error.message});}
}
"#
    );
    source
        .replacen("const apiFor=a=>harden({",&format!("{helpers}const apiFor=a=>harden({{\n format:formatBuiltin,"),1)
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
