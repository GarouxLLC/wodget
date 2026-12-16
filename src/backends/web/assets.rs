//! Checked bundled asset descriptors and owned image decode delivery.
use std::collections::BTreeMap;

/// Encode each distinct checked payload once. Symbols, manifests, binary output
/// and notices retain their original identity; only resource delivery changes.
pub(super) fn inline_urls(checked: &crate::check::Checked<'_>) -> BTreeMap<String, String> {
    const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    checked
        .assets
        .payloads
        .iter()
        .map(|(path, payload)| {
            let mut url = format!("data:{};base64,", payload.mime());
            for chunk in payload.bytes().chunks(3) {
                let a = chunk[0];
                let b = chunk.get(1).copied().unwrap_or(0);
                let c = chunk.get(2).copied().unwrap_or(0);
                url.push(BASE64[usize::from(a >> 2)] as char);
                url.push(BASE64[usize::from((a & 3) << 4 | b >> 4)] as char);
                url.push(if chunk.len() > 1 {
                    BASE64[usize::from((b & 15) << 2 | c >> 6)] as char
                } else {
                    '='
                });
                url.push(if chunk.len() > 2 {
                    BASE64[usize::from(c & 63)] as char
                } else {
                    '='
                });
            }
            (path.clone(), url)
        })
        .collect()
}

pub(super) fn enabled(checked: &crate::check::Checked<'_>) -> bool {
    checked
        .features
        .required_features
        .iter()
        .any(|feature| feature == "UIX-04.v1")
}

/// Install the optional presentation hooks only in an admitted asset target.
/// Exact marker counts make template drift a compiler failure, never a silently
/// omitted decoder/type/lifetime check. Asset-free target bytes stay unchanged.
pub(super) fn extend(mut runtime: String) -> String {
    extend_source(&mut runtime, SOURCE);
    runtime
}

pub(super) fn extend_embedded(mut runtime: String) -> String {
    extend_source(&mut runtime, EMBEDDED);
    runtime
}

/// Transform only the compiler runtime template, before authored strings or
/// provider material are joined to it. All image owners keep their decoder and
/// lifetime logic. Files-mode output remains unchanged.
pub(super) fn extend_inline(
    runtime: String,
    urls: &BTreeMap<String, String>,
    has_reader: bool,
    has_editor: bool,
) -> String {
    let mut runtime = extend_embedded(runtime);
    replace(
        &mut runtime,
        "const assetBase=new URL('.',import.meta.url);",
        &format!(
            "const assetUrls=Object.freeze({});",
            serde_json::to_string(urls).expect("checked asset URLs")
        ),
        1,
    );
    for (from, to, enabled) in [
        (
            "new URL(descriptor.path,assetBase).href",
            "assetUrls[descriptor.path]",
            true,
        ),
        (
            "new URL(asset.path,assetBase).href",
            "assetUrls[asset.path]",
            has_reader,
        ),
        (
            "new URL(program.assets[symbol].path,assetBase).href",
            "assetUrls[program.assets[symbol].path]",
            has_editor,
        ),
    ] {
        if enabled {
            replace(&mut runtime, from, to, 1);
        } else {
            assert_eq!(
                runtime.matches(from).count(),
                0,
                "unexpected asset runtime marker when subsystem disabled: {from}"
            );
        }
    }
    runtime
}

fn replace(runtime: &mut String, needle: &str, replacement: &str, count: usize) {
    assert_eq!(
        runtime.matches(needle).count(),
        count,
        "asset runtime marker: {needle}"
    );
    *runtime = runtime.replace(needle, replacement);
}

