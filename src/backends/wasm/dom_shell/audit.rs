//! Diagnostic attribution for the actual, fully optimized staged module.
//! Charge punctuation and unmapped gaps to the preceding mapping. Bytes
//! before the first mapping are counted in the surrounding lifecycle.
use super::*;
use std::collections::BTreeMap;

/// Inspect the actual assembled module, including optional functions.
/// Individual section parsing cannot catch duplicate lexical bindings.
fn module_globals(source: &str) -> std::collections::BTreeSet<String> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed.errors.is_empty() && !parsed.panicked,
        "{:?}",
        parsed.errors
    );
    let checked = oxc_semantic::SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&parsed.program);
    assert!(checked.errors.is_empty(), "{:?}", checked.errors);
    let globals: std::collections::BTreeSet<String> = checked
        .semantic
        .scoping()
        .root_unresolved_references()
        .keys()
        .map(|&s| s.to_owned())
        .collect();
    // Keep this list independent of the emitter. All application helpers
    // and optional feature switches must resolve in the module.
    let allowed = "AbortController Array ArrayBuffer BigInt Boolean CustomEvent DataView Date Error
        Event Headers IntersectionObserver JSON Map Math NaN Number Object Promise RangeError Reflect
        Set String Symbol TextDecoder TextEncoder TypeError URL URLSearchParams Uint32Array Uint8Array
        WeakMap WeakSet WebAssembly clearInterval clearTimeout crypto decodeURIComponent document
        encodeURIComponent globalThis history location navigator parseInt performance queueMicrotask
        sessionStorage setInterval setTimeout structuredClone undefined window";
    let unexpected: Vec<_> = globals
        .iter()
        .filter(|s| !allowed.split_whitespace().any(|a| a == s.as_str()))
        .collect();
    assert!(
        unexpected.is_empty(),
        "unexpected module globals: {unexpected:?}"
    );
    globals
}

#[test]
fn staged_module_globals() {
    for mask in [0x1000, 0x1800, 0x1200, 0x1400, 0x3fff, 0x5000, 0x7fff] {
        let source = emit_isolated_variant(DomShellFeatures::from_bitmask(mask), true);
        assert!(!source.contains("broker_admit_replay_entry"));
        assert!(!source.contains("broker_replay_input_ptr"));
        assert!(!source.contains("actorTelemetryByIdx"));
        assert!(source.contains("broker_register_host_operations"));
        assert_eq!(source.contains(host::HYDRATION), mask & 0x800 != 0);
        assert_eq!(source.contains(host::NETWORK), mask & 0x600 != 0);
        assert_eq!(source.contains(core::CSR_LISTENERS), mask & 0x800 == 0);
        assert_eq!(source.contains(core::MOUNT_LISTENERS), mask & 0x800 != 0);
        for (flag, driver, staged, immediate) in [
            (0x600, "direct", caps::STAGED_RESPONSE, caps::MOUNT_RESPONSE),
            (
                0x200,
                "confined",
                caps::STAGED_WASM_CAPS,
                caps::MOUNT_WASM_CAPS,
            ),
            (0x400, "trusted", caps::STAGED_JS_CAPS, caps::MOUNT_JS_CAPS),
        ] {
            assert_eq!(source.contains(staged), mask & flag != 0);
            assert!(!source.contains(immediate));
            assert!(!source.contains(caps::IMMEDIATE_FAILURE));
            assert!(!source.contains(caps::IMMEDIATE_HTTP));
            for decision in [
                "unknown_completion",
                "isMutation",
                "dispatched",
                "hadPriorNonRefusedDispatch",
            ] {
                assert!(!staged.contains(decision), "{decision} in {driver} driver");
            }
        }
        for removed in [
            "hostOpDeclaredGrants",
            "hostOpApprovedGrants",
            "hostOpGrantSlotMap",
            "classifyReplayHostAdapter",
            "broker_init_host_grants",
            "broker_validate_slot_table",
            "broker_hydration_state",
            "checkContiguousBatch",
            "seenBatches",
            "adoptSynthIdCounters",
        ] {
            assert!(!source.contains(removed), "{removed} in staged shell");
        }
        if mask & 0x800 != 0 {
            assert_eq!(source.matches("function serializeAdoptSubtree(").count(), 1);
            assert!(source.contains("if(strict)block.widths=planReplay(slot,block)"));
            assert!(source.contains("slot.binding,READ_REPLAY,w.out()"));
            let latch = source
                .find("const overflow=preHydrateJournal.overflowed(rootEl);")
                .unwrap();
            let drain = source
                .find("const edits=preHydrateJournal.takeEdits(rootEl);")
                .unwrap();
            let admit = source
                .find("checkEditSnapshot(step,3,edits,overflow)")
                .unwrap();
            assert!(latch < drain && drain < admit);
            assert!(!source.contains("validateStrictReplayEffectEntry"));
            assert!(!source.contains("queueStrictEvent("));
            assert!(!source.contains("brokerAdmitReplayEffect"));
            assert!(!source.contains("deliverReplayEntryForActor"));
            assert!(!source.contains("callBrokerReplay("));
            assert!(!source.contains("brokerAdmitReplayStoreUpdate"));
            assert!(!source.contains("deliverStoreUpdateBatchToSlot"));
        }
        let globals = module_globals(&source);
        let minified = minify_source(&source, true, true);
        assert!(module_globals(&minified).is_subset(&globals), "{mask:04x}");
    }
}

