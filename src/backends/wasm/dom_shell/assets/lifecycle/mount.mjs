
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
