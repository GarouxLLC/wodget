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
        raw_sha256: "7c9f61c22938c8af81e8c9ff726babea2bd42e21ee40e5cff3236e62cfd47f3a",
        minified: include_str!("assets/precomputed/0000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0600,
        raw_sha256: "dfdc90a415e1604058ba690b6fb305842085327495abc7727882ad88265c6526",
        minified: include_str!("assets/precomputed/0600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0680,
        raw_sha256: "e36d6ace256eebce9165ddd64c8ec61cae05d96269b35a11b6944c67d2f3f597",
        minified: include_str!("assets/precomputed/0680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x06a0,
        raw_sha256: "0f4b5b4944a2d21cdfe76d4651e6522d62d1c0e77a4cad912e249b6510e137d3",
        minified: include_str!("assets/precomputed/06a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0760,
        raw_sha256: "bcbe62dbe18402b0ebf514b22544e7049059a06132781d9c3956aee76ee7699e",
        minified: include_str!("assets/precomputed/0760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0800,
        raw_sha256: "b03694e0b8262c6e526069f1786c3ef545c6c79d8a6235f208df16432defb64a",
        minified: include_str!("assets/precomputed/0800.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1000,
        raw_sha256: "18564414734d72462fafc2a413c5d22f10f4799187ad7b88e2a9398f9ad1e244",
        minified: include_str!("assets/precomputed/1000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1600,
        raw_sha256: "88b6fbfa6b0e562c8112250f41cf640ce786864554da7df27129373aa0541420",
        minified: include_str!("assets/precomputed/1600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1680,
        raw_sha256: "32b91b1d654e8ebbd93d1824c65f50e1b9be12aeeb2129900ae1ecb2dc8cddae",
        minified: include_str!("assets/precomputed/1680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x16a0,
        raw_sha256: "9229c822334f33cad0f1ca5ea989f07a102be26ca73229ad44398ae73deed298",
        minified: include_str!("assets/precomputed/16a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1760,
        raw_sha256: "76c94fd20124efff86a1239d231d49b088abcc29e7e426189d7f79653e955b67",
        minified: include_str!("assets/precomputed/1760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1800,
        raw_sha256: "380e9d3867c13eab07707bd5dc6daf10d6e466f53dba327e69d5a190e8b485fc",
        minified: include_str!("assets/precomputed/1800.mjs"),
    },
];
