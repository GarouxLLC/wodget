//! FG-06 transfer-law tests and FG-07 byte-table / budget tests.
mod common;
use common::*;
use flow_kernel_checked::{
    budget::admits,
    certificate::{check, Check},
    interning::check_byte_table_injective,
    model::*,
    transfer::{compact, compatible, push_step, step, transfer},
};

fn same_result(a: &Option<Fact>, b: &Option<Fact>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same(a, b),
        _ => false,
    }
}

fn steps_alphabet() -> Vec<Step> {
    vec![
        Step::Select(Segment::Field(0)),
        Step::Select(Segment::Variant(0)),
        Step::Select(Segment::Each),
        Step::Wrap(Segment::Field(1)),
        Step::Wrap(Segment::Each),
        Step::Flatten,
        Step::Whole,
        Step::Control,
    ]
}

fn facts() -> Vec<Fact> {
    let mut out = vec![];
    for path in [
        vec![],
        vec![Segment::Field(0)],
        vec![Segment::Field(1)],
        vec![Segment::Variant(0), Segment::Each],
        vec![Segment::Each; 13],
    ] {
        for control in [false, true] {
            out.push(fact(3, path.clone(), control));
        }
    }
    out
}

/// Every step list of length <= 3 over the alphabet, applied to every fact.
#[test]
fn compact_and_push_step_preserve_transfer_exhaustively() {
    let alphabet = steps_alphabet();
    let mut lists: Vec<Vec<Step>> = vec![vec![]];
    let mut frontier: Vec<Vec<Step>> = vec![vec![]];
    for _ in 0..3 {
        frontier = frontier
            .iter()
            .flat_map(|list| {
                alphabet.iter().map(move |s| {
                    let mut longer = list.clone();
                    longer.push(*s);
                    longer
                })
            })
            .collect();
        lists.extend(frontier.iter().cloned());
    }
    assert_eq!(lists.len(), 1 + 8 + 64 + 512);
    for list in &lists {
        let compacted = compact(list);
        assert!(compacted.len() <= list.len());
        for f in facts() {
            assert!(same_result(
                &transfer(copy(&f), list),
                &transfer(copy(&f), &compacted)
            ));
            for s in &alphabet {
                let mut built = compacted.clone();
                push_step(&mut built, *s);
                let mut appended = list.clone();
                appended.push(*s);
                assert!(same_result(
                    &transfer(copy(&f), &built),
                    &transfer(copy(&f), &appended)
                ));
            }
        }
    }
}

#[test]
fn compact_removes_redundant_steps() {
    let wrap = Step::Wrap(Segment::Field(1));
    assert_eq!(
        compact(&vec![wrap, wrap, Step::Flatten]),
        vec![Step::Flatten]
    );
    assert_eq!(
        compact(&vec![Step::Flatten, Step::Control]),
        vec![Step::Control]
    );
    assert_eq!(
        compact(&vec![
            Step::Control,
            Step::Whole,
            Step::Select(Segment::Each),
            Step::Flatten
        ]),
        vec![Step::Control]
    );
    // A step that can fail is never dropped or overwritten.
    assert_eq!(
        compact(&vec![Step::Whole, Step::Control]),
        vec![Step::Whole, Step::Control]
    );
    assert_eq!(
        compact(&vec![Step::Select(Segment::Each), Step::Flatten]),
        vec![Step::Select(Segment::Each), Step::Flatten]
    );
    assert_eq!(
        compact(&vec![Step::Control, wrap]),
        vec![Step::Control, wrap]
    );
}

#[test]
fn control_is_sticky_and_composition_holds() {
    let alphabet = steps_alphabet();
    for a in &alphabet {
        for b in &alphabet {
            for f in facts() {
                let list = vec![*a, Step::Control, *b];
                if let Some(out) = transfer(copy(&f), &list) {
                    assert!(out.control);
                }
                if f.control {
                    if let Some(out) = step(copy(&f), *a) {
                        assert!(out.control);
                    }
                }
                let joined = transfer(copy(&f), &vec![*a, *b]);
                let split = transfer(copy(&f), &vec![*a]).and_then(|g| transfer(g, &vec![*b]));
                assert!(same_result(&joined, &split));
            }
        }
    }
}