#[cfg(feature = "wasm-validate")]
#[test]
#[ignore = "all isolated masks, including two independent minifications per distinct loader and feature set"]
fn staged_all_mask_cache_parity() {
    // Eight independent kernel features including preview, six lazy adapter bits.
    // Derive groups from the mask layout without calling the cache.
    let mut visited = std::collections::BTreeSet::new();
    let mut shapes = 0;
    for kernel in 0..256 {
        for lazy in [false, true] {
            let key = 0x1000 | ((kernel & 127) << 5) | ((kernel & 128) << 7) | u16::from(lazy);
            let canonical = DomShellFeatures::from_bitmask(key);
            let raw = emit_isolated_variant(canonical, true);
            let globals = module_globals(&raw);
            let fresh = minify_source(&raw, true, true);
            assert!(fresh.len() < raw.len(), "{key:04x}");
            assert!(module_globals(&fresh).is_subset(&globals), "{key:04x}");
            let digest = crate::artifacts::digest(fresh.as_bytes());
            for adapter in if lazy { 1..64 } else { 0..1 } {
                let mask = (key & !1) | (adapter & 31) | ((adapter & 32) << 8);
                assert!(visited.insert(mask));
                let features = DomShellFeatures::from_bitmask(mask);
                assert_eq!(features.bitmask(), mask);
                assert_eq!(features.staged_cache_key(), key);
                assert!(
                    emit_isolated_variant(features, true) == raw,
                    "raw {mask:04x}"
                );
                let cached = staged_shell(features, true);
                assert!(cached.source == fresh, "minified {mask:04x}");
                assert_eq!(cached.sha256, digest, "pin {mask:04x}");
            }
            shapes += 1;
        }
    }
    assert_eq!((visited.len(), shapes), (16384, 512));
}

/// Count source lines before minification, including nested declarations.
/// The outer mount and closures are reviewable even when the formatter
/// emits the entire built module on one line.
pub(super) fn review_functions(mask: u16, source: &str) {
    use oxc_ast::AstKind;
    use oxc_ast_visit::Visit;

    struct Review {
        lines: Vec<usize>,
        total: usize,
        long: Vec<(usize, String, usize)>,
    }
    impl<'a> Visit<'a> for Review {
        fn enter_node(&mut self, kind: AstKind<'a>) {
            let (span, name) = match kind {
                AstKind::Function(f) => (
                    f.span,
                    f.id.as_ref().map_or("anonymous", |id| id.name.as_str()),
                ),
                AstKind::ArrowFunctionExpression(f) => (f.span, "arrow"),
                _ => return,
            };
            self.total += 1;
            let start = self.lines.partition_point(|&i| i <= span.start as usize);
            let end = self.lines.partition_point(|&i| i < span.end as usize);
            let count = end - start + 1;
            if count > 150 {
                self.long.push((start, name.to_owned(), count));
            }
        }
    }
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    assert!(parsed.errors.is_empty() && !parsed.panicked);
    let mut review = Review {
        lines: std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| i + 1))
            .collect(),
        total: 0,
        long: Vec::new(),
    };
    review.visit_program(&parsed.program);
    assert!(review.total > 0);
    println!(
        "staged {mask:04x} functions={} over 150 (start, name, lines) {:?}",
        review.total, review.long
    );
}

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
    let disabled = |mask| {
        let mut names = String::new();
        bind_absent_host_features(&mut names, DomShellFeatures::from_bitmask(mask));
        names
    };
    let csr_disabled = disabled(0x1000);
    let ssr_disabled = disabled(0x1800);
    for line in csr.lines().filter(|s| !s.trim().is_empty()) {
        if matches!(
            line.trim(),
            "if (confirmReplay) throw new Error('SSR hydration unavailable');"
                | "mountCsrFresh();"
                | "function releaseHydrationResources(){}"
        ) || include_str!("assets/core/csr_listeners.mjs")
            .lines()
            .any(|s| s == line)
            || (csr_disabled.lines().any(|s| s == line) && !ssr_disabled.lines().any(|s| s == line))
        {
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
    let mut disabled = String::new();
    bind_absent_host_features(&mut disabled, DomShellFeatures::from_bitmask(0x1000));
    for (name, section) in [
        ("runtime helpers", core::runtime_helpers(false, true)),
        ("runtime helpers", core::TOP_LEVEL_PER_ACTOR_HELPERS),
        ("runtime helpers", caps::TOP_LEVEL_SHA256),
        ("event writers", &writers),
        ("WHST bridge", &bridge),
        ("loader", &disabled),
        ("loader", loader::STAGED_CONFIG),
        ("loader", loader::STAGED_ISOLATION),
        ("loader", loader::OVERRIDES),
        ("loader", loader::STATE),
        ("loader", loader::PINNED),
        ("loader", loader::INSTANTIATE),
        ("loader", loader::VALIDATE_PINNED),
        ("runtime helpers", core::staged_validation()),
        ("runtime helpers", core::STAGED_SLICE_VALIDATION),
        ("browser DOM", core::STAGED_DOM_HELPERS),
        ("browser DOM", core::NAMED_SLOTS),
        ("browser DOM", core::MOUNT_POPOVERS),
        ("adapters", core::MOUNT_HOST_VIEW_OPEN),
        ("adapters", core::NO_LAZY),
        ("adapters", core::NO_LAZY_CONFIG),
        ("events", events::STAGED_CAPTURE),
        ("events", core::CSR_LISTENERS),
        ("events", core::MOUNT_JSON_EVENTS),
        ("broker and grants", core::CSR_BROKER_HELPERS),
        ("broker and grants", registration::LOCAL),
        ("broker and grants", registration::STAGED),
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
