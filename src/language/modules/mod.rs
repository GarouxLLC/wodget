//! Deterministic source-module linking. No filesystem or runtime loader.
pub const MAX_DEPTH: usize = crate::limits::DEFAULT.module_depth;
pub const MAX_FILE_BYTES: usize = crate::limits::DEFAULT.source_file_bytes;
pub const MAX_BYTES: usize = crate::limits::DEFAULT.source_total_bytes;
pub const MAX_FILES: usize = crate::limits::DEFAULT.module_files;
mod asset_names;
mod font_names;
mod rename;
use crate::{
    Diagnostic,
    ast::Program,
    check::{Checked, Policy},
    parser,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub struct Import {
    pub span: crate::ast::Span,
    pub path: String,
    pub names: Vec<(String, String, crate::ast::Span)>,
    pub reexport: bool,
}
pub struct Unit {
    pub program: Program,
    pub library: bool,
    pub imports: Vec<Import>,
    pub exports: Vec<(String, String, crate::ast::Span)>,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Asset,
    Font,
    Behavior,
    Query,
    Component,
    Function,
    Type,
}
#[derive(Clone, Serialize)]
struct Symbol {
    #[serde(skip)]
    scalar: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    origins: Vec<super::source::Origin>,
    #[serde(skip)]
    origin_paths: Vec<String>,
    kind: Kind,
    identity: String,
}
type Bindings = BTreeMap<String, Symbol>;
#[derive(Serialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub entry: String,
    pub files: Vec<ModuleInfo>,
}
#[derive(Serialize)]
pub struct ModuleInfo {
    pub id: usize,
    pub path: String,
    pub source: super::source::SourceFile,
    pub line_count: usize,
    imports: Vec<String>,
    bindings: Bindings,
    exports: Bindings,
}
pub struct LinkedProgram {
    pub program: Program,
    pub manifest: Manifest,
}