#[test]
fn twelve_segment_wrap_widening_keeps_compatibility() {
    let probes = [
        vec![],
        vec![Segment::Field(1)],
        vec![Segment::Field(2)],
        vec![Segment::Field(1), Segment::Each],
        vec![Segment::Field(1), Segment::Variant(4)],
    ];
    for len in 0..16 {
        let base: Vec<Segment> = (0..len)
            .map(|i| {
                if i % 2 == 0 {
                    Segment::Each
                } else {
                    Segment::Variant(4)
                }
            })
            .collect();
        let widened = step(fact(0, base.clone(), false), Step::Wrap(Segment::Field(1)))
            .unwrap()
            .path;
        assert!(widened.len() <= 12);
        let mut unwidened = vec![Segment::Field(1)];
        unwidened.extend(base);
        for probe in &probes {
            if compatible(&unwidened, probe) {
                assert!(compatible(&widened, probe));
            }
        }
    }
}

fn bytes(names: &[&str]) -> Vec<Vec<u8>> {
    names.iter().map(|n| n.as_bytes().to_vec()).collect()
}

fn sorted_order(table: &[Vec<u8>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..table.len()).collect();
    order.sort_by(|a, b| table[*a].cmp(&table[*b]));
    order
}

#[test]
fn byte_table_check_accepts_only_injective_certified_tables() {
    let table = bytes(&[
        "",
        "same",
        "😀",
        "x\u{301}",
        "x",
        "a.b",
        "\"} unsafe {",
        "some",
    ]);
    let order = sorted_order(&table);
    assert_eq!(
        check_byte_table_injective(&table, &order, 10_000),
        Check::Accepted
    );
    assert_eq!(
        check_byte_table_injective(&vec![], &vec![], 0),
        Check::Accepted
    );
    // Duplicate byte sequences alias one name under two identifiers.
    let duplicate = bytes(&["a", "b", "a"]);
    assert_eq!(
        check_byte_table_injective(&duplicate, &sorted_order(&duplicate), 10_000),
        Check::Rejected
    );
    // Unsorted, out-of-range, repeated (incomplete) and wrong-length orders.
    let small = bytes(&["a", "b", "c"]);
    for bad in [
        vec![1, 0, 2],
        vec![0, 1, 3],
        vec![0, 1, 1],
        vec![0, 1],
        vec![0, 1, 2, 2],
    ] {
        assert_eq!(
            check_byte_table_injective(&small, &bad, 10_000),
            Check::Rejected,
            "{bad:?}"
        );
    }
    // Over-budget tables are exhausted, never accepted.
    assert_eq!(
        check_byte_table_injective(&table, &order, 3),
        Check::Exhausted
    );
    assert_eq!(
        check_byte_table_injective(&small, &vec![0, 1, 2], 4),
        Check::Exhausted
    );
}

#[test]
fn budget_admission_bounds_work_and_exhaustion_never_accepts() {
    let graph = Graph {
        nodes: 2,
        edges: vec![edge(0, 1, vec![Step::Wrap(Segment::Each), Step::Flatten])],
    };
    let seeds = vec![seed(0, vec![Segment::Field(1)])];
    let slice = vec![true, true];
    let cert = solve(&graph, &seeds, &slice);
    let roots = vec![1];
    let mut least = None;
    for limit in 0..400 {
        let admitted = admits(&graph, &roots, &seeds, &slice, &cert, limit);
        let result = check(&graph, &roots, &seeds, &slice, &cert, limit);
        assert_eq!(admitted, result != Check::Exhausted);
        if admitted {
            assert_eq!(result, Check::Accepted);
            least.get_or_insert(limit);
        } else {
            assert!(least.is_none(), "admission is monotone in the limit");
        }
    }
    // header 2+1+1+2+2+1+1+1, seed path 1, facts (1+1)+(1+0), edge 2 steps
    // plus one application of width 12: 1 + 24 + 24 + 2.
    assert_eq!(least, Some(11 + 1 + 3 + 2 + 51));
}
