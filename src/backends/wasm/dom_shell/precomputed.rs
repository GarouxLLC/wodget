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
        raw_sha256: "441d1786ac5c19eceacd48a2cbb0d47748b5dc908b0006cf56aa13022df3728b",
        minified: include_str!("assets/precomputed/0000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0600,
        raw_sha256: "b3c332a05d275b228eff55e073f9ceac0c94b1fc9de4c379e23063d6ff5a2c10",
        minified: include_str!("assets/precomputed/0600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0680,
        raw_sha256: "6b20d4caca0038581856514a923ce83028af44d86fd5ccd5fd2ddd6ea1f45f91",
        minified: include_str!("assets/precomputed/0680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x06a0,
        raw_sha256: "5da90b4293d4cecf7b71708ef889b32bf8fcc066bf9e8824b97b9e311d535a16",
        minified: include_str!("assets/precomputed/06a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0760,
        raw_sha256: "d31348de30518892ebd6b90e8829191f4e18822cc7d4ab7dd78b470303f31889",
        minified: include_str!("assets/precomputed/0760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x0800,
        raw_sha256: "d9672fdad8fd11db2561fc81387261f2b84f3fd4d0120c50c77a0b8a4ffe5889",
        minified: include_str!("assets/precomputed/0800.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1000,
        raw_sha256: "d0281e46f1112123f3383e311119fc7fc83d8dd343f78a31827c0c51b7db8f91",
        minified: include_str!("assets/precomputed/1000.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1600,
        raw_sha256: "924d6ff55fc9acf8816558b754584de819f2308523801ec04b80c8411c63652d",
        minified: include_str!("assets/precomputed/1600.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1680,
        raw_sha256: "e5ba4f4aa95093ca0eefcad6525f1c5f089e5cc6b11008622ac79d6de565d052",
        minified: include_str!("assets/precomputed/1680.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x16a0,
        raw_sha256: "9b1ae86beb4afe50064f00305e293a67fa80dea55223f29ab071693b1d4b3f35",
        minified: include_str!("assets/precomputed/16a0.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1760,
        raw_sha256: "b3f52a2914893b50904a9c50013bad5f0f6d73f18cc4c93c9b187550b13b2085",
        minified: include_str!("assets/precomputed/1760.mjs"),
    },
    PrecomputedShellVariant {
        bitmask: 0x1800,
        raw_sha256: "0552fbc15d2bfc151033f8575571dc2389de9f3a5997f80952cf38e25761e668",
        minified: include_str!("assets/precomputed/1800.mjs"),
    },
];
