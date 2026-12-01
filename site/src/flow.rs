//! The front page's flow example: an intake form where an applicant types an
//! SSN. The policy lets the intake actor file it with the system of record and
//! post a status to a public lobby screen; the flow contract forbids the SSN
//! from reaching that public screen. Two edits to `announce()` try anyway.
//!
//! The command-line driver checks each edit with the real compiler while it
//! builds the site, and [`verify`] refuses to build if an outcome is not the
//! one the page describes. The page then shows the compiler's own output.
//! These functions are pure; running the compiler is left to `main.rs`.

/// The example directory.
pub const EXAMPLE_DIR: &str = "examples/pii-flow";
/// Files of [`EXAMPLE_DIR`] each check reads, relative to it.
pub const EXAMPLE_FILES: [&str; 3] = ["app.wodget", "policy.json", "flow.contract.json"];
/// The flow contract rule every edit must break.
pub const RULE: &str = "ssn_stays_off_the_lobby_screen";
/// The action every edit replaces, as written in the example.
const ANNOUNCE: &str = "action announce() {\n  invoke post_status(status);\n}";

/// One version of `announce()`. [`Edit::key`] is the tab key the site app uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// The program as written: only the status text is posted.
    Written,
    /// Puts the SSN into the posted status: a value dependency.
    Value,
    /// Posts a fixed sentence only when the SSN starts with 9, which marks an
    /// ITIN: a control dependency.
    Control,
}

pub const EDITS: [Edit; 3] = [Edit::Written, Edit::Value, Edit::Control];

