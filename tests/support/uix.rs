use wodget::{
    artifacts::Artifacts,
    check::{self, Policy},
    parser,
    web::{self, profile::Profile},
};
pub fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
pub fn source(view: &str) -> String {
    format!(
        r#"app "Native semantics" {{ layout workspace; actor main {{
      state text:text=""; state enabled:bool=false; state amount:number=0.5; state count:number=0;
      action toggle(){{set enabled=!enabled;}} action invalid(){{set amount=2;}} action increment(){{set count=count+1;}}
      action toggled(value:bool){{set enabled=value;set count=count+1;}}
      state selected:option<text>=null;
      state choices:list<text>=[];
      action duplicate_choices(){{set choices=["a","a"];}}
      action duplicate_option(){{set text="one";}}
      action remove_option(){{set enabled=true;}}
      view {{ {view} }}
    }} }}"#
    )
}
pub fn compile(view: &str, profile: Profile) -> Result<Artifacts, wodget::Diagnostic> {
    let program = parser::parse(&source(view))?;
    let policy = policy();
    Ok(web::emit(&check::check_profile(
        &program, &policy, profile,
    )?))
}
