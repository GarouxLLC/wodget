use flow_kernel_checked::{certificate::check_slice, model::*, transfer::*};

fn fact(path: Vec<Segment>) -> Fact {
    Fact {
        seed: 7,
        path,
        control: false,
    }
}

#[test]
fn fields_shapes_control_and_order_have_distinct_semantics() {
    let a = Segment::Field(1);
    let b = Segment::Field(2);
    assert!(step(fact(vec![a]), Step::Select(b)).is_none());
    let mismatch = step(fact(vec![a]), Step::Select(Segment::Each)).unwrap();
    assert!(mismatch.path.is_empty());
    assert_eq!(mismatch.seed, 7);
    assert!(step(fact(vec![a]), Step::Whole).is_none());
    assert!(step(fact(vec![]), Step::Whole).is_some());
    let control = transfer(fact(vec![a]), &vec![Step::Control, Step::Wrap(b)]).unwrap();
    assert!(control.control);
    assert_eq!(control.path, vec![b]);
    assert!(transfer(fact(vec![a]), &vec![Step::Select(b), Step::Control]).is_none());
    assert!(transfer(fact(vec![a]), &vec![Step::Control, Step::Select(b)]).is_some());
    assert!(compatible(&vec![a], &vec![a, b]));
    assert!(!compatible(&vec![a], &vec![b]));
    assert!(compatible(&vec![a], &vec![Segment::Each]));
}

#[test]
fn widening_keeps_the_outermost_twelve_segments() {
    for length in [0, 11, 12, 13, 64] {
        let original: Vec<_> = (0..length).map(Segment::Field).collect();
        let result = step(fact(original.clone()), Step::Wrap(Segment::Each)).unwrap();
        let mut expected = vec![Segment::Each];
        expected.extend(original);
        expected.truncate(12);
        assert_eq!(result.path, expected);
    }
}

#[test]
fn slice_validation_covers_cycles_and_rejects_invalid_unverified_inputs() {
    let graph = Graph {
        nodes: 3,
        edges: vec![
            Edge {
                from: 0,
                to: 1,
                steps: vec![],
            },
            Edge {
                from: 1,
                to: 0,
                steps: vec![],
            },
        ],
    };
    assert!(check_slice(&graph, &vec![1], &vec![true, true, false]));
    assert!(!check_slice(&graph, &vec![1], &vec![false, true, false]));
    assert!(!check_slice(&graph, &vec![3], &vec![true, true, true]));
    assert!(!check_slice(&graph, &vec![], &vec![]));
    let malformed = Graph {
        nodes: 1,
        edges: vec![Edge {
            from: usize::MAX,
            to: 0,
            steps: vec![],
        }],
    };
    assert!(!check_slice(&malformed, &vec![0], &vec![true]));
    assert!(check_slice(
        &Graph {
            nodes: 0,
            edges: vec![]
        },
        &vec![],
        &vec![]
    ));
}
