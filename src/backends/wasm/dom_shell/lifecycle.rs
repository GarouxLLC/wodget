//! One mount scope per emitted ES module. Keep the order of initialization,
//! publication, failed startup and final disposal visible in one place.
//! Each input section consists only of complete declarations or statements.
use super::{DomShellFeatures, loader};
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
        "  if (confirmReplay && !(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true')) {\n    throw new Error('SSR document required');\n  }\n"
    } else {
        "  if (confirmReplay) throw new Error('SSR hydration unavailable');\n"
    };
    let config = loader::CONFIG;
    let optional = optional_cleanup(features);
    write!(module,r#"
/**
 * Mounts a Wodget WebAssembly actor bundle into `rootEl` with optional injected
 * WASM capabilities, injected JS capabilities, transport, session, and history.
 */
export async function mount(rootEl, hostEnv = {{}}) {{
  if (!rootEl) throw new Error('mount() requires a target DOM root element');
  if (mountedRoots.has(rootEl)) {{
    throw new Error('WODGET_ALREADY_MOUNTED: target root element already has an active mount');
  }}
  mountedRoots.add(rootEl);
  let mountCommitted = false;
  let mountAborted = false;
  let unmountStarted = false;
  let finalDisposedStats = null;
  let disposeOnMountError = null;
  try {{
  const rawConfirmReplay = hostEnv ? hostEnv.confirmReplay : undefined;
  if (rawConfirmReplay !== undefined && rawConfirmReplay !== null && typeof rawConfirmReplay !== 'function') {{
    throw new TypeError('SSR confirmReplay must be a function');
  }}
  const confirmReplay = rawConfirmReplay ?? null;
{confirmation}{config}{setup}{handlers}{boot}  await waitForPendingAdapters();
  stats.ready = true;
{cleanup}{optional}{stats}{RELEASE}  preserveDomOnUnmount = false;
  mountCommitted = true;
  disposeOnMountError = null;
  return createDetachedAppHandle({{
    dispose: unmount,
    snapshotDisposedStats: () => finalDisposedStats || cloneDetachedStats(buildStatsSnapshot(true)),
    getStats: () => buildStatsSnapshot(false),
    testUnauthorizedFetch,
    testCrossActorCall,
    testReplayAttack,
    testAmbientAttack: runAmbient,
  }});
  }} catch (mountErr) {{
    mountAborted = true;
    if (!mountCommitted) {{
      if (disposeOnMountError) {{
        try {{ disposeOnMountError(); }} catch {{}}
      }}
      disposeOnMountError = null;
      mountedRoots.delete(rootEl);
    }}
    throw mountErr;
  }}
}}

// Standalone auto-boot when loaded by index.html with data-wodget-autostart="true".
if (typeof document !== 'undefined' && document.documentElement && document.documentElement.dataset.wodgetAutostart === 'true') {{
  const manifestUrl = document.documentElement.dataset.wodgetManifest || './manifest.json';
  const root = document.getElementById('app');
  if (root) {{
    mount(root, {{ config: manifestUrl, disableAmbientFetch: true }})
      .then((handle) => {{
        document.documentElement.dataset.ready = 'true';
        globalThis.__WODGET_WASM__ = handle;
      }})
      .catch((err) => {{
        document.documentElement.dataset.ready = 'false';
        root.textContent = `Wodget WASM mount error: ${{String(err && err.message || err)}}`;
      }});
  }}
}}
"#).expect("write mount into a String");
    module
}

fn optional_cleanup(features: DomShellFeatures) -> String {
    let mut out = String::new();
    out.push_str(if features.has_hydration {
        r#"
  function releaseHydrationResources(){
    try { endFallbackRecovery(); } catch {}
    try { preHydrateJournal.clearRoot(rootEl); } catch {}
  }
"#
    } else {
        "  function releaseHydrationResources(){}\n"
    });
    out.push_str(if features.has_history {
        r#"
  function releaseHistoryResources(){
    try { window.removeEventListener('popstate', onPopState); } catch {}
    try { historyWatchers.clear(); } catch {}
    try { navGuards.clear(); } catch {}
  }
"#
    } else {
        "  function releaseHistoryResources(){}\n"
    });
    out.push_str(if features.has_wasm_caps {
        r#"
  function releaseCapabilityResources(){
    try { preloadedWasmCaps.clear(); compiledWasmCaps.clear(); } catch {}
  }
"#
    } else {
        "  function releaseCapabilityResources(){}\n"
    });
    out
}