fn attach_sources(program: &mut Program, files: &[ModuleInfo]) {
    for file in files {
        program.sources.insert(file.id, file.source.clone());
        program.visible_types.insert(
            file.id,
            file.bindings
                .values()
                .filter(|s| s.kind == Kind::Type)
                .map(|s| s.identity.clone())
                .collect(),
        );
    }
}
impl LinkedProgram {
    /// Attach already acquired bytes. The deterministic boundary validates only
    /// declared, reachable assets and retains a deduplicated immutable snapshot.
    pub fn with_asset_snapshots(
        mut self,
        snapshots: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, Diagnostic> {
        let inputs = crate::assets::source::inputs(&self.program)?;
        crate::assets::bundle::build(&inputs, snapshots)?;
        let mut captured = BTreeMap::new();
        let mut distinct: BTreeMap<String, std::sync::Arc<[u8]>> = BTreeMap::new();
        for path in inputs
            .iter()
            .flat_map(|input| std::iter::once(&input.path).chain(&input.licenses))
        {
            let bytes = &snapshots[path];
            let value = distinct
                .entry(crate::artifacts::digest(bytes))
                .or_insert_with(|| std::sync::Arc::from(bytes.as_slice()));
            captured.insert(path.clone(), value.clone());
        }
        self.program.asset_snapshots = std::sync::Arc::new(captured);
        Ok(self)
    }
    /// Inspect pure packaging without invoking a renderer or opening any paths.
    pub fn asset_bundle(&self) -> Result<crate::assets::bundle::AssetBundle, Diagnostic> {
        crate::assets::source::package(&self.program)
    }
    pub fn check<'a>(&'a self, policy: &'a Policy) -> Result<Checked<'a>, Diagnostic> {
        self.check_profile(policy, crate::web::profile::Profile::default())
    }
    pub fn check_profile<'a>(
        &'a self,
        policy: &'a Policy,
        profile: crate::web::profile::Profile,
    ) -> Result<Checked<'a>, Diagnostic> {
        self.check_profile_with_options(policy, profile, crate::check::CheckOptions::default())
    }
    pub fn check_profile_with_options<'a>(
        &'a self,
        policy: &'a Policy,
        profile: crate::web::profile::Profile,
        options: crate::check::CheckOptions,
    ) -> Result<Checked<'a>, Diagnostic> {
        crate::check::check_profile_with_options(&self.program, policy, profile, options)
            .map_err(|e| locate(e, &self.manifest.files))
    }
    pub fn check_recovering<'a>(
        &'a self,
        policy: &'a Policy,
    ) -> crate::check::RecoveringCheckResult<'a> {
        self.check_profile_recovering(policy, crate::web::profile::Profile::default())
    }
    pub fn check_profile_recovering<'a>(
        &'a self,
        policy: &'a Policy,
        profile: crate::web::profile::Profile,
    ) -> crate::check::RecoveringCheckResult<'a> {
        let mut result = crate::check::check_profile_recovering(&self.program, policy, profile);
        result.diagnostics = result
            .diagnostics
            .into_iter()
            .map(|d| locate(d, &self.manifest.files))
            .collect();
        result.warnings = result
            .warnings
            .into_iter()
            .map(|w| locate(w, &self.manifest.files))
            .collect();
        result
    }
    /// Check the linked program and a flow contract against it.
    pub fn check_profile_with_contract<'a>(
        &'a self,
        policy: &'a Policy,
        profile: crate::web::profile::Profile,
        contract: crate::check::ContractOptions<'_>,
    ) -> Result<Checked<'a>, crate::check::ContractFailure> {
        self.check_profile_with_contract_and_options(
            policy,
            profile,
            contract,
            crate::check::CheckOptions::default(),
        )
    }
    pub fn check_profile_with_contract_and_options<'a>(
        &'a self,
        policy: &'a Policy,
        profile: crate::web::profile::Profile,
        contract: crate::check::ContractOptions<'_>,
        options: crate::check::CheckOptions,
    ) -> Result<Checked<'a>, crate::check::ContractFailure> {
        crate::check::check_profile_with_contract_and_options(
            &self.program,
            policy,
            profile,
            contract,
            options,
        )
        .map_err(|mut failure| {
            failure.diagnostic = locate(failure.diagnostic, &self.manifest.files);
            if let Some(report) = &mut failure.report {
                report.diagnostics = std::mem::take(&mut report.diagnostics)
                    .into_iter()
                    .map(|diagnostic| locate(diagnostic, &self.manifest.files))
                    .collect();
            }
            failure
        })
    }
    pub fn compile(
        &self,
        policy: &Policy,
        demo: bool,
    ) -> Result<crate::artifacts::Artifacts, Diagnostic> {
        self.compile_profile(policy, demo, crate::web::profile::Profile::default())
    }
    pub fn compile_profile(
        &self,
        policy: &Policy,
        demo: bool,
        profile: crate::web::profile::Profile,
    ) -> Result<crate::artifacts::Artifacts, Diagnostic> {
        self.compile_profile_at(
            policy,
            demo,
            profile,
            &crate::web::ApplicationBase::default(),
        )
    }
    /// Emit web (or demo) artifacts from an already-checked program produced by
    /// this linked program, without re-running checking or flow-contract
    /// analysis.
    pub fn emit_checked_at(
        &self,
        checked: &Checked<'_>,
        demo: bool,
        base: &crate::web::ApplicationBase,
    ) -> crate::artifacts::Artifacts {
        let mut out = if demo {
            crate::demo::emit_at(checked, base)
        } else {
            crate::web::emit_at(checked, base)
        };
        out.files.insert(
            "modules.json".into(),
            serde_json::to_string_pretty(&self.manifest).expect("module manifest"),
        );
        out
    }
    pub fn compile_profile_at(
        &self,
        policy: &Policy,
        demo: bool,
        profile: crate::web::profile::Profile,
        base: &crate::web::ApplicationBase,
    ) -> Result<crate::artifacts::Artifacts, Diagnostic> {
        let checked = self.check_profile(policy, profile)?;
        Ok(self.emit_checked_at(&checked, demo, base))
    }
    pub fn compile_profile_at_with_contract(
        &self,
        policy: &Policy,
        demo: bool,
        profile: crate::web::profile::Profile,
        base: &crate::web::ApplicationBase,
        contract: crate::check::ContractOptions<'_>,
    ) -> Result<crate::artifacts::Artifacts, crate::check::ContractFailure> {
        let checked = self.check_profile_with_contract(policy, profile, contract)?;
        Ok(self.emit_checked_at(&checked, demo, base))
    }
}
fn error(code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, 1, 1)
}
fn at(mut e: Diagnostic, path: &str) -> Diagnostic {
    if e.source.is_none() || e.source.as_deref() == Some("input.ifc") {
        e.source = Some(path.into());
    }
    e
}

fn locate(mut e: Diagnostic, files: &[ModuleInfo]) -> Diagnostic {
    for related in &mut e.related {
        if let Some(file) = files.iter().find(|file| Some(file.id) == related.file) {
            related.source = Some(file.path.clone());
            if let Some(range) = related.range
                && let Some((line, column)) = file.source.position(range.start)
            {
                related.line = line;
                related.column = column;
            }
        }
    }
    let file = files.iter().find(|f| Some(f.id) == e.file);
    if let Some(file) = file {
        e.source = Some(file.path.clone());
        if let Some(range) = e.range
            && let Some((line, column)) = file.source.position(range.start)
        {
            e.line = line;
            e.column = column;
        }
        e.file = Some(file.id);
    }
    e
}

