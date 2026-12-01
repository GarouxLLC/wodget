use std::{fs, path::Path, process::Command};
use wodget::language::formatter::format;

#[test]
fn standard_layout_and_checkable_fixed_point() {
    let source = "app \"Example\"{actor main{state n:number=0;action add(){set n=n+1;}view{<button on:click={add()}>{n}</button>}}}";
    let expected = "app \"Example\" {\n  actor main {\n    state n: number = 0;\n    action add() {\n      set n = n + 1;\n    }\n    view {\n      <button on:click={add()}>{n}</button>\n    }\n  }\n}\n";
    assert_eq!(format(source).unwrap(), expected);
    assert_eq!(format(expected).unwrap(), expected);
}

#[test]
fn preserves_comments_unicode_literals_css_and_meaningful_template_whitespace() {
    let source = r#"// A module; imports need not exist to format.
module{import{Card as Panel}from "./missing.ifc";
// Before CSS
style{/* colors */ .x:hover{color:red; font-family:"Georgia";} @media (min-width: 2px){.x{width:calc(2px + 1px);}}}
export component Hello{prop name:option<text>="😀";// A trailing comment
view{<p title="a &quot; b"> Hello <span>{value_or(name,"world")}</span> !</p><pre>  literal
  text  </pre><p><b>A</b> <i>B</i></p>}}
}"#;
    let output = format(source).unwrap();
    for exact in [
        "// A trailing comment",
        "/* colors */",
        "\"😀\"",
        "title=\"a &quot; b\"",
        " Hello ",
        "</span> !",
        "<pre>  literal\n  text  </pre>",
        "</b> <i>",
        "font-family: \"Georgia\";",
        "width: calc(2px + 1px);",
    ] {
        assert!(output.contains(exact), "missing {exact:?}: {output}");
    }
    assert_eq!(format(&output).unwrap(), output);
}

#[test]
fn formats_every_example_app_and_library_idempotently() {
    fn visit(path: &Path, count: &mut usize) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, count);
            } else if path
                .extension()
                .is_some_and(|e| e == "ifc" || e == "wodget")
            {
                let source = fs::read_to_string(&path).unwrap();
                let formatted =
                    format(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert_eq!(format(&formatted).unwrap(), formatted, "{}", path.display());
                *count += 1;
            }
        }
    }
    let mut count = 0;
    visit(Path::new("examples"), &mut count);
    assert!(count > 30);
}

#[test]
fn rejects_invalid_and_oversized_sources() {
    assert!(format("app \"Broken\" {").is_err());
    assert!(format(&" ".repeat(512 * 1024 + 1)).is_err());
    assert!(format("module { view {<p></div>} }").is_err());
}

#[test]
fn comment_only_bodies_still_have_structural_indentation() {
    let output = format("module { // comment only\n}").unwrap();
    assert_eq!(output, "module {\n  // comment only\n}\n");
    assert_eq!(format(&output).unwrap(), output);
}

#[test]
fn expression_comments_and_lexically_ambiguous_operators_survive() {
    let source = "app \"Comments\"{actor main{state x:number=-1;state yes:bool=true;derive n:option<number>=-2;derive less:bool=x < -1;view{<p>{!yes // keep this comment\n}</p><p>{x - -1}</p><p>{value_or(n,-1)}</p>}}}";
    let formatted = format(source).unwrap();
    assert!(formatted.contains("option<number> = -2"));
    assert!(formatted.contains("x - -1"));
    assert!(formatted.contains("// keep this comment\n}"));
    assert_eq!(format(&formatted).unwrap(), formatted);
}

#[test]
fn comparison_identifiers_are_not_mistaken_for_type_syntax() {
    let source = "app \"Operators\"{union Choice{Yes;No;}fn identity(x:option<number>)->option<number>=x;actor main{state list:number=1;derive selected:Choice=Choice::Yes();derive x:bool=list < 2 >= false;view{<p>{list < 2}</p>}}}";
    let output = format(source).unwrap();
    assert!(output.contains("list < 2 >= false"));
    assert!(output.contains("-> option<number> = x"));
    assert!(output.contains("Choice::Yes()"));
    assert_eq!(format(&output).unwrap(), output);
}

