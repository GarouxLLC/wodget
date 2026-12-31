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
        raw_sha256: "7410d442edc275ad24c3633924b110d920286449c9686ed7de87774f34005335",
        minified: include_str!("assets/precomputed/0000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0600,
        raw_sha256: "f110b21ab6e97fd9aef9d24202bb3622b4468616c030d6ee9a4335f8e05d6edf",
        minified: include_str!("assets/precomputed/0600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0680,
        raw_sha256: "cf4997ef665035ad0760001b8e08243c5d776994e976070d8378fbab58d37041",
        minified: include_str!("assets/precomputed/0680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x06a0,
        raw_sha256: "61ee4d66cc31b8a47cfa6d74b78ca33a5dc5891213996312a1762d593bd7b9bb",
        minified: include_str!("assets/precomputed/06a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0760,
        raw_sha256: "cc2d57b49323b697063db13d7314913bb775ae7d82b764147e49fc9593d256af",
        minified: include_str!("assets/precomputed/0760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0800,
        raw_sha256: "2ca9ff0b5861e07d9c171cf232ffa897c64c5c356ede4c85b452c4696d0c66e6",
        minified: include_str!("assets/precomputed/0800.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1000,
        raw_sha256: "18f2523de695ce19270513d938933dd6c7a743868bd660d264749ddd26b7ca75",
        minified: include_str!("assets/precomputed/1000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1600,
        raw_sha256: "42e50cb4958f5d79ddef3eb03eae93e2f0db97766512c0d87ed71f557b718b1d",
        minified: include_str!("assets/precomputed/1600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1680,
        raw_sha256: "139f418631c0d3a07412e656d68afdde8fbfd1b2b7bbc8906cd3b10ac45b72e9",
        minified: include_str!("assets/precomputed/1680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x16a0,
        raw_sha256: "393037680e161b237a6fdec40196dd9f5b330247f45f0eeb77774f12804192de",
        minified: include_str!("assets/precomputed/16a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1760,
        raw_sha256: "3b475bd3e9306256d7809488ceef5991637f23bd37c6a2e09b8094e8d2e64d4c",
        minified: include_str!("assets/precomputed/1760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1800,
        raw_sha256: "4d5affc7c40b13e6acce4c8d181ad3b3a85404f077d343f3a03567a8c65c8a1d",
        minified: include_str!("assets/precomputed/1800.mjs"),
    },
];
