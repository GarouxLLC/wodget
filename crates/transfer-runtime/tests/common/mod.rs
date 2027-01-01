use transfer_core::*;
use transfer_runtime::*;
use wodget::{language::transfer, parser};
pub const ALL: [Path; 5] = [
    Path::WebSes,
    Path::WebStatic,
    Path::Shared,
    Path::Immediate,
    Path::Staged,
];
pub const UPLOAD: &str = include_str!("../../../../docs/t1-upload.wodget.txt");
pub const LOCAL: &str = include_str!("../../../../docs/t1-local.wodget.txt");
pub fn fixture(src: &str) -> (wodget::ast::Program, &'static str, String, String) {
    let (policy, plan) = if src.contains("choose_notes") {
        let local: serde_json::Value =
            serde_json::from_str(include_str!("../../../../docs/t1-local.example.json")).unwrap();
        (
            include_str!("../../../../docs/t1-local.policy.json"),
            serde_json::json!({"schema_version":3,"local":local,"network":{}}).to_string(),
        )
    } else {
        (
            include_str!("../../../../docs/t1-upload.policy.json"),
            include_str!("../../../../docs/t1-upload.plan.json").into(),
        )
    };
    let source = parser::parse(src).unwrap();
    let approval =
        serde_json::to_string(&transfer::requirements(&source, policy, &plan).unwrap()).unwrap();
    (source, policy, plan, approval)
}
pub fn package(path: Path, module: Digest, src: &str) -> (Pins, Vec<u8>) {
    let (source, policy, plan, approval) = fixture(src);
    Deployment {
        path,
        module,
        actor: 0,
        slots: vec!["main".into()],
    }
    .reviewed_image(&source, policy, &plan, &approval)
    .unwrap()
}
pub fn aliases() -> String {
    LOCAL.replace("\r\n","\n").replace("state rows:", "state prior:list<Row>=[]; state rows:").replace("set rows=items;","set prior=rows;set rows=items;")
 .replace("action discard()",r#"action previous() concurrency drop lifetime actor {
 match(find(prior,row=>true)){None=>{set message="None";} Some(row)=>{
 await settled result=read_note(row.file);
 match(result){Returned(body)=>{set note=body;} Failed(problem)=>{set message="Stale";} Cancelled=>{set message="Cancel";} Unknown(receipt)=>{set message="Unknown";}}
 }}
 }
 action discard()"#)
 .replace("match(find(rows,row=>true)){\n        None=>{set message=\"Choose a note\";}\n        Some(row)=>{\n          set before_release=rows;", "match(find(prior,row=>true)){\n        None=>{set message=\"Choose a note\";}\n        Some(row)=>{\n          set before_release=prior;")
 .replace("set rows=filter(rows,r=>r.selection_id!=row.selection_id);","set prior=[];")
 .replace("Read first</button>",r#"Read first</button><button type="button" on:click={previous()}>Previous</button>"#)
}

pub fn oversize() -> String {
    UPLOAD
        .replace("set message=\"Ready\";", "set message=item.name;")
        .replace(
            "<p role=\"status\">{message}</p>",
            &"<p>{message}</p>".repeat(1030),
        )
}
