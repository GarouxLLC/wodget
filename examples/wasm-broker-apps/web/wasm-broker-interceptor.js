(() => {
  'use strict';

  // WASM Security Broker Interceptor + Live Telemetry HUD for real compiled Wodget apps.
  //
  // Loaded BEFORE `ses.js` and `app.js`:
  //   1. Snapshots native `globalThis.fetch` once at startup.
  //   2. Replaces `globalThis.fetch` with a verified mediation gate backed by
  //      `fetch_broker_wasm.wasm` (ABI v1, wrapping unmodified `fetch-boundary-checked`).
  //   3. Derives the WASM `Policy` + `Plan`s from the compiled app's real checked
  //      operations (`globalThis.__WODGET_BROKER_CONFIG__`).
  //   4. Calls `nativeFetch()` ONLY at bootstrap (to load the WASM binary) and strictly
  //      AFTER `broker_step(Issue)` returns `Observation::Dispatch` (tag 4).
  //   5. Never invokes WASM during pure UI/DOM events (typing, focus, clicks, keyboard,
  //      split-pane dragging, dialogs, popovers).

  const nativeFetch = globalThis.fetch.bind(globalThis);
  const config = globalThis.__WODGET_BROKER_CONFIG__;
  if (!config) {
    throw new Error('Missing __WODGET_BROKER_CONFIG__ before wasm-broker-interceptor.js');
  }

  const utf8 = new TextEncoder();

  const ORIGIN_SAME = 1;
  const ORIGIN_OTHER = 2;
  const ACTOR_DEFAULT = 1;
  const CHANNEL_PATH = 0;
  const CHANNEL_HEADER = 2;
  const WORK_LIMIT = 500_000;
  const FRAME_ROTATE_THRESHOLD = 200;

  const METHOD_CODES = Object.freeze({
    GET: 0,
    POST: 1,
    PUT: 2,
    PATCH: 3,
    DELETE: 4,
  });

  // ---- Binary Wire Codec (exact ABI v1 match with crates/fetch-broker-wasm/src/wire.rs) ----
  class WireWriter {
    constructor(initialCapacity = 256) {
      this.buf = new Uint8Array(initialCapacity);
      this.len = 0;
    }
    ensure(extra) {
      if (this.len + extra <= this.buf.length) return;
      let next = this.buf.length * 2;
      while (next < this.len + extra) next *= 2;
      const grown = new Uint8Array(next);
      grown.set(this.buf.subarray(0, this.len));
      this.buf = grown;
    }
    u8(v) {
      this.ensure(1);
      this.buf[this.len++] = v & 0xff;
    }
    u32(v) {
      this.ensure(4);
      const view = new DataView(this.buf.buffer, this.buf.byteOffset + this.len, 4);
      view.setUint32(0, v >>> 0, true);
      this.len += 4;
    }
    bool(v) {
      this.u8(v ? 1 : 0);
    }
    bytes(arr) {
      const src = arr instanceof Uint8Array ? arr : new Uint8Array(arr);
      this.u32(src.length);
      this.ensure(src.length);
      this.buf.set(src, this.len);
      this.len += src.length;
    }
    grant(g) {
      this.u32(g.actor);
      this.u32(g.capability);
      this.u32(g.binding);
      this.u32(g.export);
      this.u32(g.plan);
      this.u8(g.kind);
    }
    policy(p) {
      this.u32(p.declared.length);
      for (const g of p.declared) this.grant(g);
      this.u32(p.approved.length);
      for (const g of p.approved) this.grant(g);
    }
    fieldRule(r) {
      this.u32(r.name);
      this.u8(r.channel);
      this.u32(r.max_bytes);
      if (r.fixed !== null && r.fixed !== undefined) {
        this.u8(1);
        this.bytes(r.fixed);
      } else {
        this.u8(0);
      }
    }
    plan(pl) {
      this.u32(pl.origin);
      this.u8(pl.method);
      this.u8(pl.credentials);
      this.u32(pl.request_bytes);
      this.u32(pl.fields.length);
      for (const r of pl.fields) this.fieldRule(r);
    }
    field(f) {
      this.u32(f.name);
      this.u8(f.channel);
      this.bytes(f.value);
    }
    request(req) {
      this.u32(req.origin);
      this.u8(req.method);
      this.u8(req.credentials);
      this.u32(req.fields.length);
      for (const f of req.fields) this.field(f);
      this.bool(req.has_body);
      this.bytes(req.body);
    }
    owner(o) {
      if (o.kind === 'Host') {
        this.u8(0);
      } else if (o.kind === 'Actor') {
        this.u8(1);
        this.u32(o.actor);
        this.u32(o.instance);
        this.u32(o.generation);
      } else if (o.kind === 'Adapter') {
        this.u8(2);
        this.grant(o.grant);
        this.u32(o.instance);
        this.u32(o.generation);
        this.u32(o.invocation);
      } else {
        throw new Error(`unknown owner kind: ${o.kind}`);
      }
    }
    handle(h) {
      if (h.kind === 'ActorApi') {
        this.u8(0);
        this.u32(h.actor);
        this.u32(h.instance);
        this.u32(h.generation);
      } else if (h.kind === 'Transport') {
        this.u8(1);
        this.grant(h.grant);
        this.u32(h.instance);
        this.u32(h.generation);
        this.u32(h.invocation);
      } else if (h.kind === 'NativeFetch') {
        this.u8(2);
      } else if (h.kind === 'BrowserGlobal') {
        this.u8(3);
      } else if (h.kind === 'Evaluator') {
        this.u8(4);
      } else {
        throw new Error(`unknown handle kind: ${h.kind}`);
      }
    }
    atom(a) {
      if (a.kind === 'Data') {
        this.u8(0);
      } else if (a.kind === 'Callable') {
        this.u8(1);
        this.handle(a.handle);
      } else {
        throw new Error(`unknown atom kind: ${a.kind}`);
      }
    }
    atoms(list) {
      this.u32(list.length);
      for (const a of list) this.atom(a);
    }
    effect(e) {
      if (e.kind === 'Pure') {
        this.u8(0);
      } else if (e.kind === 'Invoke') {
        this.u8(1);
        this.grant(e.grant);
        this.u32(e.declared_slot);
        this.u32(e.approved_slot);
      } else if (e.kind === 'Ambient') {
        this.u8(2);
      } else if (e.kind === 'Unknown') {
        this.u8(3);
      } else {
        throw new Error(`unknown effect kind: ${e.kind}`);
      }
    }
    command(c) {
      switch (c.kind) {
        case 'Enter':
          this.u8(0);
          break;
        case 'Call':
          this.u8(1);
          this.u32(c.api);
          this.grant(c.grant);
          this.u32(c.declared_slot);
          this.u32(c.approved_slot);
          this.atoms(c.arguments);
          break;
        case 'Issue':
          this.u8(2);
          this.u32(c.handle);
          this.u32(c.invocation);
          this.u32(c.declared_slot);
          this.u32(c.approved_slot);
          this.request(c.request);
          break;
        case 'Return':
          this.u8(3);
          this.u32(c.invocation);
          this.atoms(c.value);
          break;
        case 'Deliver':
          this.u8(4);
          this.u32(c.invocation);
          this.atoms(c.value);
          break;
        case 'Capture':
          this.u8(5);
          this.u32(c.sources.length);
          for (const s of c.sources) this.u32(s);
          break;
        case 'Cancel':
          this.u8(6);
          this.u32(c.invocation);
          break;
        case 'Dispose':
          this.u8(7);
          break;
        case 'ReplaceGeneration':
          this.u8(8);
          break;
        case 'Ambient':
          this.u8(9);
          break;
        default:
          throw new Error(`unknown command kind: ${c.kind}`);
      }
    }
    frame(f) {
      this.owner(f.caller);
      this.command(f.command);
    }
    finish() {
      return this.buf.subarray(0, this.len);
    }
  }

  class WireReader {
    constructor(view, offset = 0) {
      this.view = view;
      this.offset = offset;
    }
    u8() {
      const v = this.view.getUint8(this.offset);
      this.offset += 1;
      return v;
    }
    u32() {
      const v = this.view.getUint32(this.offset, true);
      this.offset += 4;
      return v;
    }
    bool() {
      return this.u8() !== 0;
    }
    grant() {
      return {
        actor: this.u32(),
        capability: this.u32(),
        binding: this.u32(),
        export: this.u32(),
        plan: this.u32(),
        kind: this.u8(),
      };
    }
    invocation() {
      return {
        grant: this.grant(),
        instance: this.u32(),
        generation: this.u32(),
        invocation: this.u32(),
        created_step: this.u32(),
        live: this.bool(),
        issued: this.bool(),
      };
    }
    observation() {
      const tag = this.u8();
      switch (tag) {
        case 0: return { tag: 'Denied', code: 0 };
        case 1: return { tag: 'Incomplete', code: 1 };
        case 2: return { tag: 'Value', code: 2, slot: this.u32() };
        case 3: return { tag: 'Opened', code: 3, call: this.invocation(), slot: this.u32() };
        case 4: return {
          tag: 'Dispatch',
          code: 4,
          call: this.invocation(),
          instance: this.u32(),
          generation: this.u32(),
          alive: this.bool(),
        };
        case 5: return { tag: 'Returned', code: 5, invocation: this.u32() };
        case 6: return { tag: 'Delivered', code: 6, invocation: this.u32() };
        case 7: return { tag: 'Cancelled', code: 7, invocation: this.u32() };
        case 8: return { tag: 'Disposed', code: 8 };
        case 9: return { tag: 'Replaced', code: 9 };
        default: throw new Error(`unknown observation tag: ${tag}`);
      }
    }
  }

  // ---- Telemetry & Broker State ----
  const state = {
    ready: false,
    error: null,
    wasmBytes: 0,
    abiVersion: 0,
    planCheckAccepted: false,
    uiEventsCount: 0,
    wasmCallsDuringUi: 0,
    wasmCallsTotal: 0,
    wasmStepCount: 0,
    wasmDispatches: 0,
    blockedAttacks: 0,
    traceRotations: 0,
    stepLatenciesUs: [],
    logs: [],
    drawerOpen: true,
    inUiEventDepth: 0,
  };

  let broker = null;
  let instanceId = 1;
  let generation = 0;
  let actorApiSlot = null;
  let inFlightCount = 0;
  let lastDispatched = null;

  // Derived Policy + Plans built directly from compiled app config.routes.
  const derivedPolicy = {
    declared: config.routes.map((r) => r.grant),
    approved: config.routes.map((r) => r.grant),
  };

  const derivedPlans = config.routes.map((r) => ({
    origin: r.plan.origin,
    method: r.plan.method,
    credentials: r.plan.credentials,
    request_bytes: r.plan.request_bytes,
    fields: r.plan.fields.map((f) => ({
      name: f.name,
      channel: f.channel,
      max_bytes: f.max_bytes,
      fixed: f.fixed !== null && f.fixed !== undefined ? utf8.encode(f.fixed) : null,
    })),
  }));

  const routeIndex = new Map();
  for (const r of config.routes) {
    routeIndex.set(`${r.method}:${r.path}`, r);
  }

  class WasmBrokerClient {
    constructor(instance, wasmByteLength) {
      this.exports = instance.exports;
      this.wasmByteLength = wasmByteLength;
      this.abiVersion = this.exports.broker_abi_version() >>> 0;
      if (this.abiVersion !== 1) {
        throw new Error(`unsupported broker ABI version: ${this.abiVersion}`);
      }
    }

    _invoke(fnName, payloadBytes) {
      state.wasmCallsTotal += 1;
      if (state.inUiEventDepth > 0) {
        state.wasmCallsDuringUi += 1;
      }
      const t0 = performance.now();
      const ptr = this.exports.broker_input_ptr(payloadBytes.length) >>> 0;
      if (payloadBytes.length > 0 && ptr === 0) {
        throw new Error(`${fnName}: broker_input_ptr allocation failed`);
      }
      if (payloadBytes.length > 0) {
        new Uint8Array(this.exports.memory.buffer, ptr, payloadBytes.length).set(payloadBytes);
      }
      const rc = this.exports[fnName](payloadBytes.length);
      const outPtr = this.exports.broker_output_ptr() >>> 0;
      const outLen = this.exports.broker_output_len() >>> 0;
      const outCopy = new Uint8Array(outLen);
      if (outLen > 0) {
        outCopy.set(new Uint8Array(this.exports.memory.buffer, outPtr, outLen));
      }
      const elapsedUs = (performance.now() - t0) * 1000;
      return { rc, outBytes: outCopy, elapsedUs };
    }

    frameCount() {
      return this.exports.broker_frame_count() >>> 0;
    }

    reset() {
      const rc = this.exports.broker_reset();
      if (rc !== 0) throw new Error(`broker_reset failed with rc=${rc}`);
    }

    init(instId, gen, workLimit, policy, plans) {
      const w = new WireWriter(1024);
      w.u32(instId);
      w.u32(gen);
      w.u32(workLimit);
      w.policy(policy);
      w.u32(plans.length);
      for (const p of plans) w.plan(p);
      const res = this._invoke('broker_init', w.finish());
      if (res.rc !== 0) throw new Error(`broker_init failed with rc=${res.rc}`);
      return res;
    }

    checkPlan(limit, effects) {
      const w = new WireWriter(512);
      w.u32(limit);
      w.u32(effects.length);
      for (const e of effects) w.effect(e);
      const res = this._invoke('broker_check_plan', w.finish());
      if (res.rc < 0) throw new Error(`broker_check_plan error rc=${res.rc}`);
      return res;
    }

    step(frame) {
      const w = new WireWriter(512);
      w.frame(frame);
      const res = this._invoke('broker_step', w.finish());
      if (res.rc < 0) throw new Error(`broker_step error rc=${res.rc}`);
      const reader = new WireReader(
        new DataView(res.outBytes.buffer, res.outBytes.byteOffset, res.outBytes.byteLength),
      );
      const observation = reader.observation();
      state.wasmStepCount += 1;
      state.stepLatenciesUs.push(res.elapsedUs);
      return { observation, elapsedUs: res.elapsedUs, rc: res.rc };
    }
  }

  function enterSession() {
    const enter = broker.step({
      caller: { kind: 'Actor', actor: ACTOR_DEFAULT, instance: instanceId, generation },
      command: { kind: 'Enter' },
    });
    if (enter.observation.tag !== 'Value') {
      throw new Error(`broker Enter failed: ${enter.observation.tag}`);
    }
    actorApiSlot = enter.observation.slot;
    lastDispatched = null;
  }

  function maybeRotateTrace() {
    if (!broker || inFlightCount > 0) return;
    if (broker.frameCount() >= FRAME_ROTATE_THRESHOLD) {
      broker.reset();
      state.traceRotations += 1;
      enterSession();
    }
  }

  async function initBroker() {
    const response = await nativeFetch(config.wasm_url, { cache: 'no-store' });
    if (!response.ok) {
      throw new Error(`failed to fetch ${config.wasm_url}: HTTP ${response.status}`);
    }
    const wasmBuf = await response.arrayBuffer();
    let wasmMemory = null;
    const imports = {
      wasi_snapshot_preview1: {
        environ_get: () => 0,
        environ_sizes_get: (countPtr, bufSizePtr) => {
          const view = new DataView(wasmMemory.buffer);
          view.setUint32(countPtr >>> 0, 0, true);
          view.setUint32(bufSizePtr >>> 0, 0, true);
          return 0;
        },
        fd_write: () => 0,
        proc_exit: (code) => {
          throw new Error(`wasm proc_exit(${code})`);
        },
      },
    };
    const { instance } = await WebAssembly.instantiate(wasmBuf, imports);
    wasmMemory = instance.exports.memory;
    broker = new WasmBrokerClient(instance, wasmBuf.byteLength);
    state.wasmBytes = wasmBuf.byteLength;
    state.abiVersion = broker.abiVersion;

    broker.init(instanceId, generation, WORK_LIMIT, derivedPolicy, derivedPlans);

    const effects = config.routes.map((r) => ({
      kind: 'Invoke',
      grant: r.grant,
      declared_slot: r.slot,
      approved_slot: r.slot,
    }));
    const planRes = broker.checkPlan(effects.length + 16, effects);
    state.planCheckAccepted = planRes.rc === 0;
    if (!state.planCheckAccepted) {
      throw new Error(`derived broker plan rejected with verdict rc=${planRes.rc}`);
    }

    enterSession();
    state.ready = true;
    renderHud();
    return broker;
  }

  const brokerReadyPromise = initBroker().catch((err) => {
    state.error = String(err && err.message ? err.message : err);
    renderHud();
    throw err;
  });

  // ---- Request Normalization to fetch-boundary-checked Request ----
  function extractHeader(headers, name) {
    if (!headers) return null;
    const target = name.toLowerCase();
    if (headers instanceof Headers) {
      return headers.get(target);
    }
    if (Array.isArray(headers)) {
      for (const pair of headers) {
        if (String(pair[0]).toLowerCase() === target) return String(pair[1]);
      }
      return null;
    }
    for (const key of Object.keys(headers)) {
      if (key.toLowerCase() === target) return String(headers[key]);
    }
    return null;
  }

  function encodeBodyBytes(body) {
    if (body === undefined || body === null) {
      return { hasBody: false, bytes: new Uint8Array(0) };
    }
    if (typeof body === 'string') {
      return { hasBody: true, bytes: utf8.encode(body) };
    }
    if (body instanceof Uint8Array) {
      return { hasBody: true, bytes: body };
    }
    if (ArrayBuffer.isView(body)) {
      return { hasBody: true, bytes: new Uint8Array(body.buffer, body.byteOffset, body.byteLength) };
    }
    if (body instanceof ArrayBuffer) {
      return { hasBody: true, bytes: new Uint8Array(body) };
    }
    return { hasBody: true, bytes: utf8.encode(String(body)) };
  }

  function normalizeFetchRequest(input, init) {
    const rawUrl = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    const methodStr = String(
      (init && init.method) || (typeof input === 'object' && input && input.method) || 'GET',
    ).toUpperCase();
    const methodCode = Object.prototype.hasOwnProperty.call(METHOD_CODES, methodStr)
      ? METHOD_CODES[methodStr]
      : 99;

    const parsed = new URL(rawUrl, window.location.href);
    const originId = parsed.origin === window.location.origin ? ORIGIN_SAME : ORIGIN_OTHER;

    const credStr = String(
      (init && init.credentials) ||
        (typeof input === 'object' && input && input.credentials) ||
        'omit',
    );
    const credentials = credStr === 'omit' ? 0 : credStr === 'same-origin' ? 1 : 2;

    // Preserve raw `..` segments if present before URL normalization so WASM denies traversal.
    const rawPathPart = rawUrl.split('?')[0].split('#')[0];
    const hasTraversal = rawPathPart.includes('..') || rawPathPart.includes('\\');
    const pathSource = hasTraversal ? rawPathPart : parsed.pathname;
    const pathSegments = pathSource.split('/').filter((s) => s.length > 0);

    const fields = [];
    let fieldId = 0;
    for (const seg of pathSegments) {
      fields.push({
        name: fieldId,
        channel: CHANNEL_PATH,
        value: utf8.encode(seg),
      });
      fieldId += 1;
    }

    const headersSource = (init && init.headers) || (typeof input === 'object' && input && input.headers);
    const contentType = extractHeader(headersSource, 'content-type');
    if (contentType !== null) {
      fields.push({
        name: fieldId,
        channel: CHANNEL_HEADER,
        value: utf8.encode(contentType.split(';')[0].trim().toLowerCase()),
      });
    }

    const { hasBody, bytes } = encodeBodyBytes(init ? init.body : undefined);

    return {
      rawUrl,
      methodStr,
      pathname: parsed.pathname,
      originStr: parsed.origin,
      wireRequest: {
        origin: originId,
        method: methodCode,
        credentials,
        fields,
        has_body: hasBody,
        body: bytes,
      },
    };
  }

  function pushLog(kind, method, path, wasmUs, detail) {
    state.logs.unshift({
      id: state.logs.length + 1,
      kind,
      method,
      path,
      wasmUs,
      detail,
      ts: Date.now(),
    });
    if (state.logs.length > 40) {
      state.logs.length = 40;
    }
    renderHud();
  }

  // ---- Mediated globalThis.fetch Gate ----
  async function mediatedFetch(input, init) {
    await brokerReadyPromise;
    maybeRotateTrace();

    const norm = normalizeFetchRequest(input, init);
    const route = routeIndex.get(`${norm.methodStr}:${norm.pathname}`) || null;
    const targetRoute = route || config.routes[0];

    if (!targetRoute) {
      state.blockedAttacks += 1;
      pushLog('DENIED', norm.methodStr, norm.pathname, 0, 'No routes in compiled policy');
      throw new Error(`WASM_BROKER_DENIED: no policy routes for ${norm.methodStr} ${norm.pathname}`);
    }

    inFlightCount += 1;
    let openedInvocation = null;
    let adapterCaller = null;
    try {
      // 1. Open invocation via WASM broker_step(Call).
      const opened = broker.step({
        caller: { kind: 'Actor', actor: ACTOR_DEFAULT, instance: instanceId, generation },
        command: {
          kind: 'Call',
          api: actorApiSlot,
          grant: targetRoute.grant,
          declared_slot: targetRoute.slot,
          approved_slot: targetRoute.slot,
          arguments: [{ kind: 'Data' }],
        },
      });
      if (opened.observation.tag !== 'Opened') {
        state.blockedAttacks += 1;
        pushLog('DENIED', norm.methodStr, norm.pathname, opened.elapsedUs, `Call ${opened.observation.tag}`);
        throw new Error(`WASM_BROKER_DENIED: Call returned ${opened.observation.tag}`);
      }

      const call = opened.observation.call;
      const transportHandle = opened.observation.slot;
      openedInvocation = call.invocation;
      adapterCaller = {
        kind: 'Adapter',
        grant: call.grant,
        instance: call.instance,
        generation: call.generation,
        invocation: call.invocation,
      };

      // 2. Submit normalized HTTP request to WASM broker_step(Issue).
      const issueRes = broker.step({
        caller: adapterCaller,
        command: {
          kind: 'Issue',
          handle: transportHandle,
          invocation: call.invocation,
          declared_slot: targetRoute.slot,
          approved_slot: targetRoute.slot,
          request: norm.wireRequest,
        },
      });

      if (issueRes.observation.tag !== 'Dispatch') {
        // Cleanly cancel the unissued invocation so the trace stays tidy.
        broker.step({
          caller: { kind: 'Host' },
          command: { kind: 'Cancel', invocation: call.invocation },
        });
        state.blockedAttacks += 1;
        pushLog(
          'DENIED',
          norm.methodStr,
          norm.originStr === window.location.origin ? norm.pathname : norm.rawUrl,
          issueRes.elapsedUs,
          '0 server hits',
        );
        throw new Error(
          `WASM_BROKER_DENIED: ${norm.methodStr} ${norm.pathname} -> ${issueRes.observation.tag}`,
        );
      }

      // Record for live one-shot replay attack testing in the current trace epoch.
      lastDispatched = {
        caller: adapterCaller,
        handle: transportHandle,
        invocation: call.invocation,
        slotIndex: targetRoute.slot,
        request: norm.wireRequest,
        path: norm.pathname,
        method: norm.methodStr,
      };

      state.wasmDispatches += 1;
      pushLog('DISPATCH', norm.methodStr, norm.pathname, issueRes.elapsedUs, targetRoute.kind);

      // 3. Verified Dispatch admitted — the ONLY runtime call site to nativeFetch().
      const response = await nativeFetch(input, init);

      // 4. Confirm data-only return crosses back through WASM broker_step(Return).
      broker.step({
        caller: adapterCaller,
        command: {
          kind: 'Return',
          invocation: call.invocation,
          value: [{ kind: 'Data' }],
        },
      });

      return response;
    } finally {
      inFlightCount -= 1;
    }
  }

  // Install mediated fetch immediately BEFORE ses.js / app.js execute.
  globalThis.fetch = mediatedFetch;

  // ---- 1-Click Attack Proofs ----
  async function testUnauthorizedFetch(path = '/admin/secret') {
    await brokerReadyPromise;
    const beforeBlocked = state.blockedAttacks;
    try {
      await globalThis.fetch(path, { method: 'GET' });
      return { denied: false, path, observation: 'UnexpectedAllow' };
    } catch (err) {
      const last = state.logs[0] || null;
      return {
        denied: state.blockedAttacks > beforeBlocked,
        path,
        observation: 'Denied',
        wasmUs: last ? last.wasmUs : 0,
        message: String(err && err.message ? err.message : err),
      };
    }
  }

  async function testReplayAttack() {
    await brokerReadyPromise;
    if (!lastDispatched) {
      // Fallback: open & cancel an invocation, then attempt Issue on it.
      const r0 = config.routes[0];
      const opened = broker.step({
        caller: { kind: 'Actor', actor: ACTOR_DEFAULT, instance: instanceId, generation },
        command: {
          kind: 'Call',
          api: actorApiSlot,
          grant: r0.grant,
          declared_slot: r0.slot,
          approved_slot: r0.slot,
          arguments: [{ kind: 'Data' }],
        },
      });
      const call = opened.observation.call;
      broker.step({
        caller: { kind: 'Host' },
        command: { kind: 'Cancel', invocation: call.invocation },
      });
      const replayRes = broker.step({
        caller: {
          kind: 'Adapter',
          grant: call.grant,
          instance: call.instance,
          generation: call.generation,
          invocation: call.invocation,
        },
        command: {
          kind: 'Issue',
          handle: opened.observation.slot,
          invocation: call.invocation,
          declared_slot: r0.slot,
          approved_slot: r0.slot,
          request: {
            origin: ORIGIN_SAME,
            method: r0.plan.method,
            credentials: 0,
            fields: r0.plan.fields.map((f) => ({
              name: f.name,
              channel: f.channel,
              value: utf8.encode(f.fixed || ''),
            })),
            has_body: true,
            body: utf8.encode('{}'),
          },
        },
      });
      const denied = replayRes.observation.tag === 'Denied';
      if (denied) state.blockedAttacks += 1;
      pushLog('DENIED', 'REPLAY', `inv#${call.invocation} ${r0.path}`, replayRes.elapsedUs, '0 server hits');
      return {
        denied,
        observation: replayRes.observation.tag,
        invocation: call.invocation,
        wasmUs: replayRes.elapsedUs,
      };
    }

    const prev = lastDispatched;
    const replayRes = broker.step({
      caller: prev.caller,
      command: {
        kind: 'Issue',
        handle: prev.handle,
        invocation: prev.invocation,
        declared_slot: prev.slotIndex,
        approved_slot: prev.slotIndex,
        request: prev.request,
      },
    });
    const denied = replayRes.observation.tag === 'Denied';
    if (denied) {
      state.blockedAttacks += 1;
      pushLog(
        'DENIED',
        'REPLAY',
        `inv#${prev.invocation} ${prev.path}`,
        replayRes.elapsedUs,
        '0 server hits',
      );
    }
    return {
      denied,
      observation: replayRes.observation.tag,
      invocation: prev.invocation,
      path: prev.path,
      wasmUs: replayRes.elapsedUs,
    };
  }

  // ---- Zero-WASM UI Event Tracking ----
  function isAppDomTarget(target) {
    if (!(target instanceof Node)) return false;
    const appRoot = document.getElementById('app');
    return Boolean(appRoot && appRoot.contains(target));
  }

  function installUiTelemetry() {
    const uiEvents = ['input', 'keydown', 'click', 'pointerdown', 'change', 'dragstart', 'drop'];
    for (const type of uiEvents) {
      document.addEventListener(
        type,
        (ev) => {
          if (!isAppDomTarget(ev.target)) return;
          state.uiEventsCount += 1;
          state.inUiEventDepth += 1;
          queueMicrotask(() => {
            state.inUiEventDepth = Math.max(0, state.inUiEventDepth - 1);
            renderHud();
          });
        },
        true,
      );
    }
  }

  // ---- Live Non-Intrusive HUD (strictly `lab-broker-*` classes/IDs for UIX-1 safety) ----
  let hudNodes = null;

  function avgStepUs() {
    if (state.stepLatenciesUs.length === 0) return 0;
    let sum = 0;
    for (const v of state.stepLatenciesUs) sum += v;
    return sum / state.stepLatenciesUs.length;
  }

  function mountHud() {
    if (hudNodes || !document.body) return;

    const bar = document.createElement('aside');
    bar.id = 'lab-broker-bar';
    bar.className = 'lab-broker-bar';
    bar.setAttribute('aria-label', 'WASM Security Broker Telemetry');

    // Left: Brand + App Switcher Tabs
    const left = document.createElement('div');
    left.className = 'lab-broker-left';

    const brand = document.createElement('span');
    brand.className = 'lab-broker-brand';
    const dot = document.createElement('span');
    dot.className = 'lab-broker-dot';
    const brandText = document.createElement('span');
    brandText.textContent = 'WASM Broker';
    brand.append(dot, brandText);

    const tabs = document.createElement('nav');
    tabs.className = 'lab-broker-tabs';
    tabs.setAttribute('aria-label', 'Wodget Showcase Apps');
    for (const tab of config.tabs) {
      const a = document.createElement('a');
      a.className =
        tab.id === config.app_id
          ? 'lab-broker-tab lab-broker-tab-active'
          : 'lab-broker-tab';
      a.href = tab.href;
      a.textContent = tab.label;
      a.title = tab.subtitle;
      tabs.append(a);
    }
    left.append(brand, tabs);

    // Center: Live Telemetry Pills
    const metrics = document.createElement('div');
    metrics.className = 'lab-broker-metrics';

    const makePill = (cls, label) => {
      const pill = document.createElement('span');
      pill.className = `lab-broker-pill ${cls}`;
      const lbl = document.createElement('span');
      lbl.className = 'lab-broker-pill-label';
      lbl.textContent = label;
      const val = document.createElement('span');
      val.className = 'lab-broker-pill-val';
      val.textContent = '0';
      pill.append(lbl, val);
      return { pill, val };
    };

    const uiPill = makePill('lab-broker-pill-ui', 'UI Events (0 WASM):');
    const dispPill = makePill('lab-broker-pill-dispatch', 'WASM Dispatches:');
    const blkPill = makePill('lab-broker-pill-blocked', 'Blocked Attacks:');
    metrics.append(uiPill.pill, dispPill.pill, blkPill.pill);

    // Right: Attack Buttons + Log Drawer Toggle
    const actions = document.createElement('div');
    actions.className = 'lab-broker-actions';

    const btnUnauth = document.createElement('button');
    btnUnauth.id = 'lab-broker-btn-unauth';
    btnUnauth.type = 'button';
    btnUnauth.className = 'lab-broker-btn lab-broker-btn-attack';
    btnUnauth.textContent = 'Test Unauthorized';
    btnUnauth.addEventListener('click', () => {
      void testUnauthorizedFetch('/admin/secret');
    });

    const btnReplay = document.createElement('button');
    btnReplay.id = 'lab-broker-btn-replay';
    btnReplay.type = 'button';
    btnReplay.className = 'lab-broker-btn lab-broker-btn-attack';
    btnReplay.textContent = 'Test Replay';
    btnReplay.addEventListener('click', () => {
      void testReplayAttack();
    });

    const btnLog = document.createElement('button');
    btnLog.id = 'lab-broker-btn-log';
    btnLog.type = 'button';
    btnLog.className = 'lab-broker-btn';
    btnLog.textContent = 'Verdicts ▾';
    btnLog.addEventListener('click', () => {
      state.drawerOpen = !state.drawerOpen;
      renderHud();
    });

    actions.append(btnUnauth, btnReplay, btnLog);
    bar.append(left, metrics, actions);

    // Collapsible Bottom-Right Verdict Log Drawer
    const drawer = document.createElement('aside');
    drawer.id = 'lab-broker-drawer';
    drawer.className = 'lab-broker-drawer';
    drawer.setAttribute('aria-label', 'WASM Broker Verdict Log');

    const head = document.createElement('div');
    head.className = 'lab-broker-drawer-head';
    const titleWrap = document.createElement('div');
    const title = document.createElement('div');
    title.className = 'lab-broker-drawer-title';
    title.textContent = `fetch_broker_wasm.wasm · ${config.app_label}`;
    const meta = document.createElement('div');
    meta.className = 'lab-broker-drawer-meta';
    meta.textContent = `${config.routes.length} routes · ${config.actor_count} actors · ${config.profile}`;
    titleWrap.append(title, meta);

    const closeBtn = document.createElement('button');
    closeBtn.type = 'button';
    closeBtn.className = 'lab-broker-drawer-close';
    closeBtn.textContent = '×';
    closeBtn.setAttribute('aria-label', 'Collapse verdict log');
    closeBtn.addEventListener('click', () => {
      state.drawerOpen = false;
      renderHud();
    });
    head.append(titleWrap, closeBtn);

    const logList = document.createElement('ul');
    logList.id = 'lab-broker-log';
    logList.className = 'lab-broker-log';

    drawer.append(head, logList);
    document.body.append(bar, drawer);

    hudNodes = {
      dot,
      uiVal: uiPill.val,
      dispVal: dispPill.val,
      blkVal: blkPill.val,
      btnLog,
      drawer,
      meta,
      logList,
    };
    renderHud();
  }

  function renderHud() {
    if (!hudNodes) return;
    if (state.error) {
      hudNodes.dot.classList.add('lab-broker-dot-error');
    } else {
      hudNodes.dot.classList.remove('lab-broker-dot-error');
    }

    hudNodes.uiVal.textContent = String(state.uiEventsCount);
    const avg = avgStepUs();
    hudNodes.dispVal.textContent =
      state.wasmDispatches > 0
        ? `${state.wasmDispatches} (${avg.toFixed(1)}µs)`
        : '0';
    hudNodes.blkVal.textContent = String(state.blockedAttacks);
    hudNodes.btnLog.textContent = state.drawerOpen
      ? `Verdicts (${state.logs.length}) ▾`
      : `Verdicts (${state.logs.length}) ▸`;

    if (state.wasmBytes > 0) {
      hudNodes.meta.textContent = `${(state.wasmBytes / 1024).toFixed(1)} KB WASM · ${config.routes.length} routes · ${config.actor_count} actors`;
    }

    hudNodes.drawer.classList.toggle('lab-broker-collapsed', !state.drawerOpen);

    hudNodes.logList.replaceChildren();
    const visible = state.logs.slice(0, 4);
    for (const entry of visible) {
      const li = document.createElement('li');
      li.className = 'lab-broker-log-row';

      const badge = document.createElement('span');
      badge.className =
        entry.kind === 'DISPATCH'
          ? 'lab-broker-badge lab-broker-badge-dispatch'
          : 'lab-broker-badge lab-broker-badge-denied';
      badge.textContent = entry.kind;

      const pathEl = document.createElement('span');
      pathEl.className = 'lab-broker-log-path';
      pathEl.textContent = `${entry.method} ${entry.path}`;
      pathEl.title = `${entry.method} ${entry.path} (${entry.detail})`;

      const usEl = document.createElement('span');
      usEl.className = 'lab-broker-log-us';
      usEl.textContent = entry.wasmUs > 0 ? `${entry.wasmUs.toFixed(0)}µs` : '<100µs';

      li.append(badge, pathEl, usEl);
      hudNodes.logList.append(li);
    }
  }

  installUiTelemetry();
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mountHud, { once: true });
  } else {
    mountHud();
  }

  // ---- Test & Inspection Handle ----
  globalThis.__WODGET_WASM_BROKER__ = Object.freeze({
    appId: config.app_id,
    routeCount: config.routes.length,
    readyPromise: brokerReadyPromise,
    getStats() {
      return {
        appId: config.app_id,
        profile: config.profile,
        ready: state.ready,
        error: state.error,
        wasmBytes: state.wasmBytes,
        abiVersion: state.abiVersion,
        planCheckAccepted: state.planCheckAccepted,
        routeCount: config.routes.length,
        actorCount: config.actor_count,
        uiEventsCount: state.uiEventsCount,
        wasmCallsDuringUi: state.wasmCallsDuringUi,
        wasmCallsTotal: state.wasmCallsTotal,
        wasmStepCount: state.wasmStepCount,
        wasmDispatches: state.wasmDispatches,
        blockedAttacks: state.blockedAttacks,
        traceRotations: state.traceRotations,
        avgStepUs: Number(avgStepUs().toFixed(2)),
        frameCount: broker ? broker.frameCount() : 0,
        inFlightCount,
      };
    },
    getLogs() {
      return state.logs.slice();
    },
    testUnauthorizedFetch,
    testReplayAttack,
    toggleLogDrawer(open) {
      state.drawerOpen = typeof open === 'boolean' ? open : !state.drawerOpen;
      renderHud();
    },
  });
})();
