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
        raw_sha256: "dd8586e8cc56e9e551857e4dfdf42aa899774f8a61c708dc279aedcc9ae229c3",
        minified: include_str!("assets/precomputed/0000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0600,
        raw_sha256: "153b3195d212a6c84453cd3507910b0299e9a6ab9f5938c764e5b81d01ca1ad1",
        minified: include_str!("assets/precomputed/0600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0680,
        raw_sha256: "4fa61eb01c0ed5ed36b5b7623f3a23ab228bd499f0a4e0fa3c63e56d4f727c41",
        minified: include_str!("assets/precomputed/0680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x06a0,
        raw_sha256: "6ced4b8e28576373a87e97c0ef3e38387413af26e516c528757b3c891b54586c",
        minified: include_str!("assets/precomputed/06a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0760,
        raw_sha256: "6044f11462692048039301644560d4a2a853d6f77ffe95f9f379b19cee152366",
        minified: include_str!("assets/precomputed/0760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0800,
        raw_sha256: "b67651e5081ed5ead86f9df1a3231d4e411da06c5675166599d5818b0807c32a",
        minified: include_str!("assets/precomputed/0800.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1000,
        raw_sha256: "f2b312bd4fa350aca6ad28ea5dfedfa304d8be887c371a113586b1d59801622f",
        minified: include_str!("assets/precomputed/1000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1600,
        raw_sha256: "fa25bf69915b340e67e2b18cd9fe9e1b56d78cc617bda48575f02d03632cf668",
        minified: include_str!("assets/precomputed/1600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1680,
        raw_sha256: "b3cfd699178d9ee3fab2e106a91aa92da78de4a2ac87a2aa96e87213e4ba0c9c",
        minified: include_str!("assets/precomputed/1680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x16a0,
        raw_sha256: "1a3d9a377aac2a82163e4d0e906f7a57236f48fdd32b434f5cab0a8a5f5c4ce6",
        minified: include_str!("assets/precomputed/16a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1760,
        raw_sha256: "c6db07a007133c582f2b880ff36aae7360f09f2458c6fc972ecba325d8329a62",
        minified: include_str!("assets/precomputed/1760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1800,
        raw_sha256: "61dc4b17ef8178d542bfe90ab3e5a311a25b16fda75fc15d9ad5df5b2c2b2971",
        minified: include_str!("assets/precomputed/1800.mjs"),
    },
];
