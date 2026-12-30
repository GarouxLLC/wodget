//! Diagnostic attribution for the actual, fully optimized staged module.
//! Charge punctuation and unmapped gaps to the preceding mapping. Bytes
//! before the first mapping are counted in the surrounding lifecycle.
use super::*;
use std::collections::BTreeMap;

fn without_generated(source: &str) -> String {
    let codec = host::codec();
    let (prefix, tail) = codec.split_once("const decoder =").unwrap();
    let suffix = tail.lines().last().unwrap();
    source
        .replacen(prefix, "", 1)
        .replacen(suffix, "", 1)
        .replacen(&events::writers(), "", 1)
}

pub(super) fn count(raw: &str) -> (usize, usize) {
    let handwritten = without_generated(raw);
    let n = handwritten.lines().filter(|l| !l.trim().is_empty()).count();
    (n, raw.len() - handwritten.len())
}

pub(super) fn union() {
    let staged = |mask| {
        without_generated(&emit_isolated_variant(
            DomShellFeatures::from_bitmask(mask),
            true,
        ))
    };
    let csr = staged(0x1000);
    let ssr = staged(0x1800);
    // Check each shared source line in order, preserving identical lines
    // from different declarations. Avoid a set which deduplicates all braces.
    let mut common = ssr.lines();
    let mut extra = 0;
    for line in csr.lines().filter(|s| !s.trim().is_empty()) {
        if matches!(
            line.trim(),
            "if (confirmReplay) throw new Error('SSR hydration unavailable');"
                | "mountCsrFresh();"
                | "function releaseHydrationResources(){}"
        ) {
            extra += 1;
        } else {
            assert!(common.any(|s| s == line), "unclassified CSR line {line}");
        }
    }
    println!(
        "staged handwritten union {} ({} CSR-only)",
        ssr.lines().filter(|s| !s.trim().is_empty()).count() + extra,
        extra
    );
}

pub(super) fn attribution(raw: &str, min: &str) {
    let mut labels = vec!["lifecycle and shared state"; raw.lines().count() + 1];
    let writers = events::writers();
    let bridge = host::codec();
    for (name, section) in [
        ("runtime helpers", core::TOP_LEVEL_CORE),
        ("runtime helpers", core::TOP_LEVEL_PER_ACTOR_HELPERS),
        ("runtime helpers", caps::TOP_LEVEL_SHA256),
        ("event writers", &writers),
        ("WHST bridge", &bridge),
        ("loader", loader::CONFIG),
        ("loader", loader::ISOLATED),
        ("browser DOM", core::MOUNT_DOM_HELPERS),
        ("browser DOM", core::MOUNT_POPOVERS),
        ("adapters", core::MOUNT_HOST_VIEW_OPEN),
        ("adapters", core::NO_LAZY),
        ("adapters", core::NO_LAZY_CONFIG),
        ("events", events::CAPTURE),
        ("events", core::MOUNT_LISTENERS),
        ("events", core::MOUNT_JSON_EVENTS),
        ("broker and grants", core::MOUNT_BROKER_HELPERS),
        ("broker and grants", registration::LOCAL),
        ("broker and grants", registration::COMMON),
        ("broker and grants", core::MOUNT_BROKER_INIT_RELAYS),
        ("wire and probes", core::LOCAL_ONLY),
        ("wire and probes", core::AMBIENT_PROBE),
        ("session", staged::SESSION),
        ("relay", staged::RELAYS),
        ("effects", staged::EFFECTS),
        ("DOM executor", staged::APPLY),
    ] {
        let section = section.trim();
        let pos = raw
            .find(section)
            .unwrap_or_else(|| panic!("missing {name}"));
        let first = raw[..pos].bytes().filter(|&b| b == b'\n').count();
        labels[first..first + section.lines().count()].fill(name);
    }
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, raw, oxc_span::SourceType::mjs()).parse();
    assert!(parsed.errors.is_empty());
    let mut program = parsed.program;
    let opt = oxc_minifier::Minifier::new(minifier_options(true)).build(&allocator, &mut program);
    let mut options = oxc_codegen::CodegenOptions::minify();
    options.source_map_path = Some("dom-shell.mjs".into());
    let output = oxc_codegen::Codegen::new()
        .with_options(options)
        .with_scoping(opt.scoping)
        .build(&program);
    assert!(output.code == min);
    assert_eq!(min.lines().count(), 1);
    // Source map offsets are UTF-16 columns. The audit counts UTF-8 bytes.
    let mut columns = Vec::new();
    for (i, c) in min.char_indices() {
        columns.extend(std::iter::repeat_n(i, c.len_utf16()));
    }
    columns.push(min.len());
    let mut charged = BTreeMap::<&str, usize>::new();
    let mut start = 0;
    let mut label = "lifecycle and shared state";
    for token in output.map.unwrap().get_tokens() {
        assert_eq!(token.get_dst_line(), 0);
        let end = columns[token.get_dst_col() as usize];
        *charged.entry(label).or_default() += end - start;
        start = end;
        label = labels[token.get_src_line() as usize];
    }
    *charged.entry(label).or_default() += min.len() - start;
    assert_eq!(charged.values().sum::<usize>(), min.len());
    println!("0x1000 source map bytes {charged:?}");
}
