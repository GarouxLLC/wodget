#[path = "support/uix_scaling.rs"]
mod fixture;

#[test]
fn seven_key_types_across_four_controls_and_ten_actors_compile() {
    for (actors, types_per_actor) in [(1, 1), (1, 7), (10, 1)] {
        measure_workload(actors, types_per_actor);
    }
}

#[test]
fn larger_application_control_workloads_compile() {
    for (actors, types_per_actor) in [(1, 25), (10, 3)] {
        measure_workload(actors, types_per_actor);
    }
}

fn measure_workload(actors: usize, types_per_actor: usize) {
    let (sources, _) = fixture::workload(actors, types_per_actor);
    let linked = wodget::language::modules::link("examples/scaling/app.ifc", &sources).unwrap();
    let stats = wodget::language::schema_policy::inspect(&linked.program).unwrap();
    eprintln!(
        "specialization {}",
        serde_json::to_string(&stats.specialization).unwrap()
    );
    let start = std::time::Instant::now();
    let output = fixture::compile(actors, types_per_actor, false).unwrap();
    let elapsed = start.elapsed();
    let ir = serde_json::from_str(&output.files["ir.json"]).unwrap();
    eprintln!(
        "workload actors={actors} types_per_actor={types_per_actor} elapsed={:?} app_bytes={} output_metadata_entries={} origin_entries={}",
        elapsed,
        output.files["app.js"].len(),
        output_metadata(&ir),
        origin_entries(&ir)
    );
}

fn origin_entries(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Object(fields) => {
            fields
                .get("origins")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len)
                + fields.values().map(origin_entries).sum::<usize>()
        }
        serde_json::Value::Array(items) => items.iter().map(origin_entries).sum(),
        _ => 0,
    }
}

fn output_metadata(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Object(fields) => {
            let count = fields
                .get("Emit")
                .and_then(|value| value["argument"]["dependencies"].as_object())
                .map_or(0, |deps| {
                    deps.values()
                        .map(|dep| 1 + dep["via"].as_array().map_or(0, Vec::len))
                        .sum::<usize>()
                });
            count + fields.values().map(output_metadata).sum::<usize>()
        }
        serde_json::Value::Array(items) => items.iter().map(output_metadata).sum(),
        _ => 0,
    }
}

#[test]
fn ordinary_controls_and_fifty_unused_generic_helpers_compile() {
    let (mut sources, policy) = fixture::workload(1, 1);
    let helpers = (0..50)
        .map(|index| format!("fn helper{index}<T:Key>(value:T)->T=value;\n"))
        .collect::<String>();
    let source = sources.get_mut("examples/scaling/app.ifc").unwrap();
    *source = source.replace("layout workspace;", &format!("layout workspace;{helpers}"));
    let linked = wodget::language::modules::link("examples/scaling/app.ifc", &sources).unwrap();
    linked
        .check_profile(&policy, wodget::web::profile::Profile::Uix1)
        .unwrap();
}

#[test]
fn observation_capacity_workloads_use_admitted_values_and_explicit_authority() {
    for (bindings, strings, width) in [(8, 500, 320), (9, 500, 320), (1, 500, 320)] {
        fixture::compile_observers(bindings, strings, width).unwrap();
    }
}