impl Edit {
    pub fn key(self) -> &'static str {
        match self {
            Edit::Written => "written",
            Edit::Value => "value",
            Edit::Control => "control",
        }
    }

    /// The action as the page shows it, without indentation.
    pub fn action(self) -> &'static str {
        match self {
            Edit::Written => ANNOUNCE,
            Edit::Value => {
                "action announce() {\n  invoke post_status(\"Case received for \" + ssn);\n}"
            }
            Edit::Control => {
                "action announce() {\n  if (substring(ssn, 0, 1) == \"9\") {\n    invoke post_status(\"An ITIN case was received.\");\n  }\n}"
            }
        }
    }

    fn dependency(self) -> &'static str {
        match self {
            Edit::Written | Edit::Value => "value",
            Edit::Control => "control",
        }
    }

    /// The example source with this edit applied. Fails if the example no
    /// longer contains exactly one `announce()` as written.
    pub fn apply(self, source: &str) -> Result<String, String> {
        let source = source.replace("\r\n", "\n");
        let indent = |action: &str| {
            action
                .lines()
                .map(|line| format!("    {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let original = indent(ANNOUNCE);
        if source.matches(&original).count() != 1 {
            return Err(format!(
                "{EXAMPLE_DIR}/app.wodget no longer contains exactly one announce() as the front page shows it"
            ));
        }
        Ok(source.replace(&original, &indent(self.action())))
    }
}

/// What `check` printed for one edit: standard output when it succeeded,
/// standard error when it failed.
pub struct Run {
    pub ok: bool,
    pub output: String,
}

/// The compiler's output for each edit, checked against the flow contract.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outputs {
    pub written: String,
    pub value: String,
    pub control: String,
}

/// Accept the runs only if they say what the page says: the program as
/// written passes the contract's one rule; each edit breaks [`RULE`] through
/// the stated kind of dependency; and without the contract each edit is
/// admitted with no flow rule checked. `runs` holds, per edit in [`EDITS`]
/// order, the run with the contract and the run without it.
pub fn verify(runs: &[(Run, Run); 3]) -> Result<Outputs, String> {
    let fail = |edit: Edit, what: &str, run: &Run| {
        Err(format!(
            "the front page's {} edit {what}, but check printed:\n{}",
            edit.key(),
            run.output
        ))
    };
    for (edit, (with, without)) in EDITS.iter().zip(runs) {
        match edit {
            Edit::Written => {
                if !with.ok || !with.output.contains("checked (1 rules)") {
                    return fail(*edit, "should pass its one contract rule", with);
                }
            }
            Edit::Value | Edit::Control => {
                let dependency = format!("through a {} dependency", edit.dependency());
                if with.ok
                    || !with.output.contains("FLOW_CONTRACT_VIOLATION")
                    || !with.output.contains(RULE)
                    || !with.output.contains(&dependency)
                {
                    return fail(*edit, &format!("should violate {RULE} {dependency}"), with);
                }
                if !without.ok || !without.output.contains("not_requested (0 rules)") {
                    return fail(*edit, "should be admitted without the contract", without);
                }
            }
        }
    }
    let output = |index: usize| runs[index].0.output.trim().to_owned();
    Ok(Outputs {
        written: output(0),
        value: output(1),
        control: output(2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../");

    fn example(name: &str) -> String {
        std::fs::read_to_string(format!("{ROOT}{EXAMPLE_DIR}/{name}")).unwrap()
    }

    fn run(ok: bool, output: &str) -> Run {
        Run {
            ok,
            output: output.into(),
        }
    }

    #[test]
    fn edits_replace_only_announce() {
        let source = example("app.wodget").replace("\r\n", "\n");
        assert_eq!(Edit::Written.apply(&source).unwrap(), source);
        let value = Edit::Value.apply(&source).unwrap();
        assert!(value.contains(
            "    action announce() {\n      invoke post_status(\"Case received for \" + ssn);\n    }"
        ));
        assert!(value.contains("invoke store_ssn(ssn);"));
        let control = Edit::Control.apply(&source).unwrap();
        assert!(control.contains("      if (substring(ssn, 0, 1) == \"9\") {\n        invoke post_status(\"An ITIN case was received.\");\n      }"));
        assert_eq!(
            control.lines().count(),
            source.lines().count() + 2,
            "only announce() changes"
        );
        assert!(Edit::Value.apply("app \"x\" {\n}").is_err());
    }

    #[test]
    fn the_contract_names_the_rule_and_the_input_site() {
        let contract = example("flow.contract.json");
        assert!(contract.contains(&format!("\"id\": \"{RULE}\"")));
        assert!(contract.contains("\"input\": \"actor:intake/ssn\""));
        assert!(contract.contains("\"capability\": \"post_status\""));
    }

    #[test]
    fn the_site_app_shows_the_checked_edits() {
        let flow = crate::playground::FLOW;
        for edit in EDITS {
            let literal = serde_json::to_string(edit.action()).unwrap();
            assert!(
                flow.contains(&literal),
                "site/app/flow.wodget must show {} as {literal}",
                edit.key()
            );
            assert!(flow.contains(&format!("\"{}\"", edit.key())));
        }
    }

    #[test]
    fn verify_accepts_only_the_described_outcomes() {
        let passed = || run(true, "Admitted; flow contract x: checked (1 rules).");
        let unchecked = || run(true, "Admitted; flow contract y: not_requested (0 rules).");
        let violated = |kind: &str| {
            run(
                false,
                &format!(
                    "FLOW_CONTRACT_VIOLATION: rule {RULE}: ssn reaches lobby_status through a {kind} dependency"
                ),
            )
        };
        let good = || {
            [
                (passed(), unchecked()),
                (violated("value"), unchecked()),
                (violated("control"), unchecked()),
            ]
        };
        let outputs = verify(&good()).unwrap();
        assert!(outputs.written.contains("checked (1 rules)"));
        assert!(outputs.control.contains("control dependency"));

        let mut runs = good();
        runs[1].0 = passed();
        assert!(verify(&runs).unwrap_err().contains("value edit"));
        let mut runs = good();
        runs[2].0 = violated("value");
        assert!(verify(&runs).unwrap_err().contains("control dependency"));
        let mut runs = good();
        runs[1].1 = violated("value");
        assert!(verify(&runs).unwrap_err().contains("without the contract"));
        let mut runs = good();
        runs[0].0 = unchecked();
        assert!(verify(&runs).unwrap_err().contains("written edit"));
    }
}
