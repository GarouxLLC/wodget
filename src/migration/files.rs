//! Filesystem shell for the label migration. It loads no module, compiles
//! nothing and writes no file but the ones named on the command line.
use super::{Outcome, Report};
use crate::format_files::{read, replace, writable};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    error::Error,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const COMMAND: &str = "migrate-labels";
const USAGE: &str = "Usage: wodget migrate-labels FILE... | migrate-labels --check FILE... | migrate-labels --write FILE...\n  A FILE ending in .json is a policy; any other FILE is a source.\n  Without an option the report is printed and no file is changed.\n  --check also fails when a file would be rewritten.\n  --write rewrites the files in place.";

/// A policy is one document and may be larger than one source file.
pub const MAX_POLICY_BYTES: usize = crate::limits::DEFAULT.migration_policy_bytes;
/// The most bytes one batch reads, the formatter's batch bound. Every file
/// is held in memory, with its rewrite, until the batch is decided.
pub const MAX_BATCH_BYTES: usize = crate::limits::DEFAULT.migration_batch_bytes;

/// The refusal of a global option, `--root` or `--target-profile`, given
/// with this command. The migration reads only the files it is named, as
/// they are written, and selects no target.
pub fn global_option_refused() -> String {
    format!(
        "{COMMAND} takes no --root or --target-profile option: it reads only the files it is named, as written\n{USAGE}"
    )
}

#[derive(Serialize)]
struct FileReport {
    path: String,
    /// `source` or `policy`.
    kind: &'static str,
    /// Whether the migration rewrites the file.
    changed: bool,
    #[serde(flatten)]
    report: Report,
}

#[derive(Serialize)]
struct BatchReport {
    schema_version: u32,
    command: &'static str,
    /// `report`, `check` or `write`.
    mode: &'static str,
    files: Vec<FileReport>,
}

/// One file `--write` replaces.
struct Rewrite {
    path: PathBuf,
    original: String,
    migrated: String,
    limit: usize,
}

pub fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let mut mode = None;
    let mut paths = Vec::new();
    let mut options = true;
    for arg in args {
        match arg.as_str() {
            "--" if options => options = false,
            "--check" | "--write" if options => {
                if mode.replace(arg.as_str()).is_some() {
                    return Err(USAGE.into());
                }
            }
            value if options && value.starts_with('-') => return Err(USAGE.into()),
            value => paths.push(PathBuf::from(value)),
        }
    }
    if paths.is_empty() || paths.len() > crate::limits::module_files() {
        return Err(USAGE.into());
    }
    // Every file is read and migrated before any file is touched: one input
    // that cannot be migrated leaves the whole batch as it was.
    let mut reports = Vec::new();
    let mut rewrites = Vec::new();
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    for path in paths {
        let canonical = fs::canonicalize(&path).map_err(|error| named(&path, error))?;
        if !seen.insert(canonical) {
            continue;
        }
        let policy = is_policy(&path);
        let limit = if policy {
            crate::limits::migration_policy_bytes()
        } else {
            crate::limits::source_file_bytes()
        };
        let original = read(&path, limit).map_err(|error| named(&path, error))?;
        bytes += original.len();
        if bytes > crate::limits::migration_batch_bytes() {
            return Err(format!(
                "{}: {COMMAND} batch exceeds 4 MiB; nothing was rewritten",
                path.display()
            )
            .into());
        }
        let Outcome { text, report } = if policy {
            super::policy(&original)
        } else {
            super::source(&original)
        }
        .map_err(|mut error| {
            error.source = Some(path.display().to_string());
            error
        })?;
        let changed = original != text;
        reports.push(FileReport {
            path: path.display().to_string(),
            kind: if policy { "policy" } else { "source" },
            changed,
            report,
        });
        if changed {
            rewrites.push(Rewrite {
                path,
                original,
                migrated: text,
                limit,
            });
        }
    }
    let write = mode == Some("--write");
    if write {
        for rewrite in &rewrites {
            writable(&rewrite.path, COMMAND).map_err(|error| named(&rewrite.path, error))?;
        }
    }
    // The report is the only record of what the labels said: which
    // declarations were private and which gates are gone. It is printed
    // before the first file is replaced, so no failure of a replacement can
    // leave a rewritten file without it.
    let report = BatchReport {
        schema_version: 1,
        command: COMMAND,
        mode: match mode {
            Some("--write") => "write",
            Some(_) => "check",
            None => "report",
        },
        files: reports,
    };
    {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, &report)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }
    if write {
        replace_all(&rewrites, &mut |path, from, to, limit| {
            replace(path, from, to, COMMAND, limit)
        })?;
    }
    if mode == Some("--check") && !rewrites.is_empty() {
        return Err(format!(
            "label migration check failed: {} file(s) carry the removed label system; run `wodget {COMMAND} --write`; no files changed",
            rewrites.len()
        )
        .into());
    }
    Ok(())
}

/// Replaces the content of one file: see [`replace_all`].
type Replace<'a> = dyn FnMut(&Path, &str, &str, usize) -> Result<(), Box<dyn Error>> + 'a;

