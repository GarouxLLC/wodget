//! Precomputed Oxc-minified `dom-shell.mjs` variants for the most frequent
//! exact [`super::DomShellFeatures`] feature masks.
//!
//! Each entry stores `(bitmask, raw_source_sha256_hex, minified_js)`. At
//! emission time `dom_shell::emit_for_with_options` verifies that the SHA-256
//! of `emit_for_unminified(features)` matches `raw_source_sha256_hex` before
//! returning the precomputed string, falling back automatically to live
//! `minify_js` on any mismatch or uncached mask. Byte-for-byte parity with
//! live Oxc minification is enforced unconditionally by
//! `dom_shell::tests::precomputed_minified_shell_variants_match_oxc_byte_for_byte`.

pub(super) struct PrecomputedShellVariant {
    pub bitmask: u16,
    pub raw_sha256: &'static str,
    pub minified: &'static str,
}

pub(super) static PRECOMPUTED_SHELL_VARIANTS: &[PrecomputedShellVariant] = &[
    PrecomputedShellVariant {
        bitmask: 0x0000,
        raw_sha256: "bc1393385ea8bf42f15539b2bcad4002211511b7a27b41871dcd8195258384f7",
        minified: include_str!("assets/precomputed/0000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0600,
        raw_sha256: "ae7b1edb812df28cc7e18677346a0790570c8e9d885a31ca083a4e4753818ab6",
        minified: include_str!("assets/precomputed/0600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0680,
        raw_sha256: "caaa61f9858052c04651f1fcb9d01ef3d264ac70d908b752bd8b129c43619c84",
        minified: include_str!("assets/precomputed/0680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x06a0,
        raw_sha256: "c25ad441d5ebc9efe3e1147a239f211bb16336dfe12dc5a96d638a465dff0aa0",
        minified: include_str!("assets/precomputed/06a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0760,
        raw_sha256: "5ad899af9c0801e2981c65b2fc4b4812a1a75c99fc080a10eed0e087d142e546",
        minified: include_str!("assets/precomputed/0760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0800,
        raw_sha256: "194ca0bf4f3dda9dc583f0336f221dc8ed5f75d36be51876d2301349f4c6b832",
        minified: include_str!("assets/precomputed/0800.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1000,
        raw_sha256: "4bcb0bf4995d0359ff50a3fe1cecbd4532c4a191600189549336f65d808b457a",
        minified: include_str!("assets/precomputed/1000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1600,
        raw_sha256: "dd469e9dfe4097fd3545363f900e0d7a34ced8436cb1372d578ba5b59bbd89c3",
        minified: include_str!("assets/precomputed/1600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1680,
        raw_sha256: "b00d7e775a6ec855f3028130064fb6ad08a5198323fed53f8f300d1daa1a11b7",
        minified: include_str!("assets/precomputed/1680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x16a0,
        raw_sha256: "d75335ad0b3ac62a04c6f7dc1f349564d72efc2cf66293f3173da6edc030b9a6",
        minified: include_str!("assets/precomputed/16a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1760,
        raw_sha256: "ea9ee95406c273ed41d685b6cda9056b1849d3fb0ec0a4698dc091183d53f220",
        minified: include_str!("assets/precomputed/1760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1800,
        raw_sha256: "ddb55b35180a8bf1f312887786f71cc76c01f0d6cdba95183325e4a50077f683",
        minified: include_str!("assets/precomputed/1800.mjs"),
    },
];
