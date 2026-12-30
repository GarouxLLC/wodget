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
        raw_sha256: "ba3abb15697682061796fd2810ffc33de9bed0cd5c0e4fbf6221fe7076717b64",
        minified: include_str!("assets/precomputed/0000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0600,
        raw_sha256: "471070495bc86cb4cffe1df18cfa72263bc01bf349da0d73a11e7b0bd0e0d6e9",
        minified: include_str!("assets/precomputed/0600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0680,
        raw_sha256: "fed9c03b273c492f0df66ebf868e39af96a56e3f76484cdb05e450b7097535af",
        minified: include_str!("assets/precomputed/0680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x06a0,
        raw_sha256: "fcf6abe19ab57a42e3fbc96cbcfb402779da5cf3ec411aef9205d46963c30e10",
        minified: include_str!("assets/precomputed/06a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0760,
        raw_sha256: "0b11035acd4d7ca921dc39933ca75b2afe23aaccb36727edc9d8ca2360bebb5e",
        minified: include_str!("assets/precomputed/0760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0800,
        raw_sha256: "addc718a56101a18afe293430ab2d13fd0b0a29df210d34301fe3fedee0d2da3",
        minified: include_str!("assets/precomputed/0800.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1000,
        raw_sha256: "8f3af7568a0500b151deeb97ec42f3af0e0691f1fb8764d389f97e96d0ae2f97",
        minified: include_str!("assets/precomputed/1000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1600,
        raw_sha256: "fd8bc3ba837af5844bc79aa2c207da7361ec609a5d17df4a84082bb55ffd4d41",
        minified: include_str!("assets/precomputed/1600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1680,
        raw_sha256: "f603df6ebc5b0bb6f9386e79fec95e0a3c8e3ad9dbd81275c6bf95fa9e5527c3",
        minified: include_str!("assets/precomputed/1680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x16a0,
        raw_sha256: "f0caaadbdaf78e36b39692fff6af4f1148295891e6cf2a5f36effd932c1b989b",
        minified: include_str!("assets/precomputed/16a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1760,
        raw_sha256: "0570417f7861c59681b8f179bfd09ad1bf1e2155f428cfc8ae2d01f307cee9e4",
        minified: include_str!("assets/precomputed/1760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1800,
        raw_sha256: "52de93e3bc1a3e97de0ba572f0d99468d190d752171c0cdaf62ada01fe68f0e4",
        minified: include_str!("assets/precomputed/1800.mjs"),
    },
];
