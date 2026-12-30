
  const stats = {
    ready: false,
    disposed: false,
    hydrated: false,
    hydrationFallback: false,
    staleContext: false,
    ...isolationStats,
    error: null,
    actorWasmBytes: totalActorWasmBytes,
    brokerWasmBytes: brokerLoaded.bytesLen,
    wirBytes: totalWirBytes,
    eventCount: 0,
    syncPreventCount: 0,
    controlledInputWrites: 0,
    patchTotal: 0,
    frameApplyCount: 0,
    domCommitCount: 0,
    reconcileCount: 0,
    brokerSteps: 0,
    dispatches: 0,
    blockedAttacks: 0,
    wasmCapCalls: 0,
    jsCapCalls: 0,
    directBrokerCalls: 0,
    streamItems: 0,
    digestRejections: 0,
    importRejections: 0,
    dataOnlyRejections: 0,
    wasmCapPreloaded: 0,
    brokerCancelledCount: 0,
    brokerDisposed: false,
    wfrmValidatedFrames: 0,
    wfrmRejectedFrames: 0,
    adoptedSubtrees: 0,
    brokerAdmittedHostOps: 0,
    brokerValidatedCredentials: 0,
    brokerAdmittedCapPins: 0,
    lazyAdaptersLoaded: 0,
    adapterLoadFailures: 0,
    brokerAdmittedReplayEntries: 0,
    inFlight: 0,
    telemetry: [0, 0, 0, 0, 0, 0, 0],
    lastErrors: [],
  };

  const actorTelemetryByIdx = new Map();
  const onFrameCommitHook = typeof hostEnv.onFrameCommit === 'function' ? hostEnv.onFrameCommit : null;
  const actorApiSlots = new Map();
  let brokerDisposed = false;
  let domSlotsInitialized = false;
  const liveBrokerCalls = new Map();
  let lastDisp = null;
  let activeNativeEvent = null;

  const nodes = new Map();
  const actorRoots = new Map();
  const layoutSlots = new Map();
  const hostSurfaceSlots = new Map();
  const hostSurfaceElements = new Set();
  const slotOwners = new Map();
  const listeners = new Map();
  const nodeListeners = new Map();
  const pendingListeners = new Map();
  const pendingCompositionEls = new Map();
  const pendingAuxBindings = new Map();
  const inFlightCtrl = new Map();
  const timers = new Map();
  const hostViews = new Map();
  const shellDomAbort = new AbortController();
  let strictHydrationHold = false;
  let hydrationGateActive = false;
  let hydrationGateHold = false;
  const MAX_PENDING_STRICT_EVENTS = 256;
  const MAX_PENDING_STRICT_BYTES = 65536;
  const deferredHostViewSyncs = [];
  const deferredImgNotifies = [];
  const pendingDomActivations = [];
  const pendingStrictEvents = [];
  let pendingStrictBytes = 0;
  let pendingStrictOverflowReason = null;
  let pendingStrictHistoryNotify = false;
  const strictHydrateCommentSwaps = [];
  const strictSwapRollbacks = [];
  let preserveDomOnUnmount = false;
