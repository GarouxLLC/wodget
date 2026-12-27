//! FM-07: Host Credential Header Policy & Value-Oblivious Non-Leakage.
//!
//! Same-source verified credential policy and injection validator matching
//! `wodget-ssr/src/host.rs` byte-for-byte. Proves exact set equality between
//! declared and supplied headers, conflict freedom against existing headers,
//! overflow-safe request byte accounting, and value-oblivious non-leakage:
//! acceptance and error codes never depend on secret credential byte contents.
#![allow(clippy::ptr_arg, clippy::manual_range_contains)]

use crate::neutral_response::bytes_eq;
use vstd::prelude::*;

verus! {

pub const MAX_CRED_HEADER_NAME_BYTES: usize = 128;

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum CredError {
    OriginMismatch,
    NonCanonicalTransport,
    InvalidPlanDigest,
    InvalidHeaderName,
    DuplicateHeader,
    UndeclaredHeader,
    HeaderConflict,
    InvalidHeaderValue,
    HeaderBudgetExceeded,
    MissingRequired,
    RequestBudgetExceeded,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct DeclaredCredHeader {
    pub name: Vec<u8>,
    pub max_bytes: usize,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct SuppliedCredHeader {
    pub name: Vec<u8>,
    pub value: Vec<u8>,
}

pub open spec fn rfc7230_lower_tchar_spec(b: u8) -> bool {
    (b'a' <= b && b <= b'z')
        || (b'0' <= b && b <= b'9')
        || b == b'!'
        || b == b'#'
        || b == b'$'
        || b == b'%'
        || b == b'&'
        || b == b'\''
        || b == b'*'
        || b == b'+'
        || b == b'-'
        || b == b'.'
        || b == b'^'
        || b == b'_'
        || b == b'`'
        || b == b'|'
        || b == b'~'
}

fn is_rfc7230_lower_tchar(b: u8) -> (ok: bool)
    ensures
        ok == rfc7230_lower_tchar_spec(b),
{
    (b'a' <= b && b <= b'z')
        || (b'0' <= b && b <= b'9')
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

pub open spec fn rfc7230_lower_header_name_spec(name: Seq<u8>) -> bool {
    name.len() > 0
        && name.len() <= MAX_CRED_HEADER_NAME_BYTES
        && forall|i: int| 0 <= i < name.len() ==> rfc7230_lower_tchar_spec(#[trigger] name[i])
}

pub fn is_rfc7230_lower_header_name(name: &Vec<u8>) -> (ok: bool)
    ensures
        ok == rfc7230_lower_header_name_spec(name@),
{
    if name.is_empty() || name.len() > MAX_CRED_HEADER_NAME_BYTES {
        return false;
    }
    let mut i: usize = 0;
    while i < name.len()
        invariant
            i <= name.len(),
            name.len() > 0 && name.len() <= MAX_CRED_HEADER_NAME_BYTES,
            forall|j: int| 0 <= j < i ==> rfc7230_lower_tchar_spec(#[trigger] name@[j]),
        decreases name.len() - i,
    {
        if !is_rfc7230_lower_tchar(name[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// Strict printable ASCII `0x20..=0x7E`, matching
/// `crates/wodget-ssr/src/host.rs::is_valid_credential_header_value`.
pub open spec fn printable_ascii_spec(val: Seq<u8>) -> bool {
    forall|i: int| 0 <= i < val.len() ==> (0x20u8 <= #[trigger] val[i] && val[i] <= 0x7Eu8)
}

pub fn is_printable_ascii_value(val: &Vec<u8>) -> (ok: bool)
    ensures
        ok == printable_ascii_spec(val@),
{
    let mut i: usize = 0;
    while i < val.len()
        invariant
            i <= val.len(),
            forall|j: int| 0 <= j < i ==> (0x20u8 <= #[trigger] val@[j] && val@[j] <= 0x7Eu8),
        decreases val.len() - i,
    {
        let b = val[i];
        if b < 0x20u8 || b > 0x7Eu8 {
            return false;
        }
        i += 1;
    }
    true
}

pub open spec fn hex_lower_char_spec(b: u8) -> bool {
    (b'0' <= b && b <= b'9') || (b'a' <= b && b <= b'f')
}

pub open spec fn hex64_lower_spec(digest: Seq<u8>) -> bool {
    digest.len() == 64
        && forall|i: int| 0 <= i < digest.len() ==> hex_lower_char_spec(#[trigger] digest[i])
}

pub fn is_hex64_lower(digest: &Vec<u8>) -> (ok: bool)
    ensures
        ok == hex64_lower_spec(digest@),
{
    if digest.len() != 64 {
        return false;
    }
    let mut i: usize = 0;
    while i < digest.len()
        invariant
            i <= digest.len(),
            digest.len() == 64,
            forall|j: int| 0 <= j < i ==> hex_lower_char_spec(#[trigger] digest@[j]),
        decreases digest.len() - i,
    {
        let b = digest[i];
        if !((b'0' <= b && b <= b'9') || (b'a' <= b && b <= b'f')) {
            return false;
        }
        i += 1;
    }
    true
}

pub open spec fn ascii_to_lower_spec(b: u8) -> u8 {
    if b'A' <= b && b <= b'Z' {
        (b + 32) as u8
    } else {
        b
    }
}

fn ascii_to_lower(b: u8) -> (out: u8)
    ensures
        out == ascii_to_lower_spec(b),
{
    if b'A' <= b && b <= b'Z' {
        b + 32
    } else {
        b
    }
}

pub open spec fn ascii_eq_ignore_case_spec(a: Seq<u8>, b: Seq<u8>) -> bool {
    a.len() == b.len()
        && forall|i: int|
            0 <= i < a.len() ==> ascii_to_lower_spec(#[trigger] a[i]) == ascii_to_lower_spec(b[i])
}

fn ascii_eq_ignore_case(a: &Vec<u8>, b: &Vec<u8>) -> (eq: bool)
    ensures
        eq == ascii_eq_ignore_case_spec(a@, b@),
{
    if a.len() != b.len() {
        return false;
    }
    let mut i: usize = 0;
    while i < a.len()
        invariant
            a.len() == b.len(),
            i <= a.len(),
            forall|j: int|
                0 <= j < i ==> ascii_to_lower_spec(#[trigger] a@[j]) == ascii_to_lower_spec(b@[j]),
        decreases a.len() - i,
    {
        if ascii_to_lower(a[i]) != ascii_to_lower(b[i]) {
            return false;
        }
        i += 1;
    }
    true
}

pub open spec fn conflicts_with_existing_spec(
    name: Seq<u8>,
    existing: Seq<Vec<u8>>,
) -> bool {
    exists|k: int| 0 <= k < existing.len() && ascii_eq_ignore_case_spec(name, (#[trigger] existing[k])@)
}

fn conflicts_with_existing(name: &Vec<u8>, existing: &Vec<Vec<u8>>) -> (conflict: bool)
    ensures
        conflict == conflicts_with_existing_spec(name@, existing@),
{
    let mut k: usize = 0;
    while k < existing.len()
        invariant
            k <= existing.len(),
            forall|j: int|
                0 <= j < k ==> !ascii_eq_ignore_case_spec(name@, (#[trigger] existing@[j])@),
        decreases existing.len() - k,
    {
        if ascii_eq_ignore_case(name, &existing[k]) {
            return true;
        }
        k += 1;
    }
    false
}

pub open spec fn declared_dup_before_spec(declared: Seq<DeclaredCredHeader>, idx: int) -> bool {
    exists|j: int| 0 <= j < idx && (#[trigger] declared[j]).name@ == declared[idx].name@
}

fn has_declared_dup_before(declared: &Vec<DeclaredCredHeader>, idx: usize) -> (dup: bool)
    requires
        idx < declared.len(),
    ensures
        dup == declared_dup_before_spec(declared@, idx as int),
{
    let mut j: usize = 0;
    while j < idx
        invariant
            j <= idx,
            idx < declared.len(),
            forall|k: int| 0 <= k < j ==> (#[trigger] declared@[k]).name@ != declared@[idx as int].name@,
        decreases idx - j,
    {
        if bytes_eq(&declared[j].name, &declared[idx].name) {
            return true;
        }
        j += 1;
    }
    false
}

pub open spec fn prevalidate_declared_from_spec(
    declared: Seq<DeclaredCredHeader>,
    existing: Seq<Vec<u8>>,
    i: int,
) -> Result<(), CredError>
    decreases declared.len() - i,
{
    if i < 0 || i >= declared.len() {
        Ok(())
    } else if !rfc7230_lower_header_name_spec(declared[i].name@) {
        Err(CredError::InvalidHeaderName)
    } else if declared[i].max_bytes == 0 {
        Err(CredError::HeaderBudgetExceeded)
    } else if declared_dup_before_spec(declared, i) {
        Err(CredError::DuplicateHeader)
    } else if conflicts_with_existing_spec(declared[i].name@, existing) {
        Err(CredError::HeaderConflict)
    } else {
        prevalidate_declared_from_spec(declared, existing, i + 1)
    }
}

pub open spec fn prevalidate_credential_policy_spec(
    origin_matches_dest: bool,
    is_canonical_https_or_loopback: bool,
    plan_digest: Seq<u8>,
    declared: Seq<DeclaredCredHeader>,
    existing_header_names: Seq<Vec<u8>>,
) -> Result<(), CredError> {
    if !origin_matches_dest {
        Err(CredError::OriginMismatch)
    } else if !is_canonical_https_or_loopback {
        Err(CredError::NonCanonicalTransport)
    } else if !hex64_lower_spec(plan_digest) {
        Err(CredError::InvalidPlanDigest)
    } else {
        prevalidate_declared_from_spec(declared, existing_header_names, 0)
    }
}

proof fn lemma_prevalidate_declared_step_ok(
    declared: Seq<DeclaredCredHeader>,
    existing: Seq<Vec<u8>>,
    i: int,
)
    requires
        0 <= i <= declared.len(),
        forall|k: int|
            0 <= k < i ==> {
                let d = #[trigger] declared[k];
                rfc7230_lower_header_name_spec(d.name@)
                    && d.max_bytes > 0
                    && !declared_dup_before_spec(declared, k)
                    && !conflicts_with_existing_spec(d.name@, existing)
            },
    ensures
        prevalidate_declared_from_spec(declared, existing, 0)
            == prevalidate_declared_from_spec(declared, existing, i),
    decreases i,
{
    if i > 0 {
        lemma_prevalidate_declared_step_ok(declared, existing, i - 1);
        assert(rfc7230_lower_header_name_spec(declared[i - 1].name@));
        assert(declared[i - 1].max_bytes > 0);
        assert(!declared_dup_before_spec(declared, i - 1));
        assert(!conflicts_with_existing_spec(declared[i - 1].name@, existing));
    }
}

pub fn prevalidate_credential_policy(
    origin_matches_dest: bool,
    is_canonical_https_or_loopback: bool,
    plan_digest: &Vec<u8>,
    declared: &Vec<DeclaredCredHeader>,
    existing_header_names: &Vec<Vec<u8>>,
) -> (res: Result<(), CredError>)
    ensures
        res == prevalidate_credential_policy_spec(
            origin_matches_dest,
            is_canonical_https_or_loopback,
            plan_digest@,
            declared@,
            existing_header_names@,
        ),
        res.is_ok() ==> {
            origin_matches_dest
                && is_canonical_https_or_loopback
                && hex64_lower_spec(plan_digest@)
                && (forall|i: int|
                    0 <= i < declared@.len() ==> {
                        let d = #[trigger] declared@[i];
                        rfc7230_lower_header_name_spec(d.name@)
                            && d.max_bytes > 0
                            && !conflicts_with_existing_spec(d.name@, existing_header_names@)
                    })
                && (forall|i: int, j: int|
                    0 <= i < j < declared@.len() ==> (#[trigger] declared@[i]).name@
                        != (#[trigger] declared@[j]).name@)
        },
{
    if !origin_matches_dest {
        return Err(CredError::OriginMismatch);
    }
    if !is_canonical_https_or_loopback {
        return Err(CredError::NonCanonicalTransport);
    }
    if !is_hex64_lower(plan_digest) {
        return Err(CredError::InvalidPlanDigest);
    }

    let mut i: usize = 0;
    while i < declared.len()
        invariant
            i <= declared.len(),
            origin_matches_dest,
            is_canonical_https_or_loopback,
            hex64_lower_spec(plan_digest@),
            forall|k: int|
                0 <= k < i ==> {
                    let d = #[trigger] declared@[k];
                    rfc7230_lower_header_name_spec(d.name@)
                        && d.max_bytes > 0
                        && !declared_dup_before_spec(declared@, k)
                        && !conflicts_with_existing_spec(d.name@, existing_header_names@)
                },
            prevalidate_declared_from_spec(declared@, existing_header_names@, 0)
                == prevalidate_declared_from_spec(declared@, existing_header_names@, i as int),
        decreases declared.len() - i,
    {
        if !is_rfc7230_lower_header_name(&declared[i].name) {
            return Err(CredError::InvalidHeaderName);
        }
        if declared[i].max_bytes == 0 {
            return Err(CredError::HeaderBudgetExceeded);
        }
        if has_declared_dup_before(declared, i) {
            return Err(CredError::DuplicateHeader);
        }
        if conflicts_with_existing(&declared[i].name, existing_header_names) {
            return Err(CredError::HeaderConflict);
        }
        i += 1;
    }

    proof {
        assert forall|a: int, b: int| 0 <= a < b < declared@.len() implies (#[trigger] declared@[a]).name@
            != (#[trigger] declared@[b]).name@ by {
            assert(!declared_dup_before_spec(declared@, b));
        }
    }
    Ok(())
}

pub open spec fn supplied_dup_before_spec(supplied: Seq<SuppliedCredHeader>, idx: int) -> bool {
    exists|j: int| 0 <= j < idx && (#[trigger] supplied[j]).name@ == supplied[idx].name@
}

fn has_supplied_dup_before(supplied: &Vec<SuppliedCredHeader>, idx: usize) -> (dup: bool)
    requires
        idx < supplied.len(),
    ensures
        dup == supplied_dup_before_spec(supplied@, idx as int),
{
    let mut j: usize = 0;
    while j < idx
        invariant
            j <= idx,
            idx < supplied.len(),
            forall|k: int| 0 <= k < j ==> (#[trigger] supplied@[k]).name@ != supplied@[idx as int].name@,
        decreases idx - j,
    {
        if bytes_eq(&supplied[j].name, &supplied[idx].name) {
            return true;
        }
        j += 1;
    }
    false
}

pub open spec fn find_declared_from_spec(
    declared: Seq<DeclaredCredHeader>,
    name: Seq<u8>,
    start: int,
) -> Option<int>
    decreases declared.len() - start,
{
    if start < 0 || start >= declared.len() {
        None
    } else if declared[start].name@ == name {
        Some(start)
    } else {
        find_declared_from_spec(declared, name, start + 1)
    }
}

proof fn lemma_find_declared_none_before(
    declared: Seq<DeclaredCredHeader>,
    name: Seq<u8>,
    k: int,
)
    requires
        0 <= k <= declared.len(),
        forall|j: int| 0 <= j < k ==> (#[trigger] declared[j]).name@ != name,
    ensures
        find_declared_from_spec(declared, name, 0) == find_declared_from_spec(declared, name, k),
    decreases k,
{
    if k > 0 {
        lemma_find_declared_none_before(declared, name, k - 1);
        assert(declared[k - 1].name@ != name);
    }
}

fn find_declared(declared: &Vec<DeclaredCredHeader>, name: &Vec<u8>) -> (found: Option<usize>)
    ensures
        match found {
            Some(idx) => {
                idx < declared@.len()
                    && declared@[idx as int].name@ == name@
                    && find_declared_from_spec(declared@, name@, 0) == Some(idx as int)
            }
            None => {
                find_declared_from_spec(declared@, name@, 0).is_none()
                    && forall|j: int| 0 <= j < declared@.len() ==> (#[trigger] declared@[j]).name@ != name@
            }
        },
{
    let mut j: usize = 0;
    while j < declared.len()
        invariant
            j <= declared.len(),
            forall|k: int| 0 <= k < j ==> (#[trigger] declared@[k]).name@ != name@,
            find_declared_from_spec(declared@, name@, 0)
                == find_declared_from_spec(declared@, name@, j as int),
        decreases declared.len() - j,
    {
        if bytes_eq(&declared[j].name, name) {
            return Some(j);
        }
        j += 1;
    }
    None
}

pub open spec fn supplied_contains_name_spec(
    supplied: Seq<SuppliedCredHeader>,
    name: Seq<u8>,
) -> bool {
    exists|j: int| 0 <= j < supplied.len() && (#[trigger] supplied[j]).name@ == name
}

fn supplied_contains_name(supplied: &Vec<SuppliedCredHeader>, name: &Vec<u8>) -> (found: bool)
    ensures
        found == supplied_contains_name_spec(supplied@, name@),
{
    let mut j: usize = 0;
    while j < supplied.len()
        invariant
            j <= supplied.len(),
            forall|k: int| 0 <= k < j ==> (#[trigger] supplied@[k]).name@ != name@,
        decreases supplied.len() - j,
    {
        if bytes_eq(&supplied[j].name, name) {
            return true;
        }
        j += 1;
    }
    false
}

pub open spec fn all_declared_supplied_from_spec(
    declared: Seq<DeclaredCredHeader>,
    supplied: Seq<SuppliedCredHeader>,
    d: int,
) -> bool
    decreases declared.len() - d,
{
    if d < 0 || d >= declared.len() {
        true
    } else {
        supplied_contains_name_spec(supplied, declared[d].name@)
            && all_declared_supplied_from_spec(declared, supplied, d + 1)
    }
}

pub open spec fn validate_supplied_from_spec(
    declared: Seq<DeclaredCredHeader>,
    existing: Seq<Vec<u8>>,
    supplied: Seq<SuppliedCredHeader>,
    i: int,
    acc_bytes: usize,
) -> Result<usize, CredError>
    decreases supplied.len() - i,
{
    if i < 0 || i >= supplied.len() {
        Ok(acc_bytes)
    } else if !rfc7230_lower_header_name_spec(supplied[i].name@) {
        Err(CredError::InvalidHeaderName)
    } else if supplied_dup_before_spec(supplied, i) {
        Err(CredError::DuplicateHeader)
    } else {
        match find_declared_from_spec(declared, supplied[i].name@, 0) {
            None => Err(CredError::UndeclaredHeader),
            Some(decl_idx) => {
                if conflicts_with_existing_spec(supplied[i].name@, existing) {
                    Err(CredError::HeaderConflict)
                } else if !printable_ascii_spec(supplied[i].value@) {
                    Err(CredError::InvalidHeaderValue)
                } else if declared[decl_idx].max_bytes == 0
                    || supplied[i].value@.len() > declared[decl_idx].max_bytes
                {
                    Err(CredError::HeaderBudgetExceeded)
                } else if supplied[i].name@.len() > (usize::MAX - acc_bytes) as int {
                    Err(CredError::RequestBudgetExceeded)
                } else {
                    let with_name = (acc_bytes + supplied[i].name@.len()) as usize;
                    if supplied[i].value@.len() > (usize::MAX - with_name) as int {
                        Err(CredError::RequestBudgetExceeded)
                    } else {
                        let next_acc = (with_name + supplied[i].value@.len()) as usize;
                        validate_supplied_from_spec(declared, existing, supplied, i + 1, next_acc)
                    }
                }
            }
        }
    }
}

pub open spec fn validate_credential_injection_spec(
    declared: Seq<DeclaredCredHeader>,
    existing_header_names: Seq<Vec<u8>>,
    supplied: Seq<SuppliedCredHeader>,
    base_request_bytes: usize,
    max_request_bytes: usize,
    unbounded_complete_neutral: bool,
) -> Result<usize, CredError> {
    match validate_supplied_from_spec(declared, existing_header_names, supplied, 0, 0) {
        Err(e) => Err(e),
        Ok(injected_bytes) => {
            if !all_declared_supplied_from_spec(declared, supplied, 0) {
                Err(CredError::MissingRequired)
            } else if !unbounded_complete_neutral
                && (injected_bytes as int + base_request_bytes as int > max_request_bytes as int)
            {
                Err(CredError::RequestBudgetExceeded)
            } else {
                Ok(injected_bytes)
            }
        }
    }
}

pub fn validate_credential_injection(
    declared: &Vec<DeclaredCredHeader>,
    existing_header_names: &Vec<Vec<u8>>,
    supplied: &Vec<SuppliedCredHeader>,
    base_request_bytes: usize,
    max_request_bytes: usize,
    unbounded_complete_neutral: bool,
) -> (res: Result<usize, CredError>)
    ensures
        res == validate_credential_injection_spec(
            declared@,
            existing_header_names@,
            supplied@,
            base_request_bytes,
            max_request_bytes,
            unbounded_complete_neutral,
        ),
        match res {
            Ok(injected_bytes) => {
                (forall|i: int|
                    0 <= i < supplied@.len() ==> {
                        let s = #[trigger] supplied@[i];
                        rfc7230_lower_header_name_spec(s.name@)
                            && printable_ascii_spec(s.value@)
                            && !conflicts_with_existing_spec(s.name@, existing_header_names@)
                            && (exists|d: int|
                                0 <= d < declared@.len()
                                    && (#[trigger] declared@[d]).name@ == s.name@
                                    && declared@[d].max_bytes > 0
                                    && s.value@.len() <= declared@[d].max_bytes)
                    })
                    && (forall|i: int, j: int|
                        0 <= i < j < supplied@.len() ==> (#[trigger] supplied@[i]).name@
                            != (#[trigger] supplied@[j]).name@)
                    && (forall|d: int|
                        0 <= d < declared@.len() ==> supplied_contains_name_spec(
                            supplied@,
                            (#[trigger] declared@[d]).name@,
                        ))
                    && (!unbounded_complete_neutral
                        ==> (base_request_bytes as int + injected_bytes as int
                            <= max_request_bytes as int))
            }
            Err(_) => true,
        },
{
    let mut i: usize = 0;
    let mut injected_bytes: usize = 0;

    while i < supplied.len()
        invariant
            i <= supplied.len(),
            validate_supplied_from_spec(declared@, existing_header_names@, supplied@, 0, 0)
                == validate_supplied_from_spec(
                    declared@,
                    existing_header_names@,
                    supplied@,
                    i as int,
                    injected_bytes,
                ),
            forall|k: int|
                0 <= k < i ==> {
                    let s = #[trigger] supplied@[k];
                    rfc7230_lower_header_name_spec(s.name@)
                        && !supplied_dup_before_spec(supplied@, k)
                        && printable_ascii_spec(s.value@)
                        && !conflicts_with_existing_spec(s.name@, existing_header_names@)
                        && (exists|d: int|
                            0 <= d < declared@.len()
                                && (#[trigger] declared@[d]).name@ == s.name@
                                && declared@[d].max_bytes > 0
                                && s.value@.len() <= declared@[d].max_bytes)
                },
        decreases supplied.len() - i,
    {
        if !is_rfc7230_lower_header_name(&supplied[i].name) {
            return Err(CredError::InvalidHeaderName);
        }
        if has_supplied_dup_before(supplied, i) {
            return Err(CredError::DuplicateHeader);
        }
        let decl_idx = match find_declared(declared, &supplied[i].name) {
            Some(idx) => idx,
            None => return Err(CredError::UndeclaredHeader),
        };
        if conflicts_with_existing(&supplied[i].name, existing_header_names) {
            return Err(CredError::HeaderConflict);
        }
        if !is_printable_ascii_value(&supplied[i].value) {
            return Err(CredError::InvalidHeaderValue);
        }
        let max_bytes = declared[decl_idx].max_bytes;
        if max_bytes == 0 || supplied[i].value.len() > max_bytes {
            return Err(CredError::HeaderBudgetExceeded);
        }
        let name_len = supplied[i].name.len();
        if name_len > usize::MAX - injected_bytes {
            return Err(CredError::RequestBudgetExceeded);
        }
        let with_name = injected_bytes + name_len;
        let val_len = supplied[i].value.len();
        if val_len > usize::MAX - with_name {
            return Err(CredError::RequestBudgetExceeded);
        }
        injected_bytes = with_name + val_len;
        i += 1;
    }

    proof {
        assert(validate_supplied_from_spec(
            declared@,
            existing_header_names@,
            supplied@,
            0,
            0,
        ) == Ok(injected_bytes));
    }

    let mut d: usize = 0;
    while d < declared.len()
        invariant
            d <= declared.len(),
            validate_supplied_from_spec(declared@, existing_header_names@, supplied@, 0, 0)
                == Ok(injected_bytes),
            all_declared_supplied_from_spec(declared@, supplied@, 0)
                == all_declared_supplied_from_spec(declared@, supplied@, d as int),
            forall|k: int|
                0 <= k < d ==> supplied_contains_name_spec(supplied@, (#[trigger] declared@[k]).name@),
        decreases declared.len() - d,
    {
        if !supplied_contains_name(supplied, &declared[d].name) {
            proof {
                assert(!all_declared_supplied_from_spec(declared@, supplied@, d as int));
            }
            return Err(CredError::MissingRequired);
        }
        d += 1;
    }

    if !unbounded_complete_neutral
        && (injected_bytes > usize::MAX - base_request_bytes
            || base_request_bytes + injected_bytes > max_request_bytes)
    {
        return Err(CredError::RequestBudgetExceeded);
    }

    proof {
        assert forall|a: int, b: int| 0 <= a < b < supplied@.len() implies (#[trigger] supplied@[a]).name@
            != (#[trigger] supplied@[b]).name@ by {
            assert(!supplied_dup_before_spec(supplied@, b));
        }
    }
    Ok(injected_bytes)
}

pub open spec fn supplied_value_equivalent(
    supplied1: Seq<SuppliedCredHeader>,
    supplied2: Seq<SuppliedCredHeader>,
) -> bool {
    supplied1.len() == supplied2.len()
        && forall|i: int|
            0 <= i < supplied1.len() ==> {
                (#[trigger] supplied1[i]).name@ == (#[trigger] supplied2[i]).name@
                    && supplied1[i].value@.len() == supplied2[i].value@.len()
                    && printable_ascii_spec(supplied1[i].value@)
                        == printable_ascii_spec(supplied2[i].value@)
            }
}

proof fn lemma_supplied_contains_oblivious(
    supplied1: Seq<SuppliedCredHeader>,
    supplied2: Seq<SuppliedCredHeader>,
    name: Seq<u8>,
)
    requires
        supplied_value_equivalent(supplied1, supplied2),
    ensures
        supplied_contains_name_spec(supplied1, name) == supplied_contains_name_spec(supplied2, name),
{
    if supplied_contains_name_spec(supplied1, name) {
        let j = choose|j: int| 0 <= j < supplied1.len() && (#[trigger] supplied1[j]).name@ == name;
        assert(supplied2[j].name@ == supplied1[j].name@);
    }
    if supplied_contains_name_spec(supplied2, name) {
        let j = choose|j: int| 0 <= j < supplied2.len() && (#[trigger] supplied2[j]).name@ == name;
        assert(supplied1[j].name@ == supplied2[j].name@);
    }
}

proof fn lemma_all_declared_supplied_oblivious(
    declared: Seq<DeclaredCredHeader>,
    supplied1: Seq<SuppliedCredHeader>,
    supplied2: Seq<SuppliedCredHeader>,
    d: int,
)
    requires
        0 <= d <= declared.len(),
        supplied_value_equivalent(supplied1, supplied2),
    ensures
        all_declared_supplied_from_spec(declared, supplied1, d)
            == all_declared_supplied_from_spec(declared, supplied2, d),
    decreases declared.len() - d,
{
    if d < declared.len() {
        lemma_supplied_contains_oblivious(supplied1, supplied2, declared[d].name@);
        lemma_all_declared_supplied_oblivious(declared, supplied1, supplied2, d + 1);
    }
}

proof fn lemma_supplied_dup_before_oblivious(
    supplied1: Seq<SuppliedCredHeader>,
    supplied2: Seq<SuppliedCredHeader>,
    idx: int,
)
    requires
        0 <= idx < supplied1.len(),
        supplied_value_equivalent(supplied1, supplied2),
    ensures
        supplied_dup_before_spec(supplied1, idx) == supplied_dup_before_spec(supplied2, idx),
{
    if supplied_dup_before_spec(supplied1, idx) {
        let j = choose|j: int|
            0 <= j < idx && (#[trigger] supplied1[j]).name@ == supplied1[idx].name@;
        assert(supplied2[j].name@ == supplied1[j].name@);
        assert(supplied2[idx].name@ == supplied1[idx].name@);
    }
    if supplied_dup_before_spec(supplied2, idx) {
        let j = choose|j: int|
            0 <= j < idx && (#[trigger] supplied2[j]).name@ == supplied2[idx].name@;
        assert(supplied1[j].name@ == supplied2[j].name@);
        assert(supplied1[idx].name@ == supplied2[idx].name@);
    }
}

proof fn lemma_validate_supplied_from_oblivious(
    declared: Seq<DeclaredCredHeader>,
    existing: Seq<Vec<u8>>,
    supplied1: Seq<SuppliedCredHeader>,
    supplied2: Seq<SuppliedCredHeader>,
    i: int,
    acc_bytes: usize,
)
    requires
        0 <= i <= supplied1.len(),
        supplied_value_equivalent(supplied1, supplied2),
    ensures
        validate_supplied_from_spec(declared, existing, supplied1, i, acc_bytes)
            == validate_supplied_from_spec(declared, existing, supplied2, i, acc_bytes),
    decreases supplied1.len() - i,
{
    if i < supplied1.len() {
        assert(supplied1[i].name@ == supplied2[i].name@);
        assert(supplied1[i].value@.len() == supplied2[i].value@.len());
        assert(printable_ascii_spec(supplied1[i].value@) == printable_ascii_spec(supplied2[i].value@));
        lemma_supplied_dup_before_oblivious(supplied1, supplied2, i);
        if rfc7230_lower_header_name_spec(supplied1[i].name@)
            && !supplied_dup_before_spec(supplied1, i)
        {
            match find_declared_from_spec(declared, supplied1[i].name@, 0) {
                None => {}
                Some(decl_idx) => {
                    if !conflicts_with_existing_spec(supplied1[i].name@, existing)
                        && printable_ascii_spec(supplied1[i].value@)
                        && declared[decl_idx].max_bytes != 0
                        && supplied1[i].value@.len() <= declared[decl_idx].max_bytes
                        && supplied1[i].name@.len() <= (usize::MAX - acc_bytes) as int
                    {
                        let with_name = (acc_bytes + supplied1[i].name@.len()) as usize;
                        if supplied1[i].value@.len() <= (usize::MAX - with_name) as int {
                            let next_acc = (with_name + supplied1[i].value@.len()) as usize;
                            lemma_validate_supplied_from_oblivious(
                                declared,
                                existing,
                                supplied1,
                                supplied2,
                                i + 1,
                                next_acc,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// FM-07 Value-Oblivious Non-Leakage Theorem:
/// For any two supplied credential lists with identical length, identical
/// header names, identical value lengths, and identical ASCII-validity,
/// `validate_credential_injection_spec` returns the exact same decision
/// (`Ok(bytes)` or `Err(code)`). Error codes and acceptance NEVER depend on
/// secret credential byte contents.
pub proof fn credential_injection_value_oblivious(
    declared: Seq<DeclaredCredHeader>,
    existing_header_names: Seq<Vec<u8>>,
    supplied1: Seq<SuppliedCredHeader>,
    supplied2: Seq<SuppliedCredHeader>,
    base_request_bytes: usize,
    max_request_bytes: usize,
    unbounded_complete_neutral: bool,
)
    requires
        supplied1.len() == supplied2.len(),
        forall|i: int|
            0 <= i < supplied1.len() ==> {
                (#[trigger] supplied1[i]).name@ == (#[trigger] supplied2[i]).name@
                    && supplied1[i].value@.len() == supplied2[i].value@.len()
                    && printable_ascii_spec(supplied1[i].value@)
                        == printable_ascii_spec(supplied2[i].value@)
            },
    ensures
        validate_credential_injection_spec(
            declared,
            existing_header_names,
            supplied1,
            base_request_bytes,
            max_request_bytes,
            unbounded_complete_neutral,
        ) == validate_credential_injection_spec(
            declared,
            existing_header_names,
            supplied2,
            base_request_bytes,
            max_request_bytes,
            unbounded_complete_neutral,
        ),
{
    lemma_validate_supplied_from_oblivious(declared, existing_header_names, supplied1, supplied2, 0, 0);
    lemma_all_declared_supplied_oblivious(declared, supplied1, supplied2, 0);
}

/// Helper lemma: `bytes_eq_spec` symmetry exported for credential specs.
pub proof fn cred_bytes_eq_reflexive(a: Seq<u8>)
    ensures
        crate::neutral_response::bytes_eq_spec(a, a),
{
}

} // verus!