pub(super) const ISOLATED_CLEANUP: &str = r#"
  function clearMountReferences() {
    for (let i = 0; i < actorSlots.length; i++) {
      const slot = actorSlots[i];
      if (!slot) continue;
      slot.ex = null;
      slot.mem = null;
      slot.mod = null;
      slot.wirBytes = null;
      slot.nodes.clear();
      clearFrameState(slot);
      slot.listeners.clear();
      slot.nodeListeners.clear();
      slot.hostViews.clear();
    }
    actorSlots.length = 0;
    actorEx = null;
    aMem = null;
    brokerEx = null;
    bMem = null;
    actorLoaded = null;
    brokerLoaded = null;
    wirBytes = null;
    lastDisp = null;
    activeNativeEvent = null;
    disposeOnMountError = null;
    actorTelemetryByIdx.clear();
    originToId.clear();
    idToOrigin.clear();
    actorGrantMap.clear();
  }

  function unmount() {
    if (unmountStarted || stats.disposed) return;
    unmountStarted = true;
    mountAborted = true;
    stats.disposed = true;
    try { discardStrictHydrationHold(); } catch {}
    try {
      if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
        globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
      }
    } catch {}
    try { shellDomAbort.abort(); } catch {}
    for (const effectId of Array.from(liveBrokerCalls.keys())) { try { cancelBrokerEffect(effectId); } catch {} }
    liveBrokerCalls.clear();
    for (const slot of actorSlots) {
      for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
      slot.hostViews.clear();
    }
    for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    hostViews.clear();
    for (const slot of actorSlots) {
      try { removeAllDomListeners(slot.nodes, slot.listeners); } catch {}
      if (preserveDomOnUnmount) { try { clearNodeShellProps(slot.nodes); } catch {} }
      if (slot.ex && typeof slot.ex.actor_dispose === 'function') try { slot.ex.actor_dispose(); } catch {}
      try { brokerResetActorDom(slot.idx); } catch {}
      try { brokerRetireActor(slot.idx); } catch {}
      slot.nodes.clear();
      clearFrameState(slot);
      slot.listeners.clear();
      slot.nodeListeners.clear();
      slot.wirBytes = null;
    }
    wirBytes = null;
    clearAllEffects();
    if(typeof clearRelayState==='function')clearRelayState();
    try { brokerDispose(); } catch {}
    try { cancelDragSession(); } catch {}
    dragAdapter = null;
    dragAdapterLoading = false;
    pendingDragBindings.length = 0;
    lazyAdapterPromises.clear();
    lazyAdapterRetrySeq.clear();
    pendingAdapterLoads.clear();
    mountAdapterError = null;
    actorApiSlots.clear();
    releaseHydrationResources();
    releaseHistoryResources();
    releaseCapabilityResources();
    releaseMountResources();
  }
"#;

pub(super) const ISOLATED_STATS: &str = r#"  function actorStats(isDisposedSnapshot) {
    return {
      actorMemoryBytes: isDisposedSnapshot
        ? 0
        : actorSlots.reduce((sum, s) => sum + (s.mem ? s.mem.buffer.byteLength : 0), 0),
      ...(() => {
        let vdomLive = 0, actSum = 0, renSum = 0, comSum = 0;
        if (actorTelemetryByIdx.size > 0) {
          for (const t of actorTelemetryByIdx.values()) {
            vdomLive += t[0];
            actSum += t[4];
            renSum += t[5];
            comSum += t[6];
          }
        } else {
          vdomLive = stats.telemetry[0];
          actSum = stats.telemetry[4];
          renSum = stats.telemetry[5];
          comSum = stats.telemetry[6];
        }
        return {
          vdomNodesLive: isDisposedSnapshot ? 0 : vdomLive,
          actionsTotal: actSum,
          rendersTotal: renSum,
          stateCommitsTotal: comSum,
          trackedNodes: isDisposedSnapshot ? 0 : actorSlots.reduce((sum, s) => sum + s.nodes.size, 0),
          trackedListeners: isDisposedSnapshot ? 0 : actorSlots.reduce((sum, s) => sum + s.listeners.size, 0),
          trackedHostViews: isDisposedSnapshot ? 0 : actorSlots.reduce((sum, s) => sum + s.hostViews.size, 0),
          ...effectStats(isDisposedSnapshot),
        };
      })(),
    };
  }
