use wodget::{check, parser, web::profile::Profile};

#[test]
fn actor_declaration_limit_has_real_app_headroom_and_rejects_overflow() {
    let source = format!(
        "app \"actors\" {{layout workspace;{}}}",
        (0..check::MAX_ACTORS)
            .map(|i| {
                if i >= 1023 {
                    // MAX_SLOTS caps visual surfaces at 1023; actors beyond 1023 are headless.
                    format!("headless actor a{i} {{}}")
                } else {
                    format!("actor a{i} {{view{{<p>Local</p>}}}}")
                }
            })
            .collect::<String>()
    );
    let mut program = parser::parse(&source).unwrap();
    let mut policy: check::Policy = serde_json::from_value(
        serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{}}),
    )
    .unwrap();
    for i in 0..check::MAX_ACTORS {
        policy.actors.insert(
            format!("a{i}"),
            serde_json::from_value(serde_json::json!({"reads":[],"uses":[]})).unwrap(),
        );
    }
    for profile in [Profile::Legacy, Profile::Uix1] {
        check::check_profile(&program, &policy, profile).unwrap();
    }
    let mut extra = program.actors[0].clone();
    extra.name = "overflow".into();
    program.actors.push(extra);
    for profile in [Profile::Legacy, Profile::Uix1] {
        assert_eq!(
            check::check_profile(&program, &policy, profile)
                .err()
                .unwrap()
                .code,
            "ACTORS"
        );
    }
    program.actors.clear();
    assert_eq!(
        check::check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "ACTORS"
    );
}