/// Resolve a relative, extension-explicit specifier within a virtual project root.
pub fn resolve_path(importer: &str, specifier: &str) -> Result<String, Diagnostic> {
    if !super::source::is_source_path(specifier) {
        return Err(error("MODULE_PATH", "imports must end in .wodget or .ifc"));
    }
    resolve_relative_path(importer, specifier)
}
/// Resolve an asset/license path using the same portable root rules as modules.
pub fn resolve_asset_path(importer: &str, specifier: &str) -> Result<String, Diagnostic> {
    let path = resolve_relative_path(importer, specifier)?;
    if !crate::artifacts::portable_path(&path) {
        return Err(error("ASSET_PATH", "unsupported asset path"));
    }
    Ok(path)
}
fn resolve_relative_path(importer: &str, specifier: &str) -> Result<String, Diagnostic> {
    if !(specifier.starts_with("./") || specifier.starts_with("../"))
        || specifier.len() > crate::limits::module_specifier_bytes()
        || !specifier
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
    {
        return Err(error(
            "MODULE_PATH",
            "references require a relative ./ or ../ portable path",
        ));
    }
    let mut parts: Vec<&str> = importer
        .rsplit_once('/')
        .map_or(vec![], |(dir, _)| dir.split('/').collect());
    for part in specifier.split('/') {
        match part {
            "." => (),
            ".." => {
                if parts.pop().is_none() {
                    return Err(error("MODULE_PATH", "import escapes project root"));
                }
            }
            "" => return Err(error("MODULE_PATH", "empty path segment")),
            _ => parts.push(part),
        }
    }
    if parts.len() > crate::limits::module_path_segments()
        || parts.iter().any(|p| {
            p.ends_with('.')
                || p.split('.').next().is_some_and(|n| {
                    let n = n.to_ascii_uppercase();
                    [
                        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6",
                        "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6",
                        "LPT7", "LPT8", "LPT9",
                    ]
                    .contains(&n.as_str())
                })
        })
    {
        return Err(error("MODULE_PATH", "unsupported path segment"));
    }
    Ok(parts.join("/"))
}
/// Parse dependency specifiers for the separately owned filesystem loader.
/// Package selection is checked during linking. A syntax-only inventory must
/// still see ordinary imports in an entry with a standard package prelude.
pub fn dependencies(source: &str) -> Result<Vec<String>, Diagnostic> {
    let unit = match parser::parse_unit(source) {
        Err(err) if err.code == "STD_MANIFEST" => {
            let mut entry = source.to_owned();
            super::stdlib::lower_entry(&mut entry)?;
            parser::parse_unit(&entry)?
        }
        result => result?,
    };
    Ok(unit.imports.into_iter().map(|i| i.path).collect())
}

/// Link supplied UTF-8 sources. Unreachable files are not read, parsed or emitted.
pub fn link(entry: &str, sources: &BTreeMap<String, String>) -> Result<LinkedProgram, Diagnostic> {
    link_with_declarations(entry, sources, |_| Ok(()))
}