"#;

const RELEASE: &str = r#"  function releaseMountResources() {
    for (const c of inFlightCtrl.values()) { try { c.abort(); } catch {} }
    inFlightCtrl.clear();
    stats.inFlight = 0;
    for (const t of timers.values()) { try { clearTimeout(t); } catch {} }
    timers.clear();
    openPopovers.clear();
    syncPopoverDismissListeners();
    try { removeAllDomListeners(nodes, listeners); } catch {}
    if (preserveDomOnUnmount) {
      try { clearNodeShellProps(nodes); } catch {}
      for (let i = strictHydrateCommentSwaps.length - 1; i >= 0; i--) {
        const swap = strictHydrateCommentSwaps[i];
        try {
          if (swap && swap.tn && swap.tn.parentNode === swap.parent) {
            swap.parent.replaceChild(swap.comment, swap.tn);
          }
        } catch {}
      }
      for (let i = strictSwapRollbacks.length - 1; i >= 0; i--) {
        const sb = strictSwapRollbacks[i];
        try {
          if (sb && sb.slot && Array.isArray(sb.prevNodes)) {
            sb.slot.replaceChildren(...sb.prevNodes);
          }
          if (sb && sb.tplClone && sb.tplParent) {
            if (sb.tplNext && sb.tplNext.parentNode === sb.tplParent) {
              sb.tplParent.insertBefore(sb.tplClone, sb.tplNext);
            } else {
              sb.tplParent.appendChild(sb.tplClone);
            }
          }
          if (sb && sb.meta && sb.metaParent) {
            if (sb.metaNext && sb.metaNext.parentNode === sb.metaParent) {
              sb.metaParent.insertBefore(sb.meta, sb.metaNext);
            } else {
              sb.metaParent.appendChild(sb.meta);
            }
          }
        } catch {}
      }
    }
    strictHydrateCommentSwaps.length = 0;
    strictSwapRollbacks.length = 0;
    if (!preserveDomOnUnmount) {
      try { rootEl.replaceChildren(); } catch {}
    }
    try { clearHostSurfaceElements(true, preserveDomOnUnmount); } catch {}
    nodes.clear();
    disposeFrameSession();
    actorRoots.clear();
    layoutSlots.clear();
    hostSurfaceSlots.clear();
    hostSurfaceElements.clear();
    slotOwners.clear();
    listeners.clear();
    nodeListeners.clear();
    discardAllPendingListeners();
    mountedRoots.delete(rootEl);
    try {
      finalDisposedStats = cloneDetachedStats(buildStatsSnapshot(true));
    } catch {
      finalDisposedStats = cloneDetachedStats(null);
    }
    clearMountReferences();
  }

  function buildStatsSnapshot(isDisposedSnapshot = false) {
    return {
      ...stats,
      compiledActorJsBytes: 0,
      sesJsBytes: 0,
      ...actorStats(isDisposedSnapshot),
      brokerMemoryBytes: isDisposedSnapshot ? 0 : (bMem ? bMem.buffer.byteLength : 0),
      liveBrokerCalls: isDisposedSnapshot ? 0 : liveBrokerCalls.size,
      inFlightRequests: isDisposedSnapshot ? 0 : inFlightCtrl.size,
      activeTimers: isDisposedSnapshot ? 0 : timers.size,
      stagedListeners: isDisposedSnapshot ? 0 : (pendingListeners.size + pendingCompositionEls.size + pendingAuxBindings.size),
      strictPendingEvents: isDisposedSnapshot ? 0 : pendingStrictEvents.length,
      strictPendingBytes: isDisposedSnapshot ? 0 : pendingStrictBytes,
    };
  }

"#;