/// Replace every file, or leave every file as it was. `replace` is given a
/// path, the content the file holds, the content to give it and its size
/// limit.
///
/// When a replacement fails, the files replaced before it are given their
/// original content back, last first. The error names the file that failed
/// and says whether every file is as it was; a file that could not be put
/// back is named, because it stays rewritten.
fn replace_all(rewrites: &[Rewrite], replace: &mut Replace<'_>) -> Result<(), String> {
    for (done, rewrite) in rewrites.iter().enumerate() {
        let Err(error) = replace(
            &rewrite.path,
            &rewrite.original,
            &rewrite.migrated,
            rewrite.limit,
        ) else {
            continue;
        };
        let failed = named(&rewrite.path, error);
        let kept: Vec<String> = rewrites[..done]
            .iter()
            .rev()
            .filter_map(|earlier| {
                replace(
                    &earlier.path,
                    &earlier.migrated,
                    &earlier.original,
                    earlier.limit,
                )
                .err()
                .map(|error| named(&earlier.path, error).to_string())
            })
            .collect();
        return Err(if kept.is_empty() {
            format!(
                "{failed}; {COMMAND} --write rewrote no file: the {done} file(s) replaced before this one were restored"
            )
        } else {
            format!(
                "{failed}; {COMMAND} --write stopped part-way: {} file(s) replaced before this one could not be restored and stay rewritten ({}); every other file is as it was. The report above describes the files that stay rewritten",
                kept.len(),
                kept.join("; ")
            )
        });
    }
    Ok(())
}

/// An error of reading or writing `path` that names the path.
fn named(path: &Path, error: impl Into<Box<dyn Error>>) -> Box<dyn Error> {
    let error = error.into();
    let shown = path.display().to_string();
    if error.to_string().contains(&shown) {
        error
    } else {
        format!("{shown}: {error}").into()
    }
}

fn is_policy(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

#[cfg(test)]
mod tests {
    use super::{Rewrite, named, replace_all};
    use std::{
        collections::BTreeMap,
        error::Error,
        path::{Path, PathBuf},
    };

    fn rewrites(names: &[&str]) -> Vec<Rewrite> {
        names
            .iter()
            .map(|name| Rewrite {
                path: PathBuf::from(name),
                original: format!("{name} labeled"),
                migrated: format!("{name} migrated"),
                limit: 64,
            })
            .collect()
    }

    /// Files held in memory, with a replacement that fails for the listed
    /// (path, new content) pairs and otherwise behaves as the real one: it
    /// replaces a file only while the file holds the expected content.
    fn run(names: &[&str], failing: &[(&str, &str)]) -> (Result<(), String>, Vec<String>) {
        let rewrites = rewrites(names);
        let mut files: BTreeMap<PathBuf, String> = rewrites
            .iter()
            .map(|rewrite| (rewrite.path.clone(), rewrite.original.clone()))
            .collect();
        let result = replace_all(&rewrites, &mut |path: &Path,
                                                  from: &str,
                                                  to: &str,
                                                  _|
         -> Result<(), Box<dyn Error>> {
            if failing
                .iter()
                .any(|(name, content)| Path::new(name) == path && *content == to)
            {
                return Err("synthetic write failure".into());
            }
            let held = files.get_mut(path).ok_or("no such file")?;
            if held != from {
                return Err("changed underneath".into());
            }
            *held = to.to_owned();
            Ok(())
        });
        (result, files.into_values().collect())
    }

    #[test]
    fn every_file_is_replaced_when_no_replacement_fails() {
        let (result, files) = run(&["a.ifc", "b.ifc", "c.json"], &[]);
        assert_eq!(result, Ok(()));
        assert_eq!(
            files,
            ["a.ifc migrated", "b.ifc migrated", "c.json migrated"]
        );
    }

    #[test]
    fn a_failed_replacement_restores_the_files_replaced_before_it() {
        for (failing, replaced) in [("a.ifc", 0), ("b.ifc", 1), ("c.json", 2)] {
            let content = format!("{failing} migrated");
            let (result, files) = run(&["a.ifc", "b.ifc", "c.json"], &[(failing, &content)]);
            assert_eq!(
                result,
                Err(format!(
                    "{failing}: synthetic write failure; migrate-labels --write rewrote no file: the {replaced} file(s) replaced before this one were restored"
                ))
            );
            assert_eq!(files, ["a.ifc labeled", "b.ifc labeled", "c.json labeled"]);
        }
    }

    #[test]
    fn a_file_that_cannot_be_restored_is_named_as_still_rewritten() {
        let (result, files) = run(
            &["a.ifc", "b.ifc", "c.json"],
            &[("c.json", "c.json migrated"), ("a.ifc", "a.ifc labeled")],
        );
        assert_eq!(
            result,
            Err("c.json: synthetic write failure; migrate-labels --write stopped part-way: 1 file(s) replaced before this one could not be restored and stay rewritten (a.ifc: synthetic write failure); every other file is as it was. The report above describes the files that stay rewritten".to_owned())
        );
        assert_eq!(files, ["a.ifc migrated", "b.ifc labeled", "c.json labeled"]);
    }

    #[test]
    fn an_error_names_its_file_once() {
        let path = Path::new("dir/app.ifc");
        assert_eq!(
            named(path, "access denied").to_string(),
            format!("{}: access denied", path.display())
        );
        let already = format!("{}: file exceeds 4 KiB", path.display());
        assert_eq!(named(path, already.clone()).to_string(), already);
    }
}
