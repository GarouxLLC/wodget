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
        raw_sha256: "2c551ea9b546ee4c1e182bf3fd92d7d871cc30b6a0a0bbd1b182d8d105e10878",
        minified: include_str!("assets/precomputed/0000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0600,
        raw_sha256: "f65af8aa64ff52e5c4a404bf1c9b1da7e776803e57e17695d4091c154e6b1290",
        minified: include_str!("assets/precomputed/0600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0680,
        raw_sha256: "5afa5b08f3cb91ce93942dd540c8c4c75d93b3fd4ec3d918ebc43deee0c84eb4",
        minified: include_str!("assets/precomputed/0680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x06a0,
        raw_sha256: "0837168259cb7a0cc1b1c2ba170c4e75f73aadc9492b13a9bd43df0238635258",
        minified: include_str!("assets/precomputed/06a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0760,
        raw_sha256: "b57913462fedb673d6038baf81fb25b02d53a191cbfb2f004230ec83426df2c4",
        minified: include_str!("assets/precomputed/0760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0800,
        raw_sha256: "0abb6c5af0708e5b0c67e5420974da865781caaf05f450a64b875741dd03da21",
        minified: include_str!("assets/precomputed/0800.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1000,
        raw_sha256: "cd9489cc60dbf541b83671002260589e6567f4e8b0148e0dcf6ab2bbca192858",
        minified: include_str!("assets/precomputed/1000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1600,
        raw_sha256: "acdb1a953c5436cb84da6286fcd3c6436f17919114aadb9440d224bc13060d30",
        minified: include_str!("assets/precomputed/1600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1680,
        raw_sha256: "4caf8190ffecaf82edbeb1d14b12a4dfcd75c4daf2c4f59a5525cea667ed549c",
        minified: include_str!("assets/precomputed/1680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x16a0,
        raw_sha256: "94d1144539c7479cf623b3eb82fad7393d5c84f5ad78d2102ea0015979c9cf78",
        minified: include_str!("assets/precomputed/16a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1760,
        raw_sha256: "499d3f1e9c3ca33c17a2e21a2806bacf45455f2acce2a1aaca1ee01dfd9ce2df",
        minified: include_str!("assets/precomputed/1760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1800,
        raw_sha256: "3130f71b148caa5ccb053c03392096d69f7917ed9a34d28e04d210a45a0dc36f",
        minified: include_str!("assets/precomputed/1800.mjs"),
    },
];
