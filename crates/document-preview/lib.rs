//! Small, independently versioned host decision module. One instance per actor in a mount.
//! The shell supplies opaque node numbers and copies out only authorized routes.
use std::cell::RefCell;
#[derive(Default)]
struct Broker {
    input: Vec<u8>,
    route: String,
    owner: u32,
    generation: u32,
    live: bool,
}
impl Broker {
    fn prepare(&mut self, node: u32) -> u32 {
        if node == 0 || (self.owner != 0 && self.owner != node) {
            return 0;
        }
        let Ok(input) = std::str::from_utf8(&self.input) else {
            return 0;
        };
        let Some((id, rev)) = input.split_once('/') else {
            return 0;
        };
        if ![id, rev].iter().all(|s| {
            (1..=128).contains(&s.len())
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        }) {
            return 0;
        }
        let route = format!("/v1/documents/{id}/revisions/{rev}/preview.pdf");
        if self.live && self.route == route {
            return self.generation;
        }
        if self.generation >= 64 {
            return 0;
        }
        self.route = route;
        self.owner = node;
        self.live = false;
        self.generation += 1;
        self.generation
    }
    fn accept(&mut self, node: u32, ticket: u32) -> bool {
        if node == 0 || node != self.owner || ticket != self.generation || self.live {
            return false;
        }
        self.live = true;
        true
    }
    fn release(&mut self, node: u32, ticket: u32) {
        if self.owner == node && ticket == self.generation {
            self.owner = 0;
            self.live = false;
            self.route.clear();
        }
    }
}
thread_local! { static STATE: RefCell<Broker> = RefCell::default(); }
#[unsafe(no_mangle)]
pub extern "C" fn version() -> u32 {
    1
}
#[unsafe(no_mangle)]
pub extern "C" fn begin() {
    STATE.with_borrow_mut(|s| s.input.clear())
}
#[unsafe(no_mangle)]
pub extern "C" fn push(byte: u32) {
    STATE.with_borrow_mut(|s| {
        if s.input.len() < 258 {
            s.input.push(u8::try_from(byte).unwrap_or(0))
        }
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn prepare(node: u32) -> u32 {
    STATE.with_borrow_mut(|s| s.prepare(node))
}
#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn accept(node: u32, ticket: u32) -> u32 {
    STATE.with_borrow_mut(|s| {
        if s.accept(node, ticket) {
            s.route.len() as u32
        } else {
            0
        }
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn address() -> *const u8 {
    STATE.with_borrow(|s| s.route.as_ptr())
}
#[unsafe(no_mangle)]
pub extern "C" fn release(node: u32, ticket: u32) {
    STATE.with_borrow_mut(|s| s.release(node, ticket))
}
#[test]
fn ownership_and_rollback() {
    let mut b = Broker::default();
    for bad in [
        "a/b/c",
        "../x",
        "x/",
        "a/b?",
        "a%2F/b",
        "a/b#",
        "a/é",
        &format!("a/{}", "x".repeat(129)),
    ] {
        b.input = bad.as_bytes().to_vec();
        assert_eq!(b.prepare(1), 0);
    }
    b.input = b"doc/R2".to_vec();
    let t = b.prepare(1);
    assert_ne!(t, 0);
    assert_eq!(b.prepare(2), 0);
    b.release(1, t);
    assert!(!b.accept(1, t));
    let next = b.prepare(2);
    assert!(b.accept(2, next));
    assert_eq!(b.prepare(2), next);
    assert!(!b.accept(2, next));
    b.release(1, t);
    assert!(b.live);
    assert_eq!(b.route, "/v1/documents/doc/revisions/R2/preview.pdf");
    for i in 3..=64 {
        b.input = format!("d/{i}").into_bytes();
        assert_eq!(b.prepare(2), i);
        assert!(b.accept(2, i));
    }
    b.release(2, 64);
    assert_eq!(b.prepare(3), 0);
}
#[test]
fn actors_have_disjoint_owners_and_quotas() {
    let mut left = Broker::default();
    let mut right = Broker::default();
    for version in 1..=64 {
        left.input = format!("marsh/R{version}").into_bytes();
        assert_eq!(left.prepare(1), version);
        assert!(left.accept(1, version));
    }
    left.release(1, 64);
    assert_eq!(left.prepare(2), 0);
    right.input = b"marsh/R1".to_vec();
    assert_eq!(right.prepare(1), 1);
    assert!(right.accept(1, 1));
    left.release(1, 1);
    assert!(right.live);
    assert_eq!(right.prepare(2), 0);
}
