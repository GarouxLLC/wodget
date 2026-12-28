//! Synthetic corpus runner. Both feature selections call the ordinary compiler;
//! only the evidence selection records/replays its actual checked graph.
use crate::digest;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::Instant,
};
use wodget::{
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, analysis::Limits},
    modules, web,
};
type Error = Box<dyn std::error::Error>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Corpus {
    schema: u32,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    entry: String,
    sources: BTreeMap<String, String>,
    policy: Policy,
    contract: Value,
    profile: web::profile::Profile,
    expected: BTreeMap<String, String>,
}
pub fn run(input: &Path, output: &Path) -> Result<(), Error> {
    if !fs::symlink_metadata(input)?.is_file() {
        return Err("corpus must be an ordinary file".into());
    }
    let bytes = fs::read(input)?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("corpus byte limit".into());
    }
    let corpus: Corpus = serde_json::from_slice(&bytes)?;
    if corpus.schema != 1 || corpus.cases.is_empty() || corpus.cases.len() > 1024 {
        return Err("invalid or empty corpus".into());
    }
    let mut names = BTreeSet::new();
    for case in &corpus.cases {
        if case.id.is_empty()
            || case.id.len() > 128
            || !case
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !names.insert(&case.id)
        {
            return Err("invalid or duplicate case ID".into());
        }
    }
    if output.exists() {
        return Err("evidence output must be new".into());
    }
    fs::create_dir_all(output)?;
    let executable = digest(&fs::read(std::env::current_exe()?)?);
    let mut results = Vec::new();
    for case in &corpus.cases {
        let started = Instant::now();
        let linked = modules::link(&case.entry, &case.sources)?;
        let raw = serde_json::to_string(&case.contract)?;
        let contract = Contract::from_boundary(Some(&raw))?;
        let options = ContractOptions {
            contract: &contract,
            limits: Limits::default(),
        };
        #[cfg(feature = "evidence")]
        let capture = wodget::flow_contract::evidence::Capture::new(executable.clone());
        #[cfg(feature = "evidence")]
        let result = check::check_profile_with_evidence(
            &linked.program,
            &case.policy,
            case.profile,
            options,
            &capture,
        );
        #[cfg(not(feature = "evidence"))]
        let result = check::check_profile_with_contract(
            &linked.program,
            &case.policy,
            case.profile,
            options,
        );
        let (report, diagnostic, bundle) = match &result {
            Ok(checked) => (
                checked.flow_contract(),
                None,
                Some(web::emit(checked).manifest()?),
            ),
            Err(failed) => (
                failed
                    .report
                    .as_deref()
                    .ok_or_else(|| format!("{}: {}", case.id, failed.diagnostic))?,
                Some(failed.diagnostic.to_string()),
                None,
            ),
        };
        let actual: BTreeMap<_, _> = report
            .rules
            .iter()
            .map(|r| (r.id.clone(), r.status.name().to_owned()))
            .collect();
        if actual != case.expected {
            return Err(format!("{}: unexpected rule outcomes {actual:?}", case.id).into());
        }
        let rules:Vec<_>=report.rules.iter().map(|r|json!({"id":r.id,"from":r.from,"to":r.to,"status":r.status.name(),"dependency":r.dependency.map(|d|d.name())})).collect();
        let w = report.work;
        let parity = json!({"id":case.id,"rules":rules,"status":report.status.map(|s|s.name()),"diagnostic":diagnostic,"bundle":bundle,
            "work":{"graph_nodes":w.graph_nodes,"graph_edges":w.graph_edges,"propagations":w.propagations,"slice_nodes":w.slice_nodes,"visited_nodes":w.visited_nodes,"facts":w.facts,"applications":w.applications}});
        let parity_bytes = serde_json::to_vec(&parity)?;
        fs::write(
            output.join(format!("{}.result.json", case.id)),
            &parity_bytes,
        )?;
        #[cfg(feature = "evidence")]
        let evidence = {
            use wodget::flow_contract::evidence::{
                ExpectedProgramInputs, encode, replay_with_expected_inputs,
            };
            let record = capture.snapshot()?;
            let bytes = encode(&record)?;
            let expected = ExpectedProgramInputs::from_program(
                executable.clone(),
                &linked.program,
                &case.policy,
                case.profile,
                options,
            )?;
            let checked = replay_with_expected_inputs(&bytes, &expected)?;
            if !checked.metadata_bound
                || checked.capability_rules.len() != case.expected.len()
                || checked.certificates == 0
            {
                return Err(
                    format!("{}: missing complete capability graph evidence", case.id).into(),
                );
            }
            let filename = format!("{}.evidence.json", case.id);
            fs::write(output.join(&filename), &bytes)?;
            Some(
                json!({"file":filename,"sha256":digest(&bytes),"bytes":bytes.len(),"replay":checked,"theorems":["FG-01","FG-02","FG-03","FG-04","FG-05"]}),
            )
        };
        #[cfg(not(feature = "evidence"))]
        let evidence: Option<Value> = None;
        results.push(json!({"id":case.id,"parity_sha256":digest(&parity_bytes),"elapsed_ms":started.elapsed().as_millis(),"evidence":evidence}));
    }
    if fs::read(input)? != bytes {
        return Err("corpus changed during run".into());
    }
    let report = json!({"schema":1,"status":"application_evidence_only","corpus_sha256":digest(&bytes),"executable_sha256":executable,
        "evidence_enabled":cfg!(feature="evidence"),"results":results,
        "limitations":["Must be joined to matching universal verification/build identity before formal acceptance","Compiler lowering, resolution, serialization and JavaScript remain unproved","Synthetic capability endpoint corpus only"]});
    fs::write(
        output.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!(
        "{} compiler cases completed; evidence={}",
        corpus.cases.len(),
        cfg!(feature = "evidence")
    );
    Ok(())
}