fn extend_source(runtime: &mut String, source: &str) {
    replace(
        runtime,
        "function interactionPayload(name,e,el){",
        &format!(
            "{source}\nfunction interactionPayload(name,e,el){{\n if(name==='load'||name==='error')return {{loaded:e.loaded}};"
        ),
        1,
    );
    replace(
        runtime,
        " installDrag(a,r,deliver);",
        " installDrag(a,r,deliver);\n installImage(a,r,deliver);",
        1,
    );
    replace(
        runtime,
        " for(const [event,binding]of Object.entries(n.events)){",
        " for(const [event,binding]of Object.entries(n.events)){\n   if(n.tag==='img'&&(event==='load'||event==='error'))continue;",
        1,
    );
    replace(
        runtime,
        "  const model=n.binding?v[n.binding.slot]:attrs.value;",
        "  if(n.tag==='img'){typed(attrs.src,{asset:'image'});for(const name of ['width','height'])if(attrs[name]!==undefined&&(!Number.isInteger(Number(attrs[name]))||Number(attrs[name])<1||Number(attrs[name])>__IFC_LIMIT_native_image_dimension__))fail('UIX_IMAGE_BOUNDS');}\n  const model=n.binding?v[n.binding.slot]:attrs.value;",
        1,
    );
    replace(
        runtime,
        "     if(name==='open'&&r.dialog)r.dialog.desired=value;",
        "     if(name==='src'&&r.image){r.image.desired=value;continue;}\n     if(name==='open'&&r.dialog)r.dialog.desired=value;",
        1,
    );
    replace(
        runtime,
        "nativeSync(a);if(!focusManaged(a))restoreFocus(focus,a.root);activateHosts();",
        "nativeSync(a);if(!focusManaged(a))restoreFocus(focus,a.root);activateHosts();activateImages();",
        2,
    );
    replace(
        runtime,
        "  if(depth>(completeValues?__IFC_LIMIT_complete_value_depth__:__IFC_LIMIT_value_depth__)||(!completeValues&&++budget.n>__IFC_LIMIT_value_nodes__))fail('VALUE_REJECTED');",
        "  if(depth>(completeValues?__IFC_LIMIT_complete_value_depth__:__IFC_LIMIT_value_depth__)||(!completeValues&&++budget.n>__IFC_LIMIT_value_nodes__))fail('VALUE_REJECTED');\n  if(t.asset){if(typeof v!=='string'||!Object.hasOwn(program.assets||{},v)||program.assets[v].kind!==t.asset)fail('ASSET_VALUE');return v;}",
        1,
    );
    replace(runtime, "'UIX-02.refs',", "'UIX-02.refs','UIX-04.v1',", 1);
    replace(
        runtime,
        " const features=program.features;",
        " if(typeof routeReserved!=='undefined'&&Object.keys(program.assets).length)for(const name of ['assets','licenses','assets.json','application.json','features.json','bundle.json'])routeReserved.add(name);\n const features=program.features;",
        1,
    );
}

macro_rules! source {
    ($base:literal) => { concat!(r#"
const assetBase=new URL('.',"#,$base,r#");
const assetImages=new Set();
function installImage(a,r,deliver){
 if(r.n.tag!=='img')return;
 r.image={desired:null,applied:null,revision:0};assetImages.add(r);
 r.image.deliver=loaded=>deliver(loaded?'load':'error',{loaded});
 r.image.actor=a;
 r.lifetime.cleanup.add(()=>{r.image.revision++;assetImages.delete(r);r.el.removeAttribute('src');});
}
function activateImages(){
 for(const r of assetImages){
  const image=r.image;if(!r.live||!r.lifetime.live||!image.actor.live||!r.el.isConnected||image.desired===image.applied)continue;
  const symbol=typed(image.desired,{asset:'image'}),descriptor=program.assets[symbol];
  const revision=++image.revision;image.applied=symbol;
  r.el.src=new URL(descriptor.path,assetBase).href;
  const complete=loaded=>{if(!r.live||!r.lifetime.live||!image.actor.live||!r.el.isConnected||image.revision!==revision||image.desired!==symbol)return;image.deliver(loaded);};
  r.el.decode().then(()=>complete(true),()=>complete(false));
 }
}
"#) };
}
pub(crate) const SOURCE: &str = source!("document.currentScript?.src||location.href");
const EMBEDDED: &str = source!("import.meta.url");