/// Add toolchain declarations to the entry scope before resolving imports.
/// Imported modules retain their own independent lexical environments.
pub(crate) fn link_with_declarations(
    entry: &str,
    sources: &BTreeMap<String, String>,
    declare: impl FnOnce(&mut Program) -> Result<(), Diagnostic>,
) -> Result<LinkedProgram, Diagnostic> {
    let entry = resolve_path("", &format!("./{entry}"))?;
    let source = sources
        .get(&entry)
        .ok_or_else(|| at(error("MODULE_NOT_FOUND", "missing entry source"), &entry))?;
    if source.len() > crate::limits::source_file_bytes() {
        return Err(at(
            error("MODULE_LIMIT", "module source byte budget exceeded"),
            &entry,
        ));
    }
    let mut unit = parser::parse_unit(source).map_err(|e| at(e, &entry))?;
    declare(&mut unit.program).map_err(|e| at(e, &entry))?;
    unit.program
        .sources
        .insert(0, super::source::SourceFile::new(entry.clone(), source));
    // Preserve the established namespaces and exact lowering of standalone apps.
    if !unit.library
        && unit.imports.is_empty()
        && unit.program.assets.is_empty()
        && unit.program.fonts.is_empty()
    {
        let schema_version = if unit.program.assets.is_empty() && unit.program.fonts.is_empty() {
            2
        } else {
            3
        };
        return Ok(LinkedProgram {
            program: super::behaviors::lower(unit.program)?,
            manifest: Manifest {
                schema_version,
                entry: entry.clone(),
                files: vec![ModuleInfo {
                    id: 0,
                    source: super::source::SourceFile::new(entry.clone(), source),
                    path: entry,
                    line_count: source.lines().count().max(1) + 1,
                    imports: vec![],
                    bindings: Bindings::new(),
                    exports: Bindings::new(),
                }],
            },
        });
    }
    let mut linker = Linker {
        entry: entry.clone(),
        sources,
        units: BTreeMap::new(),
        exports: BTreeMap::new(),
        bindings: BTreeMap::new(),
        order: vec![],
        active: vec![],
        bytes: 0,
        origin_work: 0,
        attempted: BTreeSet::new(),
    };
    linker.visit(&entry, Some(unit)).map_err(|mut error| {
        // Until linking succeeds, locations are qualified by path. Give the
        // acquired failure snapshot its own deterministic, nonaliasing IDs.
        let ids: BTreeMap<_, _> = std::iter::once(&entry)
            .chain(linker.attempted.iter().filter(|path| *path != &entry))
            .enumerate()
            .map(|(id, path)| (path.as_str(), id))
            .collect();
        error.file = error
            .source
            .as_deref()
            .and_then(|path| ids.get(path).copied());
        for related in &mut error.related {
            related.file = related
                .source
                .as_deref()
                .and_then(|path| ids.get(path).copied());
        }
        error
    })?;
    let mut bases = BTreeMap::new();
    for (id, path) in std::iter::once(&entry)
        .chain(linker.units.keys().filter(|p| *p != &entry))
        .enumerate()
    {
        let count = sources[path].lines().count().max(1) + 1;
        bases.insert(path.clone(), (id, count));
    }
    for table in linker
        .bindings
        .values_mut()
        .chain(linker.exports.values_mut())
    {
        for symbol in table.values_mut() {
            for (origin, path) in symbol.origins.iter_mut().zip(&symbol.origin_paths) {
                let (id, _) = bases[path];
                origin.span.file = Some(id);
            }
        }
    }
    let mut entry_program = linker.units.remove(&entry).unwrap().program;
    rename::program(
        &mut entry_program,
        &linker.bindings[&entry],
        rename::SourceContext { file: 0 },
        false,
    )
    .map_err(|e| at(e, &entry))?;
    let mut files = vec![];
    let mut styles = vec![];
    let mut tokens = vec![];
    for path in &linker.order {
        let (id, line_count) = bases[path];
        let imports = dependencies(&sources[path])?
            .iter()
            .map(|s| resolve_path(path, s))
            .collect::<Result<Vec<_>, _>>()?;
        files.push(ModuleInfo {
            id,
            path: path.clone(),
            source: super::source::SourceFile::new(path.clone(), &sources[path]),
            line_count,
            imports,
            bindings: linker.bindings[path].clone(),
            exports: linker.exports[path].clone(),
        });
        if path == &entry {
            continue;
        }
        let mut unit = linker.units.remove(path).unwrap();
        rename::program(
            &mut unit.program,
            &linker.bindings[path],
            rename::SourceContext { file: id },
            true,
        )
        .map_err(|e| locate(at(e, path), &files))?;
        styles.append(&mut unit.program.styles);
        tokens.append(&mut unit.program.tokens);
        entry_program
            .components
            .append(&mut unit.program.components);
        entry_program.functions.append(&mut unit.program.functions);
        entry_program.queries.append(&mut unit.program.queries);
        entry_program.behaviors.append(&mut unit.program.behaviors);
        entry_program.local_type_span = entry_program
            .local_type_span
            .or(unit.program.local_type_span);
        entry_program.records.append(&mut unit.program.records);
        entry_program.scalars.append(&mut unit.program.scalars);
        entry_program
            .scalar_spans
            .append(&mut unit.program.scalar_spans);
        entry_program.unions.append(&mut unit.program.unions);
        entry_program.assets.append(&mut unit.program.assets);
        entry_program.fonts.append(&mut unit.program.fonts);
    }
    styles.append(&mut entry_program.styles);
    entry_program.styles = styles;
    tokens.append(&mut entry_program.tokens);
    entry_program.tokens = tokens;
    attach_sources(&mut entry_program, &files);
    let program = super::behaviors::lower(entry_program).map_err(|e| locate(e, &files))?;
    let schema_version = if program.assets.is_empty() && program.fonts.is_empty() {
        2
    } else {
        3
    };
    Ok(LinkedProgram {
        program,
        manifest: Manifest {
            schema_version,
            entry,
            files,
        },
    })
}
struct Linker<'a> {
    entry: String,
    sources: &'a BTreeMap<String, String>,
    units: BTreeMap<String, Unit>,
    exports: BTreeMap<String, Bindings>,
    bindings: BTreeMap<String, Bindings>,
    order: Vec<String>,
    active: Vec<String>,
    bytes: usize,
    origin_work: usize,
    attempted: BTreeSet<String>,
}
impl Linker<'_> {
    fn visit(&mut self, path: &str, entry_unit: Option<Unit>) -> Result<(), Diagnostic> {
        if self.exports.contains_key(path) {
            return Ok(());
        }
        if self.active.iter().any(|p| p == path) {
            return Err(at(
                error(
                    "MODULE_CYCLE",
                    format!("import cycle: {} -> {path}", self.active.join(" -> ")),
                ),
                path,
            ));
        }
        if self.active.len() >= crate::limits::module_depth()
            || self.units.len() + self.active.len() >= crate::limits::module_files()
        {
            return Err(at(
                error("MODULE_LIMIT", "module graph exceeds file/depth limit"),
                path,
            ));
        }
        let source = self.sources.get(path).ok_or_else(|| {
            at(
                error("MODULE_NOT_FOUND", format!("missing source {path}")),
                path,
            )
        })?;
        self.bytes += source.len();
        if self.bytes > crate::limits::source_total_bytes()
            || source.len() > crate::limits::source_file_bytes()
        {
            return Err(at(
                error("MODULE_LIMIT", "module source byte budget exceeded"),
                path,
            ));
        }
        self.attempted.insert(path.into());
        let unit = match entry_unit {
            Some(unit) => unit,
            None => parser::parse_unit(source).map_err(|e| at(e, path))?,
        };
        if unit.imports.len() > crate::limits::module_imports()
            || unit.exports.len() > crate::limits::module_exports()
            || unit
                .imports
                .iter()
                .any(|i| i.names.len() > crate::limits::module_import_names())
        {
            return Err(at(
                error("MODULE_LIMIT", "module declaration/import budget exceeded"),
                path,
            ));
        }
        if unit.library == (path == self.entry) {
            return Err(at(
                error(
                    "MODULE_KIND",
                    "entry must be an app; dependencies must be modules",
                ),
                path,
            ));
        }
        let mut bindings = Bindings::new();
        for (name, kind, span) in unit
            .program
            .components
            .iter()
            .map(|v| (&v.name, Kind::Component, v.span))
            .chain(
                unit.program
                    .assets
                    .iter()
                    .map(|v| (&v.name, Kind::Asset, v.span)),
            )
            .chain(
                unit.program
                    .fonts
                    .iter()
                    .map(|v| (&v.name, Kind::Font, v.span)),
            )
            .chain(
                unit.program
                    .functions
                    .iter()
                    .map(|v| (&v.name, Kind::Function, v.span)),
            )
            .chain(
                unit.program
                    .queries
                    .iter()
                    .map(|v| (&v.name, Kind::Query, v.span)),
            )
            .chain(
                unit.program
                    .behaviors
                    .iter()
                    .map(|v| (&v.name, Kind::Behavior, v.span)),
            )
            .chain(
                unit.program
                    .records
                    .iter()
                    .map(|v| (&v.name, Kind::Type, v.span)),
            )
            .chain(
                unit.program
                    .unions
                    .iter()
                    .map(|v| (&v.name, Kind::Type, v.span)),
            )
            .chain(
                unit.program
                    .scalars
                    .keys()
                    .map(|n| (n, Kind::Type, unit.program.scalar_spans[n])),
            )
        {
            valid_name(name, kind).map_err(|e| at(e.at_span(span), path))?;
            let symbol = Symbol {
                scalar: kind == Kind::Type && unit.program.scalars.contains_key(name),
                origins: vec![],
                origin_paths: vec![],
                kind,
                identity: if unit.library || matches!(kind, Kind::Asset | Kind::Font) {
                    format!("M${path}::{name}")
                } else {
                    name.clone()
                },
            };
            if bindings.insert(name.clone(), symbol).is_some() {
                return Err(at(
                    error("MODULE_BINDING", format!("duplicate declaration {name}")).at_span(span),
                    path,
                ));
            }
        }
        self.active.push(path.into());
        let mut exports = Bindings::new();
        for import in &unit.imports {
            let dependency =
                resolve_path(path, &import.path).map_err(|e| at(e.at_span(import.span), path))?;
            self.visit(&dependency, None).map_err(|mut error| {
                if error.range.is_none() {
                    error = error.at_span(import.span);
                    error.source = Some(path.into());
                } else {
                    error =
                        error.related_source_span("imported from here", import.span, Some(path));
                }
                error
            })?;
            for (original, alias, span) in &import.names {
                let mut symbol = self.exports[&dependency]
                    .get(original)
                    .ok_or_else(|| {
                        at(
                            error(
                                "MODULE_EXPORT",
                                format!("{dependency} does not export {original}"),
                            )
                            .at_span(*span),
                            path,
                        )
                    })?
                    .clone();
                valid_name(alias, symbol.kind).map_err(|e| at(e.at_span(*span), path))?;
                if symbol.origins.len() >= crate::limits::origin_chain() {
                    return Err(at(
                        error("SOURCE_LIMIT", "import alias origin limit exceeded").at_span(*span),
                        path,
                    ));
                }
                symbol.origins.push(super::source::Origin {
                    kind: super::source::OriginKind::ImportAlias,
                    span: *span,
                });
                symbol.origin_paths.push(path.into());
                self.origin_work += symbol.origins.len();
                if self.origin_work > crate::limits::module_origin_work() {
                    return Err(at(
                        error("SOURCE_LIMIT", "module origin budget exceeded").at_span(*span),
                        path,
                    ));
                }
                let table = if import.reexport {
                    &mut exports
                } else {
                    &mut bindings
                };
                if table.insert(alias.clone(), symbol).is_some() {
                    return Err(at(
                        error(
                            "MODULE_BINDING",
                            format!("duplicate imported/exported name {alias}"),
                        )
                        .at_span(*span),
                        path,
                    ));
                }
            }
        }
        for (local, public, span) in &unit.exports {
            let mut symbol = bindings
                .get(local)
                .ok_or_else(|| {
                    at(
                        error(
                            "MODULE_EXPORT",
                            format!("cannot export unknown name {local}"),
                        )
                        .at_span(*span),
                        path,
                    )
                })?
                .clone();
            valid_name(public, symbol.kind).map_err(|e| at(e.at_span(*span), path))?;
            if local != public {
                symbol.origins.push(super::source::Origin {
                    kind: super::source::OriginKind::ImportAlias,
                    span: *span,
                });
                symbol.origin_paths.push(path.into());
                self.origin_work += symbol.origins.len();
                if symbol.origins.len() > crate::limits::origin_chain()
                    || self.origin_work > crate::limits::module_origin_work()
                {
                    return Err(at(
                        error("SOURCE_LIMIT", "module origin budget exceeded").at_span(*span),
                        path,
                    ));
                }
            }
            if exports.insert(public.clone(), symbol).is_some() {
                return Err(at(
                    error("MODULE_EXPORT", format!("duplicate export {public}")).at_span(*span),
                    path,
                ));
            }
        }
        self.active.pop();
        self.order.push(path.into());
        self.bindings.insert(path.into(), bindings);
        self.exports.insert(path.into(), exports);
        self.units.insert(path.into(), unit);
        Ok(())
    }
}
pub(crate) fn reserved_name(name: &str) -> bool {
    matches!(
        name,
        "document"
            | "document_value"
            | "document_snapshot"
            | "doc_text"
            | "form"
            | "submission"
            | "issue"
            | "patch"
            | "outcome"
            | "match"
            | "if"
            | "true"
            | "false"
            | "null"
            | "list"
            | "option"
    ) || super::calls::lookup(name).is_some_and(|call| call.reserved_module())
}
fn valid_name(name: &str, kind: Kind) -> Result<(), Diagnostic> {
    if reserved_name(name)
        || crate::language::builtins::reserved(name)
        || (kind == Kind::Component && !name.starts_with(|c: char| c.is_ascii_uppercase()))
    {
        return Err(error(
            "MODULE_BINDING",
            format!("reserved or invalid declaration/import name {name}"),
        ));
    }
    Ok(())
}