#[test]
fn explicit_generic_calls_format_tightly_in_bodies_and_template_fragments() {
    let source = r#"app "Calls"{fn keep<T:Value>(value:T)->T=value;actor main{derive values:list<list<number>>=keep :: < list < list < number > > > ([[1]]);view{<p title={text(length(keep :: < list < list < number > > > (values)))}>{length(keep :: < list < list < number > > > (values))}</p>{#each keep :: < list < list < number > > > (values) as value key length(value)}<p>{length(value)}</p>{/each}}}}"#;
    let output = format(source).unwrap();
    assert_eq!(output.matches("keep::<list<list<number>>>(").count(), 4);
    assert_eq!(format(&output).unwrap(), output);
}

#[test]
fn crlf_trivia_normalizes_without_rewriting_literal_text_or_attributes() {
    let source = "module {\r\nexport component C {view {\r\n<p title=\"first\r\nsecond\">a\r\nb</p>\r\n}}\r\n}\r\n";
    let output = format(source).unwrap();
    assert!(output.starts_with("module {\n"));
    assert!(output.contains("title=\"first\r\nsecond\">a\r\nb</p>"));
    assert_eq!(format(&output).unwrap(), output);
}

#[test]
fn cli_checks_prints_writes_and_validates_batches_before_writing() {
    let root = std::env::current_dir()
        .unwrap()
        .join("test-output")
        .join(format!("formatter-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let file = root.join("sample.ifc");
    let bad = root.join("bad.ifc");
    let source = "module{export component Empty{view{<p>😀</p>}}}";
    fs::write(&file, source).unwrap();
    fs::write(&bad, "module {").unwrap();
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wodget"))
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap()
    };
    let check = cli(&["fmt", "--check", "sample.ifc"]);
    assert!(!check.status.success());
    assert!(String::from_utf8_lossy(&check.stderr).contains("FORMAT"));
    assert_eq!(fs::read_to_string(&file).unwrap(), source);
    let stdout = cli(&["fmt", "sample.ifc"]);
    assert!(stdout.status.success());
    assert_eq!(
        String::from_utf8(stdout.stdout).unwrap(),
        format(source).unwrap()
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), source);
    assert!(
        !cli(&["fmt", "--write", "sample.ifc", "bad.ifc"])
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), source);
    assert!(
        cli(&["fmt", "--write", "sample.ifc", "./sample.ifc"])
            .status
            .success()
    );
    assert!(cli(&["fmt", "--check", "sample.ifc"]).status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), format(source).unwrap());
    assert!(
        !cli(&["fmt", "--write", "--check", "sample.ifc"])
            .status
            .success()
    );
    assert!(!cli(&["fmt"]).status.success());
    assert!(!cli(&["fmt", "sample.ifc", "bad.ifc"]).status.success());
    fs::write(root.join("-dash.ifc"), source).unwrap();
    assert!(cli(&["fmt", "--write", "--", "-dash.ifc"]).status.success());
    assert!(
        !cli(&["--root", ".", "fmt", "--check", "-dash.ifc"])
            .status
            .success()
    );
    assert!(
        cli(&["--root", ".", "fmt", "--check", "--", "-dash.ifc"])
            .status
            .success()
    );
    fs::write(&bad, source).unwrap();
    fs::write(&file, source).unwrap();
    let multi = cli(&["fmt", "--check", "sample.ifc", "bad.ifc"]);
    assert!(!multi.status.success());
    let stderr = String::from_utf8_lossy(&multi.stderr);
    assert!(stderr.contains("sample.ifc:1: FORMAT") && stderr.contains("bad.ifc:1: FORMAT"));
    assert!(
        fs::read_dir(&root).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp"))
    );
}
