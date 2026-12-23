//! Dispatch-only stable release driver. Uses the runner's GitHub CLI.
use std::{env, process::Command};

type Result<T> = std::result::Result<T, String>;

fn version(text: &str) -> Result<String> {
    let s = text.strip_prefix('v').unwrap_or(text);
    if s.len() > 99
        || s.split('.').count() != 3
        || !s.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|c| c.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'))
        })
    {
        return Err("Expected a stable version such as v1.2.3".into());
    }
    Ok(format!("v{s}"))
}

fn api(path: &str, query: &str, fields: &[&str]) -> Result<String> {
    let mut cmd = Command::new("gh");
    cmd.args([
        "api",
        &format!("repos/{}/{path}", env::var("GITHUB_REPOSITORY").unwrap()),
        "--jq",
        query,
    ]);
    for field in fields {
        cmd.args(["--raw-field", field]);
    }
    if path == "releases" {
        cmd.args(["-F", "generate_release_notes=true"]);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    let error = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        if fields.is_empty()
            && (path.starts_with("git/ref/tags/") || path.starts_with("releases/tags/"))
            && error.contains("(HTTP 404)")
        {
            return Ok(String::new());
        }
        return Err(format!("{path} failed: {error}"));
    }
    let value = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    if value.trim().is_empty() {
        return Err(format!("Missing response from {path}"));
    }
    Ok(value.trim().to_string())
}

struct Run<'a> {
    tag: &'a str,
    commit: &'a str,
    id: &'a str,
    product: &'a str,
}

impl Run<'_> {
    fn release(
        &self,
        publish: bool,
        mut call: impl FnMut(&str, &str, &[&str]) -> Result<String>,
    ) -> Result<String> {
        let Self {
            tag,
            commit,
            id,
            product,
        } = *self;
        let title = format!("{product} {tag}");
        let message = format!("{title} (Release {product} run {id} at {commit})");
        let path = format!("git/ref/tags/{tag}");
        let lookup = ".object | .type + \":\" + .sha";
        let inspect =
            r#"[.tag, .object.type, .object.sha, (.message | rtrimstr("\n"))] | join(":")"#;
        let expected = format!("{tag}:commit:{commit}:{message}");
        if !call(&format!("releases/tags/{tag}"), ".tag_name", &[])?.is_empty() {
            return Err(format!("{tag} already has a release"));
        }
        let existing = call(&path, lookup, &[])?;
        let object = if existing.is_empty() {
            if call("git/ref/heads/main", ".object.sha", &[])? != commit {
                return Err("main advanced. Review main and start a new run".into());
            }
            if !publish {
                return Ok(format!("Available: {title} at {commit}"));
            }
            let sha = call(
                "git/tags",
                ".sha",
                &[
                    &format!("tag={tag}"),
                    &format!("object={commit}"),
                    "type=commit",
                    &format!("message={message}"),
                ],
            )?;
            call(
                "git/refs",
                ".ref",
                &[&format!("ref=refs/tags/{tag}"), &format!("sha={sha}")],
            )?;
            format!("tag:{sha}")
        } else {
            let status = call(
                &format!("compare/{commit}...main?per_page=1"),
                ".status",
                &[],
            )?;
            if status != "identical" && status != "ahead" {
                return Err("Original commit is no longer on main".into());
            }
            existing
        };
        let sha = object
            .strip_prefix("tag:")
            .ok_or("Existing lightweight tag")?;
        if call(&format!("git/tags/{sha}"), inspect, &[])? != expected {
            return Err(format!("{tag} is not the annotated tag from this run"));
        }
        if !publish {
            return Ok(format!("Resume {title} at {commit}"));
        }
        if call(&path, lookup, &[])? != object {
            return Err("Tag changed before publication".into());
        }
        call(
            "releases",
            ".html_url",
            &[
                &format!("tag_name={tag}"),
                &format!("target_commitish={commit}"),
                &format!("name={title}"),
            ],
        )
    }
}

fn main() -> Result<()> {
    let read = |name| env::var(name).map_err(|_| format!("Missing {name}"));
    if read("GITHUB_REF")? != "refs/heads/main" || read("GITHUB_EVENT_NAME")? != "workflow_dispatch"
    {
        return Err("Dispatch from main only".into());
    }
    let publish = match env::args().nth(1).as_deref() {
        Some("check") => false,
        Some("publish") if read("DRY_RUN")? == "false" => true,
        _ => return Err("Invalid release mode".into()),
    };
    let run = Run {
        tag: &version(&read("VERSION")?)?,
        commit: &read("GITHUB_SHA")?,
        id: &read("GITHUB_RUN_ID")?,
        product: "Wodget",
    };
    let result = run.release(publish, api)?;
    println!("{result}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_only() {
        for v in [
            "",
            "vv1.0.0",
            "1.0",
            "v0.1.0-alpha.1",
            "1.2.3+dev",
            "1.2.3\n",
            "01.2.3",
            "1..2",
            "../1.2.3",
        ] {
            assert!(version(v).is_err());
        }
        for v in ["1.2.3", "v1.2.3"] {
            assert_eq!(version(v).unwrap(), "v1.2.3");
        }
    }

    fn run() -> Run<'static> {
        Run {
            tag: "v1.0.0",
            commit: "abc",
            id: "7",
            product: "Test",
        }
    }

    #[test]
    fn read_only_preflight_and_rejections() {
        for (release, reference, head, ok) in [
            ("", "", "abc", true),
            ("", "", "other", false),
            ("v1.0.0", "", "abc", false),
            ("", "commit:abc", "abc", false),
            ("", "tag:manual", "abc", false),
        ] {
            let result = run().release(false, |path, _, fields| {
                assert!(fields.is_empty());
                Ok(match path {
                    "releases/tags/v1.0.0" => release,
                    "git/ref/tags/v1.0.0" => reference,
                    "git/ref/heads/main" => head,
                    "git/tags/manual" => "other run",
                    _ => "identical",
                }
                .into())
            });
            assert_eq!(result.is_ok(), ok);
        }
    }

    #[test]
    fn retry_after_publication_failure_never_retags() {
        let mut tagged = false;
        let mut writes = vec![];
        let mut message = String::new();
        for retry in [false, true] {
            let result = run().release(true, |path, _, fields| {
                if !fields.is_empty() {
                    writes.push(path.to_owned());
                }
                Ok(match path {
                    "releases/tags/v1.0.0" => "",
                    "git/ref/tags/v1.0.0" if !tagged => "",
                    "git/ref/tags/v1.0.0" => "tag:obj",
                    "git/ref/heads/main" => "abc",
                    "git/tags" => {
                        message = fields[3].strip_prefix("message=").unwrap().to_owned();
                        "obj"
                    }
                    "git/refs" => {
                        tagged = true;
                        "refs/tags/v1.0.0"
                    }
                    "git/tags/obj" => return Ok(format!("v1.0.0:commit:abc:{message}")),
                    "compare/abc...main?per_page=1" => "ahead",
                    "releases" if !retry => return Err("network".into()),
                    "releases" => "published",
                    _ => panic!("{path}"),
                }
                .into())
            });
            assert_eq!(result.is_ok(), retry);
        }
        assert_eq!(writes, ["git/tags", "git/refs", "releases", "releases"]);
    }
}
