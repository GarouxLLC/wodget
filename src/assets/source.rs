//! Pure declaration admission and snapshot packaging. Never opens source paths.
use super::bundle::{AssetBundle, AssetInput, AssetKind};
use crate::{Diagnostic, ast::Program};
use std::collections::BTreeSet;

pub(crate) type Snapshots = std::collections::BTreeMap<String, std::sync::Arc<[u8]>>;

pub(crate) fn symbol(program: &Program, asset: &crate::ast::Asset) -> String {
    if let Some(name) = asset.name.strip_prefix("M$") {
        return name.into();
    }
    let importer = asset
        .span
        .file
        .and_then(|id| program.sources.get(&id))
        .map_or("input.ifc", |file| file.path());
    format!("{importer}::{}", asset.name)
}
pub(crate) fn font_family(identity: &str) -> String {
    format!("ifc-font-{}", crate::artifacts::digest(identity.as_bytes()))
}

pub(crate) fn inputs(program: &Program) -> Result<Vec<AssetInput>, Diagnostic> {
    if program.assets.len() > crate::limits::asset_count()
        || program.fonts.len() > crate::limits::asset_count()
    {
        return Err(super::error(
            "ASSET_LIMIT",
            "at most 256 assets and 256 font faces",
        ));
    }
    let mut names: BTreeSet<_> = program
        .components
        .iter()
        .map(|v| &v.name)
        .chain(program.functions.iter().map(|v| &v.name))
        .chain(program.records.iter().map(|v| &v.name))
        .chain(program.unions.iter().map(|v| &v.name))
        .chain(program.queries.iter().map(|v| &v.name))
        .chain(program.behaviors.iter().map(|v| &v.name))
        .chain(program.scalars.keys())
        .collect();
    let mut inputs = vec![];
    for asset in &program.assets {
        let result = (|| {
            if !names.insert(&asset.name) {
                return Err(super::error("ASSET_DECLARATION", "duplicate asset name"));
            }
            let importer = asset
                .span
                .file
                .and_then(|id| program.sources.get(&id))
                .map_or("input.ifc", |file| file.path());
            let path = crate::modules::resolve_asset_path(importer, &asset.path)?;
            let licenses = asset
                .licenses
                .iter()
                .map(|license| crate::modules::resolve_asset_path(importer, license))
                .collect::<Result<Vec<_>, _>>()?;
            let symbol = symbol(program, asset);
            Ok(AssetInput {
                symbol,
                kind: asset.kind,
                path,
                licenses,
            })
        })();
        inputs.push(result.map_err(|e: Diagnostic| e.with_fallback_span(asset.span))?);
    }
    for font in &program.fonts {
        if !names.insert(&font.name)
            || !(1..=1000).contains(&font.weight)
            || !["normal", "italic"].contains(&font.style.as_str())
            || !["auto", "block", "swap", "fallback", "optional"].contains(&font.display.as_str())
            || !program
                .assets
                .iter()
                .any(|asset| asset.name == font.regular && asset.kind == AssetKind::Font)
        {
            return Err(
                super::error("ASSET_FONT", "invalid font face or missing font asset")
                    .at_span(font.span),
            );
        }
    }
    Ok(inputs)
}

pub(crate) fn package(program: &Program) -> Result<AssetBundle, Diagnostic> {
    let inputs = inputs(program)?;
    super::bundle::build(&inputs, &program.asset_snapshots)
}