/// Error-collecting multi-file linker. Collects parse, import, export, and
/// cycle diagnostics across all reachable modules in one pass and produces a
/// partial `LinkedProgram` whenever the entry module is recoverable.
pub fn link_recovering(
    entry: &str,
    sources: &BTreeMap<String, String>,
) -> (Option<LinkedProgram>, Vec<Diagnostic>) {
    if let Ok(linked) = link(entry, sources) {
        return (Some(linked), Vec::new());
    }
    let resolved_entry = match resolve_path("", &format!("./{entry}")) {
        Ok(path) => path,
        Err(err) => return (None, vec![err]),
    };
    if !sources.contains_key(&resolved_entry) {
        return (
            None,
            vec![at(
                error("MODULE_NOT_FOUND", "missing entry source"),
                &resolved_entry,
            )],
        );
    }

    struct RecoveringLinker<'a> {
        entry: String,
        sources: &'a BTreeMap<String, String>,
        units: BTreeMap<String, Unit>,
        exports: BTreeMap<String, Bindings>,
        bindings: BTreeMap<String, Bindings>,
        import_paths: BTreeMap<String, Vec<String>>,
        order: Vec<String>,
        active: Vec<String>,
        visited: BTreeSet<String>,
        bytes: usize,
        origin_work: usize,
        attempted: BTreeSet<String>,
        diagnostics: Vec<Diagnostic>,
    }

    impl RecoveringLinker<'_> {
        fn push_diag(&mut self, diagnostic: Diagnostic) {
            if self.diagnostics.len() >= parser::MAX_RECOVERY_DIAGNOSTICS {
                return;
            }
            if self.diagnostics.iter().any(|existing| {
                existing.code == diagnostic.code
                    && existing.message == diagnostic.message
                    && existing.source == diagnostic.source
                    && existing.line == diagnostic.line
                    && existing.column == diagnostic.column
                    && existing.range == diagnostic.range
            }) {
                return;
            }
            self.diagnostics.push(diagnostic);
        }

        fn visit(&mut self, path: &str, import_site: Option<(crate::ast::Span, &str)>) {
            if self.visited.contains(path) {
                return;
            }
            if self.active.iter().any(|p| p == path) {
                let mut diag = at(
                    error(
                        "MODULE_CYCLE",
                        format!("import cycle: {} -> {path}", self.active.join(" -> ")),
                    ),
                    path,
                );
                if let Some((span, importer)) = import_site {
                    diag = diag.at_span(span);
                    diag.source = Some(importer.into());
                }
                self.push_diag(diag);
                return;
            }
            if self.active.len() >= crate::limits::module_depth()
                || self.units.len() + self.active.len() >= crate::limits::module_files()
            {
                self.push_diag(at(
                    error("MODULE_LIMIT", "module graph exceeds file/depth limit"),
                    path,
                ));
                return;
            }
            let Some(source) = self.sources.get(path) else {
                let mut diag = at(
                    error("MODULE_NOT_FOUND", format!("missing source {path}")),
                    path,
                );
                if let Some((span, importer)) = import_site {
                    diag = diag.at_span(span);
                    diag.source = Some(importer.into());
                }
                self.push_diag(diag);
                return;
            };
            self.bytes = self.bytes.saturating_add(source.len());
            if self.bytes > crate::limits::source_total_bytes()
                || source.len() > crate::limits::source_file_bytes()
            {
                self.push_diag(at(
                    error("MODULE_LIMIT", "module source byte budget exceeded"),
                    path,
                ));
                return;
            }
            self.attempted.insert(path.into());
            let (unit_opt, parse_diags) = parser::parse_unit_recovering(source);
            for d in parse_diags {
                self.push_diag(at(d, path));
            }
            let Some(unit) = unit_opt else {
                self.visited.insert(path.into());
                self.exports.insert(path.into(), Bindings::new());
                self.bindings.insert(path.into(), Bindings::new());
                return;
            };
            if unit.imports.len() > crate::limits::module_imports()
                || unit.exports.len() > crate::limits::module_exports()
                || unit
                    .imports
                    .iter()
                    .any(|i| i.names.len() > crate::limits::module_import_names())
            {
                self.push_diag(at(
                    error("MODULE_LIMIT", "module declaration/import budget exceeded"),
                    path,
                ));
            }
            if unit.library == (path == self.entry) {
                self.push_diag(at(
                    error(
                        "MODULE_KIND",
                        "entry must be an app; dependencies must be modules",
                    ),
                    path,
                ));
            }
            let mut bindings = Bindings::new();
            for (name, kind, span) in unit
                .program
                .components
                .iter()
                .map(|v| (&v.name, Kind::Component, v.span))
                .chain(
                    unit.program
                        .assets
                        .iter()
                        .map(|v| (&v.name, Kind::Asset, v.span)),
                )
                .chain(
                    unit.program
                        .fonts
                        .iter()
                        .map(|v| (&v.name, Kind::Font, v.span)),
                )
                .chain(
                    unit.program
                        .functions
                        .iter()
                        .map(|v| (&v.name, Kind::Function, v.span)),
                )
                .chain(
                    unit.program
                        .queries
                        .iter()
                        .map(|v| (&v.name, Kind::Query, v.span)),
                )
                .chain(
                    unit.program
                        .behaviors
                        .iter()
                        .map(|v| (&v.name, Kind::Behavior, v.span)),
                )
                .chain(
                    unit.program
                        .records
                        .iter()
                        .map(|v| (&v.name, Kind::Type, v.span)),
                )
                .chain(
                    unit.program
                        .unions
                        .iter()
                        .map(|v| (&v.name, Kind::Type, v.span)),
                )
                .chain(
                    unit.program
                        .scalars
                        .keys()
                        .map(|n| (n, Kind::Type, unit.program.scalar_spans[n])),
                )
            {
                if let Err(e) = valid_name(name, kind) {
                    self.push_diag(at(e.at_span(span), path));
                }
                let symbol = Symbol {
                    scalar: kind == Kind::Type && unit.program.scalars.contains_key(name),
                    origins: vec![],
                    origin_paths: vec![],
                    kind,
                    identity: if unit.library || matches!(kind, Kind::Asset | Kind::Font) {
                        format!("M${path}::{name}")
                    } else {
                        name.clone()
                    },
                };
                if bindings.insert(name.clone(), symbol).is_some() {
                    self.push_diag(at(
                        error("MODULE_BINDING", format!("duplicate declaration {name}"))
                            .at_span(span),
                        path,
                    ));
                }
            }
            self.active.push(path.into());
            let mut exports = Bindings::new();
            let mut resolved_imports = Vec::new();
            for import in &unit.imports {
                let dependency = match resolve_path(path, &import.path) {
                    Ok(dep) => dep,
                    Err(e) => {
                        self.push_diag(at(e.at_span(import.span), path));
                        continue;
                    }
                };
                resolved_imports.push(dependency.clone());
                self.visit(&dependency, Some((import.span, path)));
                let Some(dep_exports) = self.exports.get(&dependency).cloned() else {
                    continue;
                };
                for (original, alias, span) in &import.names {
                    let Some(mut symbol) = dep_exports.get(original).cloned() else {
                        self.push_diag(at(
                            error(
                                "MODULE_EXPORT",
                                format!("{dependency} does not export {original}"),
                            )
                            .at_span(*span),
                            path,
                        ));
                        continue;
                    };
                    if let Err(e) = valid_name(alias, symbol.kind) {
                        self.push_diag(at(e.at_span(*span), path));
                    }
                    if symbol.origins.len() >= crate::limits::origin_chain() {
                        self.push_diag(at(
                            error("SOURCE_LIMIT", "import alias origin limit exceeded")
                                .at_span(*span),
                            path,
                        ));
                        continue;
                    }
                    symbol.origins.push(super::source::Origin {
                        kind: super::source::OriginKind::ImportAlias,
                        span: *span,
                    });
                    symbol.origin_paths.push(path.into());
                    self.origin_work += symbol.origins.len();
                    if self.origin_work > crate::limits::module_origin_work() {
                        self.push_diag(at(
                            error("SOURCE_LIMIT", "module origin budget exceeded").at_span(*span),
                            path,
                        ));
                        continue;
                    }
                    let table = if import.reexport {
                        &mut exports
                    } else {
                        &mut bindings
                    };
                    if table.insert(alias.clone(), symbol).is_some() {
                        self.push_diag(at(
                            error(
                                "MODULE_BINDING",
                                format!("duplicate imported/exported name {alias}"),
                            )
                            .at_span(*span),
                            path,
                        ));
                    }
                }
            }
            for (local, public, span) in &unit.exports {
                let Some(mut symbol) = bindings.get(local).cloned() else {
                    self.push_diag(at(
                        error(
                            "MODULE_EXPORT",
                            format!("cannot export unknown name {local}"),
                        )
                        .at_span(*span),
                        path,
                    ));
                    continue;
                };
                if let Err(e) = valid_name(public, symbol.kind) {
                    self.push_diag(at(e.at_span(*span), path));
                }
                if local != public {
                    symbol.origins.push(super::source::Origin {
                        kind: super::source::OriginKind::ImportAlias,
                        span: *span,
                    });
                    symbol.origin_paths.push(path.into());
                    self.origin_work += symbol.origins.len();
                }
                if exports.insert(public.clone(), symbol).is_some() {
                    self.push_diag(at(
                        error("MODULE_EXPORT", format!("duplicate export {public}")).at_span(*span),
                        path,
                    ));
                }
            }
            self.active.pop();
            self.visited.insert(path.into());
            self.order.push(path.into());
            self.import_paths.insert(path.into(), resolved_imports);
            self.bindings.insert(path.into(), bindings);
            self.exports.insert(path.into(), exports);
            self.units.insert(path.into(), unit);
        }
    }

    let mut linker = RecoveringLinker {
        entry: resolved_entry.clone(),
        sources,
        units: BTreeMap::new(),
        exports: BTreeMap::new(),
        bindings: BTreeMap::new(),
        import_paths: BTreeMap::new(),
        order: vec![],
        active: vec![],
        visited: BTreeSet::new(),
        bytes: 0,
        origin_work: 0,
        attempted: BTreeSet::new(),
        diagnostics: vec![],
    };
    linker.visit(&resolved_entry, None);

    let ids: BTreeMap<String, usize> = std::iter::once(&resolved_entry)
        .chain(
            linker
                .attempted
                .iter()
                .filter(|path| *path != &resolved_entry),
        )
        .enumerate()
        .map(|(id, path)| (path.clone(), id))
        .collect();

    let Some(entry_unit) = linker.units.remove(&resolved_entry) else {
        for diag in &mut linker.diagnostics {
            diag.file = diag.source.as_deref().and_then(|p| ids.get(p).copied());
            for related in &mut diag.related {
                related.file = related.source.as_deref().and_then(|p| ids.get(p).copied());
            }
        }
        return (None, linker.diagnostics);
    };

    let mut bases = BTreeMap::new();
    for (path, &id) in &ids {
        if let Some(src) = sources.get(path) {
            bases.insert(path.clone(), (id, src.lines().count().max(1) + 1));
        }
    }
    for table in linker
        .bindings
        .values_mut()
        .chain(linker.exports.values_mut())
    {
        for symbol in table.values_mut() {
            for (origin, path) in symbol.origins.iter_mut().zip(&symbol.origin_paths) {
                if let Some(&(id, _)) = bases.get(path) {
                    origin.span.file = Some(id);
                }
            }
        }
    }

    let mut entry_program = entry_unit.program;
    if let Some(entry_bindings) = linker.bindings.get(&resolved_entry)
        && (!entry_unit.imports.is_empty()
            || !entry_program.assets.is_empty()
            || !entry_program.fonts.is_empty())
        && let Err(e) = rename::program(
            &mut entry_program,
            entry_bindings,
            rename::SourceContext { file: 0 },
            false,
        )
    {
        linker.push_diag(at(e, &resolved_entry));
    }

    let order = std::mem::take(&mut linker.order);
    let mut files = Vec::new();
    let mut styles = Vec::new();
    for path in &order {
        let Some(&(id, line_count)) = bases.get(path) else {
            continue;
        };
        let imports = linker.import_paths.get(path).cloned().unwrap_or_default();
        files.push(ModuleInfo {
            id,
            path: path.clone(),
            source: super::source::SourceFile::new(path.clone(), &sources[path]),
            line_count,
            imports,
            bindings: linker.bindings.get(path).cloned().unwrap_or_default(),
            exports: linker.exports.get(path).cloned().unwrap_or_default(),
        });
        if path == &resolved_entry {
            continue;
        }
        let Some(mut unit) = linker.units.remove(path) else {
            continue;
        };
        if let Some(dep_bindings) = linker.bindings.get(path)
            && let Err(e) = rename::program(
                &mut unit.program,
                dep_bindings,
                rename::SourceContext { file: id },
                true,
            )
        {
            linker.push_diag(locate(at(e, path), &files));
        }
        styles.append(&mut unit.program.styles);
        entry_program
            .components
            .append(&mut unit.program.components);
        entry_program.functions.append(&mut unit.program.functions);
        entry_program.queries.append(&mut unit.program.queries);
        entry_program.behaviors.append(&mut unit.program.behaviors);
        entry_program.local_type_span = entry_program
            .local_type_span
            .or(unit.program.local_type_span);
        entry_program.records.append(&mut unit.program.records);
        entry_program.scalars.append(&mut unit.program.scalars);
        entry_program
            .scalar_spans
            .append(&mut unit.program.scalar_spans);
        entry_program.unions.append(&mut unit.program.unions);
        entry_program.assets.append(&mut unit.program.assets);
        entry_program.fonts.append(&mut unit.program.fonts);
    }
    styles.append(&mut entry_program.styles);
    entry_program.styles = styles;
    attach_sources(&mut entry_program, &files);

    let fallback = entry_program.clone();
    let program = match super::behaviors::lower(entry_program) {
        Ok(lowered) => lowered,
        Err(e) => {
            linker.push_diag(locate(e, &files));
            fallback
        }
    };
    let schema_version = if program.assets.is_empty() && program.fonts.is_empty() {
        2
    } else {
        3
    };
    let diagnostics: Vec<Diagnostic> = linker
        .diagnostics
        .into_iter()
        .map(|mut d| {
            d.file = d.source.as_deref().and_then(|p| ids.get(p).copied());
            for related in &mut d.related {
                related.file = related.source.as_deref().and_then(|p| ids.get(p).copied());
            }
            locate(d, &files)
        })
        .collect();
    (
        Some(LinkedProgram {
            program,
            manifest: Manifest {
                schema_version,
                entry: resolved_entry,
                files,
            },
        }),
        diagnostics,
    )
}
