//! One mount scope per emitted ES module. Keep the order of initialization,
//! publication, failed startup and final disposal visible in one place.
//! Each input section consists only of complete declarations or statements.
use super::DomShellFeatures;
use std::fmt::Write;

pub(super) fn mount(
    mut module: String,
    features: DomShellFeatures,
    setup: &str,
    handlers: &str,
    boot: &str,
    cleanup: &str,
    stats: &str,
) -> String {
    let confirmation = if features.has_hydration {
        include_str!("assets/lifecycle/require_ssr.mjs")
    } else {
        include_str!("assets/lifecycle/require_csr.mjs")
    };
    let optional = optional_cleanup(features);
    write!(
        module,
        include_str!("assets/lifecycle/mount.mjs"),
        confirmation = confirmation,
        setup = setup,
        handlers = handlers,
        boot = boot,
        cleanup = cleanup,
        optional = optional,
        stats = stats,
        RELEASE = RELEASE
    )
    .expect("write mount into a String");
    module
}

fn optional_cleanup(features: DomShellFeatures) -> String {
    let mut out = String::new();
    out.push_str(if features.has_hydration {
        include_str!("assets/lifecycle/release_hydration.mjs")
    } else {
        include_str!("assets/absent/release_hydration.mjs")
    });
    out.push_str(if features.has_history {
        include_str!("assets/lifecycle/release_history.mjs")
    } else {
        include_str!("assets/absent/release_history.mjs")
    });
    out.push_str(if features.has_wasm_caps {
        include_str!("assets/lifecycle/release_capabilities.mjs")
    } else {
        include_str!("assets/absent/release_capabilities.mjs")
    });
    out
}

pub(super) fn isolated_cleanup(staged: bool) -> String {
    let release_telemetry = if staged {
        ""
    } else {
        include_str!("assets/lifecycle/release_telemetry.mjs")
    };
    format!(
        include_str!("assets/lifecycle/isolated_cleanup.mjs"),
        reset_dom = if staged {
            ""
        } else {
            include_str!("assets/lifecycle/immediate_unmount_reset.mjs")
        },
        release_telemetry = release_telemetry
    )
}

pub(super) const STAGED_STATS: &str = include_str!("assets/lifecycle/staged_stats.mjs");

pub(super) const ISOLATED_STATS: &str = include_str!("assets/lifecycle/isolated_stats.mjs");

const RELEASE: &str = include_str!("assets/lifecycle/release.mjs");
