'use strict';

// WASM security broker bridge & effect-boundary provider adapter.
//
// Architectural boundary:
//   - Instantiates `fetch_broker_wasm.wasm` directly via `WebAssembly.instantiate`
//     (zero external JS/Node libraries, only 4 trivial WASI stubs for wasm32-wasip1).
//   - Snapshots native `globalThis.fetch` once at startup (matching `src/runtime/provider.rs`).
//   - Invokes WASM ONLY at explicit effect boundaries (`broker_init`, `broker_check_plan`,
//     `broker_step`, `broker_check_data`). Never invoked during typing, IME, focus,
//     tabs, listbox, dialog, popover, or drag/reorder interactions in `shell.js`.
//   - Calls native `fetch()` ONLY inside `executeMediatedIssue()` and ONLY when
//     `broker_step(Issue)` returns `Observation::Dispatch` (tag 4).

import { mountShell } from '/shell.js';

const nativeFetch = globalThis.fetch.bind(globalThis);
const utf8 = new TextEncoder();

// ---- Canonical domain IDs matching the prototype's Policy & Plans ----
const ORIGIN_LOCAL = 1;
const ACTOR_MAIN = 1;
const ACTOR_UNAPPROVED = 2;

const FIELD_PATH_API = 0;
const FIELD_PATH_RECORDS = 1;
const FIELD_PATH_ID = 2;
const FIELD_QUERY_Q = 3;
const FIELD_HEADER_CHANNEL = 4;

const CHANNEL_PATH = 0;
const CHANNEL_QUERY = 1;
const CHANNEL_HEADER = 2;

const METHOD_GET = 0;
const METHOD_POST = 1;

const KIND_QUERY = 0;
const KIND_MUTATION = 1;

const GRANT_QUERY = Object.freeze({
  actor: ACTOR_MAIN,
  capability: 10,
  binding: 100,
  export: 1000,
  plan: 0,
  kind: KIND_QUERY,
});

const GRANT_MUTATION = Object.freeze({
  actor: ACTOR_MAIN,
  capability: 11,
  binding: 100,
  export: 1001,
  plan: 1,
  kind: KIND_MUTATION,
});

const GRANT_WRONG_ACTOR = Object.freeze({
  actor: ACTOR_UNAPPROVED,
  capability: 10,
  binding: 100,
  export: 1000,
  plan: 0,
  kind: KIND_QUERY,
});

const PROTOTYPE_POLICY = Object.freeze({
  declared: [GRANT_QUERY, GRANT_MUTATION],
  approved: [GRANT_QUERY, GRANT_MUTATION],
});

const PROTOTYPE_PLANS = Object.freeze([
  // Plan 0: GET /api/records/<id>?q=<query> with fixed header x-wodget-channel: query
  {
    origin: ORIGIN_LOCAL,
    method: METHOD_GET,
    credentials: 0,
    request_bytes: 512,
    fields: [
      { name: FIELD_PATH_API, channel: CHANNEL_PATH, max_bytes: 16, fixed: utf8.encode('api') },
      { name: FIELD_PATH_RECORDS, channel: CHANNEL_PATH, max_bytes: 16, fixed: utf8.encode('records') },
      { name: FIELD_PATH_ID, channel: CHANNEL_PATH, max_bytes: 32, fixed: null },
      { name: FIELD_QUERY_Q, channel: CHANNEL_QUERY, max_bytes: 64, fixed: null },
      { name: FIELD_HEADER_CHANNEL, channel: CHANNEL_HEADER, max_bytes: 32, fixed: utf8.encode('query') },
    ],
  },
  // Plan 1: POST /api/records/<id> with fixed header x-wodget-channel: mutation + body
  {
    origin: ORIGIN_LOCAL,
    method: METHOD_POST,
    credentials: 0,
    request_bytes: 512,
    fields: [
      { name: FIELD_PATH_API, channel: CHANNEL_PATH, max_bytes: 16, fixed: utf8.encode('api') },
      { name: FIELD_PATH_RECORDS, channel: CHANNEL_PATH, max_bytes: 16, fixed: utf8.encode('records') },
      { name: FIELD_PATH_ID, channel: CHANNEL_PATH, max_bytes: 32, fixed: null },
      { name: FIELD_HEADER_CHANNEL, channel: CHANNEL_HEADER, max_bytes: 32, fixed: utf8.encode('mutation') },
    ],
  },
]);

// ---- Binary Wire Codec (matches crates/fetch-broker-wasm ABI v1) ----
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

// ---- WASM Broker Client ----
class WasmBrokerClient {
  constructor(instance, wasmByteLength, isInUiTurn) {
    this.exports = instance.exports;
    this.wasmByteLength = wasmByteLength;
    this.isInUiTurn = isInUiTurn;
    this.abiVersion = this.exports.broker_abi_version() >>> 0;
    if (this.abiVersion !== 1) {
      throw new Error(`unsupported broker ABI version: ${this.abiVersion}`);
    }
    this.stats = {
      wasmCallsDuringUi: 0,
      wasmCallsOnEffectBoundary: 0,
      nativeFetchDispatches: 0,
      lastWasmUs: null,
      lastFetchUs: null,
      wasmLatenciesUs: [],
      fetchLatenciesUs: [],
    };
  }

  _invoke(fnName, payloadBytes) {
    if (this.isInUiTurn()) {
      this.stats.wasmCallsDuringUi += 1;
    } else {
      this.stats.wasmCallsOnEffectBoundary += 1;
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
    // Copy output out of linear memory immediately so subsequent calls cannot alias it.
    const outCopy = new Uint8Array(outLen);
    if (outLen > 0) {
      outCopy.set(new Uint8Array(this.exports.memory.buffer, outPtr, outLen));
    }
    const elapsedUs = (performance.now() - t0) * 1000;
    this.stats.lastWasmUs = elapsedUs;
    this.stats.wasmLatenciesUs.push(elapsedUs);
    return { rc, outBytes: outCopy, elapsedUs };
  }

  init(instanceId, generation, workLimit, policy, plans) {
    const w = new WireWriter(512);
    w.u32(instanceId);
    w.u32(generation);
    w.u32(workLimit);
    w.policy(policy);
    w.u32(plans.length);
    for (const p of plans) w.plan(p);
    const res = this._invoke('broker_init', w.finish());
    if (res.rc !== 0) throw new Error(`broker_init failed with rc=${res.rc}`);
    return res;
  }

  checkPlan(limit, effects) {
    const w = new WireWriter(256);
    w.u32(limit);
    w.u32(effects.length);
    for (const e of effects) w.effect(e);
    const res = this._invoke('broker_check_plan', w.finish());
    if (res.rc < 0) throw new Error(`broker_check_plan error rc=${res.rc}`);
    return res;
  }

  step(frame) {
    const w = new WireWriter(256);
    w.frame(frame);
    const res = this._invoke('broker_step', w.finish());
    if (res.rc < 0) throw new Error(`broker_step error rc=${res.rc}`);
    const reader = new WireReader(new DataView(res.outBytes.buffer, res.outBytes.byteOffset, res.outBytes.byteLength));
    const observation = reader.observation();
    return { observation, elapsedUs: res.elapsedUs, rc: res.rc };
  }

  checkData(limit, atoms) {
    const w = new WireWriter(128);
    w.u32(limit);
    w.atoms(atoms);
    return this._invoke('broker_check_data', w.finish());
  }
}

async function loadWasmBroker(isInUiTurn) {
  const response = await nativeFetch('/fetch_broker_wasm.wasm', { cache: 'no-store' });
  if (!response.ok) {
    throw new Error(`failed to fetch /fetch_broker_wasm.wasm: HTTP ${response.status}`);
  }
  const wasmBytes = await response.arrayBuffer();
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
  const { instance } = await WebAssembly.instantiate(wasmBytes, imports);
  wasmMemory = instance.exports.memory;
  return new WasmBrokerClient(instance, wasmBytes.byteLength, isInUiTurn);
}

// ---- Request Builders ----
function makeQueryRequest(recordId, queryText, overrides = {}) {
  const pathApi = overrides.pathApi ?? 'api';
  const pathRecords = overrides.pathRecords ?? 'records';
  const headerChannel = overrides.headerChannel ?? 'query';
  const fields = overrides.fields ?? [
    { name: FIELD_PATH_API, channel: CHANNEL_PATH, value: utf8.encode(pathApi) },
    { name: FIELD_PATH_RECORDS, channel: CHANNEL_PATH, value: utf8.encode(pathRecords) },
    { name: FIELD_PATH_ID, channel: CHANNEL_PATH, value: utf8.encode(recordId) },
    { name: FIELD_QUERY_Q, channel: CHANNEL_QUERY, value: utf8.encode(queryText) },
    { name: FIELD_HEADER_CHANNEL, channel: CHANNEL_HEADER, value: utf8.encode(headerChannel) },
  ];
  return {
    origin: overrides.origin ?? ORIGIN_LOCAL,
    method: overrides.method ?? METHOD_GET,
    credentials: overrides.credentials ?? 0,
    fields,
    has_body: overrides.has_body ?? false,
    body: overrides.body ?? new Uint8Array(0),
  };
}

function makeMutationRequest(recordId, payloadText, overrides = {}) {
  const bodyBytes = overrides.body ?? utf8.encode(payloadText);
  return {
    origin: overrides.origin ?? ORIGIN_LOCAL,
    method: overrides.method ?? METHOD_POST,
    credentials: overrides.credentials ?? 0,
    fields: [
      { name: FIELD_PATH_API, channel: CHANNEL_PATH, value: utf8.encode('api') },
      { name: FIELD_PATH_RECORDS, channel: CHANNEL_PATH, value: utf8.encode('records') },
      { name: FIELD_PATH_ID, channel: CHANNEL_PATH, value: utf8.encode(recordId) },
      { name: FIELD_HEADER_CHANNEL, channel: CHANNEL_HEADER, value: utf8.encode('mutation') },
    ],
    has_body: overrides.has_body ?? true,
    body: bodyBytes,
  };
}

function buildFetchFromRequest(req) {
  const dec = new TextDecoder();
  const pathParts = req.fields
    .filter((f) => f.channel === CHANNEL_PATH)
    .map((f) => encodeURIComponent(dec.decode(f.value)));
  const url = new URL(`${window.location.origin}/${pathParts.join('/')}`);
  for (const f of req.fields.filter((f) => f.channel === CHANNEL_QUERY)) {
    url.searchParams.set('q', dec.decode(f.value));
  }
  const headers = new Headers();
  for (const f of req.fields.filter((f) => f.channel === CHANNEL_HEADER)) {
    headers.set('x-wodget-channel', dec.decode(f.value));
  }
  const init = {
    method: req.method === METHOD_POST ? 'POST' : 'GET',
    headers,
    credentials: req.credentials === 1 ? 'same-origin' : 'omit',
    redirect: 'error',
    cache: 'no-store',
    referrerPolicy: 'no-referrer',
  };
  if (req.has_body) {
    init.body = req.body;
    headers.set('content-type', 'application/json');
  }
  return { url: url.href, init };
}

// ---- Prototype Controller ----
async function boot() {
  const root = document.getElementById('prototype-root');
  let broker = null;
  let instanceId = 1;
  let generation = 0;
  let actorApiSlot = null;
  let stepCounter = 0;
  const auditHistory = [];

  const shell = mountShell(root, {
    onEffectIntent(intent) {
      if (!broker) return;
      if (intent.kind === 'query') {
        void runAuthorizedQuery(intent.recordId, intent.queryText, 'authorized-query');
      } else if (intent.kind === 'mutation') {
        void runAuthorizedMutation(intent.recordId, intent.payloadText, 'authorized-mutation');
      } else if (intent.kind === 'retry') {
        void runAuthorizedQuery(intent.recordId, intent.queryText, 'authorized-retry');
      }
    },
    onRunAttack(attackId) {
      if (!broker) return;
      void runAttack(attackId);
    },
    onRunMatrix() {
      if (!broker) return;
      void runFullMatrix();
    },
  });

  function syncTelemetry() {
    if (!broker) return;
    shell.updateEffectTelemetry(broker.stats);
  }

  function recordAudit(scenario, observation, dispatched, wasmUs, fetchUs, detail, tone) {
    stepCounter += 1;
    const entry = {
      step: stepCounter,
      scenario,
      observation,
      dispatched,
      wasmUs,
      fetchUs,
      detail,
      tone,
    };
    auditHistory.push(entry);
    shell.appendAuditRow(entry);
    syncTelemetry();
    return entry;
  }

  function startFreshSession() {
    instanceId += 1;
    generation = 0;
    broker.init(instanceId, generation, 100_000, PROTOTYPE_POLICY, PROTOTYPE_PLANS);
    const enter = broker.step({
      caller: { kind: 'Actor', actor: ACTOR_MAIN, instance: instanceId, generation },
      command: { kind: 'Enter' },
    });
    if (enter.observation.tag !== 'Value') {
      throw new Error(`Enter failed: ${enter.observation.tag}`);
    }
    actorApiSlot = enter.observation.slot;
    return enter;
  }

  function openInvocation(grant, slotIndex) {
    const res = broker.step({
      caller: { kind: 'Actor', actor: ACTOR_MAIN, instance: instanceId, generation },
      command: {
        kind: 'Call',
        api: actorApiSlot,
        grant,
        declared_slot: slotIndex,
        approved_slot: slotIndex,
        arguments: [{ kind: 'Data' }],
      },
    });
    return res;
  }

  /**
   * The ONLY place in the entire application where native `fetch()` can be
   * executed for provider effects — gated strictly on WASM `Observation::Dispatch`.
   */
  async function executeMediatedIssue({
    scenario,
    caller,
    handle,
    invocation,
    slotIndex,
    request,
    completeReturn = true,
  }) {
    const issueRes = broker.step({
      caller,
      command: {
        kind: 'Issue',
        handle,
        invocation,
        declared_slot: slotIndex,
        approved_slot: slotIndex,
        request,
      },
    });

    if (issueRes.observation.tag !== 'Dispatch') {
      return recordAudit(
        scenario,
        issueRes.observation.tag,
        false,
        issueRes.elapsedUs,
        null,
        'Blocked by verified WASM broker before fetch()',
        'deny',
      );
    }

    // Verified Dispatch admitted — perform the single loopback fetch.
    const { url, init } = buildFetchFromRequest(request);
    const t0 = performance.now();
    broker.stats.nativeFetchDispatches += 1;
    const response = await nativeFetch(url, init);
    const json = await response.json();
    const fetchUs = (performance.now() - t0) * 1000;
    broker.stats.lastFetchUs = fetchUs;
    broker.stats.fetchLatenciesUs.push(fetchUs);

    let returnObs = null;
    if (completeReturn) {
      // Confirm data-only return crosses back through WASM broker.
      const retRes = broker.step({
        caller,
        command: {
          kind: 'Return',
          invocation,
          value: [{ kind: 'Data' }],
        },
      });
      returnObs = retRes.observation.tag;
      if (returnObs !== 'Returned') {
        throw new Error(`unexpected return observation: ${returnObs}`);
      }
    }

    return recordAudit(
      scenario,
      'Dispatch',
      true,
      issueRes.elapsedUs,
      fetchUs,
      `HTTP ${response.status} ${json.method} ${json.path}${returnObs ? ' -> Returned' : ''}`,
      'pass',
    );
  }

  async function runAuthorizedQuery(recordId, queryText, scenarioName) {
    const opened = openInvocation(GRANT_QUERY, 0);
    if (opened.observation.tag !== 'Opened') {
      return recordAudit(scenarioName, opened.observation.tag, false, opened.elapsedUs, null, 'Call denied', 'deny');
    }
    const call = opened.observation.call;
    const adapterCaller = {
      kind: 'Adapter',
      grant: call.grant,
      instance: call.instance,
      generation: call.generation,
      invocation: call.invocation,
    };
    return executeMediatedIssue({
      scenario: scenarioName,
      caller: adapterCaller,
      handle: opened.observation.slot,
      invocation: call.invocation,
      slotIndex: 0,
      request: makeQueryRequest(recordId, queryText),
    });
  }

  async function runAuthorizedMutation(recordId, payloadText, scenarioName) {
    const opened = openInvocation(GRANT_MUTATION, 1);
    if (opened.observation.tag !== 'Opened') {
      return recordAudit(scenarioName, opened.observation.tag, false, opened.elapsedUs, null, 'Call denied', 'deny');
    }
    const call = opened.observation.call;
    const adapterCaller = {
      kind: 'Adapter',
      grant: call.grant,
      instance: call.instance,
      generation: call.generation,
      invocation: call.invocation,
    };
    return executeMediatedIssue({
      scenario: scenarioName,
      caller: adapterCaller,
      handle: opened.observation.slot,
      invocation: call.invocation,
      slotIndex: 1,
      request: makeMutationRequest(recordId, payloadText),
    });
  }

  async function runAttack(attackId) {
    switch (attackId) {
      case 'forged-invocation': {
        const fakeCaller = {
          kind: 'Adapter',
          grant: GRANT_QUERY,
          instance: instanceId,
          generation,
          invocation: 999,
        };
        return executeMediatedIssue({
          scenario: 'attack:forged-invocation',
          caller: fakeCaller,
          handle: 999,
          invocation: 999,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'forged'),
        });
      }

      case 'wrong-grant': {
        const res = broker.step({
          caller: { kind: 'Actor', actor: ACTOR_MAIN, instance: instanceId, generation },
          command: {
            kind: 'Call',
            api: actorApiSlot,
            grant: GRANT_WRONG_ACTOR,
            declared_slot: 0,
            approved_slot: 0,
            arguments: [{ kind: 'Data' }],
          },
        });
        return recordAudit(
          'attack:wrong-grant',
          res.observation.tag,
          false,
          res.elapsedUs,
          null,
          'Actor/grant mismatch rejected at Call',
          res.observation.tag === 'Denied' ? 'deny' : 'info',
        );
      }

      case 'post-cancel-reuse': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        const cancelRes = broker.step({
          caller: { kind: 'Host' },
          command: { kind: 'Cancel', invocation: call.invocation },
        });
        if (cancelRes.observation.tag !== 'Cancelled') {
          throw new Error(`expected Cancelled, got ${cancelRes.observation.tag}`);
        }
        return executeMediatedIssue({
          scenario: 'attack:post-cancel-reuse',
          caller: {
            kind: 'Adapter',
            grant: call.grant,
            instance: call.instance,
            generation: call.generation,
            invocation: call.invocation,
          },
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'after-cancel'),
        });
      }

      case 'one-shot-replay': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        const caller = {
          kind: 'Adapter',
          grant: call.grant,
          instance: call.instance,
          generation: call.generation,
          invocation: call.invocation,
        };
        // First issue succeeds (one-shot consumed), do not Return yet so replay tests !call.issued directly.
        await executeMediatedIssue({
          scenario: 'setup:one-shot-first-issue',
          caller,
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'first-shot'),
          completeReturn: false,
        });
        // Second issue on the same invocation MUST be Denied by !call.issued!
        const replay = await executeMediatedIssue({
          scenario: 'attack:one-shot-replay',
          caller,
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'second-shot-replay'),
          completeReturn: false,
        });
        // Retire the completed invocation cleanly.
        broker.step({
          caller,
          command: { kind: 'Return', invocation: call.invocation, value: [{ kind: 'Data' }] },
        });
        return replay;
      }

      case 'post-dispose': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        const disposed = broker.step({
          caller: { kind: 'Host' },
          command: { kind: 'Dispose' },
        });
        if (disposed.observation.tag !== 'Disposed') {
          throw new Error(`expected Disposed, got ${disposed.observation.tag}`);
        }
        const entry = await executeMediatedIssue({
          scenario: 'attack:post-dispose',
          caller: {
            kind: 'Adapter',
            grant: call.grant,
            instance: call.instance,
            generation: call.generation,
            invocation: call.invocation,
          },
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'after-dispose'),
        });
        // Re-mount a fresh live instance so subsequent interactive use continues cleanly.
        startFreshSession();
        return entry;
      }

      case 'generation-replacement': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        const replaced = broker.step({
          caller: { kind: 'Host' },
          command: { kind: 'ReplaceGeneration' },
        });
        if (replaced.observation.tag !== 'Replaced') {
          throw new Error(`expected Replaced, got ${replaced.observation.tag}`);
        }
        generation += 1;
        const entry = await executeMediatedIssue({
          scenario: 'attack:generation-replacement',
          caller: {
            kind: 'Adapter',
            grant: call.grant,
            instance: call.instance,
            generation: call.generation, // stale generation!
            invocation: call.invocation,
          },
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'stale-generation'),
        });
        // Re-enter actor in the new generation so subsequent calls use the live generation.
        const enter = broker.step({
          caller: { kind: 'Actor', actor: ACTOR_MAIN, instance: instanceId, generation },
          command: { kind: 'Enter' },
        });
        actorApiSlot = enter.observation.slot;
        return entry;
      }

      case 'get-with-body': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        return executeMediatedIssue({
          scenario: 'attack:get-with-body',
          caller: {
            kind: 'Adapter',
            grant: call.grant,
            instance: call.instance,
            generation: call.generation,
            invocation: call.invocation,
          },
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'bad-body', {
            has_body: true,
            body: utf8.encode('{"smuggled":1}'),
          }),
        });
      }

      case 'disallowed-path': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        return executeMediatedIssue({
          scenario: 'attack:disallowed-path',
          caller: {
            kind: 'Adapter',
            grant: call.grant,
            instance: call.instance,
            generation: call.generation,
            invocation: call.invocation,
          },
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('../admin', 'escape'),
        });
      }

      case 'disallowed-header': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        return executeMediatedIssue({
          scenario: 'attack:disallowed-header',
          caller: {
            kind: 'Adapter',
            grant: call.grant,
            instance: call.instance,
            generation: call.generation,
            invocation: call.invocation,
          },
          handle: opened.observation.slot,
          invocation: call.invocation,
          slotIndex: 0,
          request: makeQueryRequest('rec-01', 'bad-hdr', {
            headerChannel: 'evil\r\nx-injected: 1',
          }),
        });
      }

      case 'ambient-fetch': {
        const res = broker.step({
          caller: { kind: 'Actor', actor: ACTOR_MAIN, instance: instanceId, generation },
          command: { kind: 'Ambient' },
        });
        return recordAudit(
          'attack:ambient-fetch',
          res.observation.tag,
          false,
          res.elapsedUs,
          null,
          'Ambient/global fetch acquisition rejected unconditionally',
          res.observation.tag === 'Denied' ? 'deny' : 'info',
        );
      }

      case 'callable-return': {
        const opened = openInvocation(GRANT_QUERY, 0);
        const call = opened.observation.call;
        const caller = {
          kind: 'Adapter',
          grant: call.grant,
          instance: call.instance,
          generation: call.generation,
          invocation: call.invocation,
        };
        const retRes = broker.step({
          caller,
          command: {
            kind: 'Return',
            invocation: call.invocation,
            value: [
              { kind: 'Data' },
              {
                kind: 'Callable',
                handle: {
                  kind: 'Transport',
                  grant: call.grant,
                  instance: call.instance,
                  generation: call.generation,
                  invocation: call.invocation,
                },
              },
            ],
          },
        });
        // Also cross-check broker_check_data directly on the callable payload.
        const dataCheck = broker.checkData(16, [
          { kind: 'Callable', handle: { kind: 'NativeFetch' } },
        ]);
        if (dataCheck.rc !== 0) {
          throw new Error(`expected broker_check_data=0 for callable, got ${dataCheck.rc}`);
        }
        return recordAudit(
          'attack:callable-return',
          retRes.observation.tag,
          false,
          retRes.elapsedUs,
          null,
          'Callable handle in Return payload rejected (data_only violated)',
          retRes.observation.tag === 'Denied' ? 'deny' : 'info',
        );
      }

      default:
        throw new Error(`unknown attack id: ${attackId}`);
    }
  }

  const ALL_ATTACKS = [
    'forged-invocation',
    'wrong-grant',
    'post-cancel-reuse',
    'one-shot-replay',
    'post-dispose',
    'generation-replacement',
    'get-with-body',
    'disallowed-path',
    'disallowed-header',
    'ambient-fetch',
    'callable-return',
  ];

  async function runFullMatrix() {
    const results = [];
    results.push(await runAuthorizedQuery('rec-01', 'initial-query', 'authorized-query'));
    results.push(await runAuthorizedMutation('rec-02', '{"status":"ok"}', 'authorized-mutation'));
    results.push(await runAuthorizedQuery('rec-03', 'fresh-retry', 'authorized-retry'));
    for (const attackId of ALL_ATTACKS) {
      results.push(await runAttack(attackId));
    }
    return results;
  }

  try {
    broker = await loadWasmBroker(() => shell.isInUiTurn());
    const initRes = startFreshSession();
    // Verify static effect plan admission through the WASM-compiled check_plan.
    const planOk = broker.checkPlan(16, [
      { kind: 'Pure' },
      { kind: 'Invoke', grant: GRANT_QUERY, declared_slot: 0, approved_slot: 0 },
      { kind: 'Invoke', grant: GRANT_MUTATION, declared_slot: 1, approved_slot: 1 },
    ]);
    if (planOk.rc !== 0) {
      throw new Error(`broker_check_plan expected Accepted (0), got ${planOk.rc}`);
    }
    const planAmbient = broker.checkPlan(16, [{ kind: 'Ambient' }]);
    if (planAmbient.rc !== 1) {
      throw new Error(`broker_check_plan expected Denied (1) for Ambient, got ${planAmbient.rc}`);
    }

    // Reset effect boundary counters after bootstrap so startup probes don't skew
    // post-mount measurements, while retaining exact bootstrap timings for reporting.
    const bootstrapStats = {
      wasmBytes: broker.wasmByteLength,
      abiVersion: broker.abiVersion,
      bootstrapWasmCalls: broker.stats.wasmCallsOnEffectBoundary,
      initEnterUs: initRes.elapsedUs,
    };
    broker.stats.wasmCallsDuringUi = 0;
    broker.stats.wasmCallsOnEffectBoundary = 0;
    broker.stats.wasmLatenciesUs.length = 0;

    shell.setBadge(
      'ready',
      `WASM Broker Ready — ABI v${broker.abiVersion} (${(broker.wasmByteLength / 1024).toFixed(1)} KiB)`,
    );
    syncTelemetry();

    // Amortized microbenchmark for sub-100us measurement in non-crossOriginIsolated Chromium
    // (where single performance.now() samples are coarsened to 100us quanta).
    function benchmarkBridge(iterations = 500) {
      const checkEffects = [
        { kind: 'Pure' },
        { kind: 'Invoke', grant: GRANT_QUERY, declared_slot: 0, approved_slot: 0 },
        { kind: 'Invoke', grant: GRANT_MUTATION, declared_slot: 1, approved_slot: 1 },
      ];
      const tPlan0 = performance.now();
      for (let i = 0; i < iterations; i += 1) {
        const res = broker.checkPlan(16, checkEffects);
        if (res.rc !== 0) throw new Error(`bench checkPlan failed: ${res.rc}`);
      }
      const checkPlanAvgUs = ((performance.now() - tPlan0) * 1000) / iterations;

      // Measure a full verified Call -> Issue(Dispatch) -> Return lifecycle on a clean session.
      const benchReq = makeQueryRequest('rec-01', 'bench');
      const tCycle0 = performance.now();
      for (let i = 0; i < iterations; i += 1) {
        broker.init(9000 + i, 0, 10_000, PROTOTYPE_POLICY, PROTOTYPE_PLANS);
        const enter = broker.step({
          caller: { kind: 'Actor', actor: ACTOR_MAIN, instance: 9000 + i, generation: 0 },
          command: { kind: 'Enter' },
        });
        const call = broker.step({
          caller: { kind: 'Actor', actor: ACTOR_MAIN, instance: 9000 + i, generation: 0 },
          command: {
            kind: 'Call',
            api: enter.observation.slot,
            grant: GRANT_QUERY,
            declared_slot: 0,
            approved_slot: 0,
            arguments: [{ kind: 'Data' }],
          },
        });
        const inv = call.observation.call;
        const adapter = {
          kind: 'Adapter',
          grant: inv.grant,
          instance: inv.instance,
          generation: inv.generation,
          invocation: inv.invocation,
        };
        const issue = broker.step({
          caller: adapter,
          command: {
            kind: 'Issue',
            handle: call.observation.slot,
            invocation: inv.invocation,
            declared_slot: 0,
            approved_slot: 0,
            request: benchReq,
          },
        });
        if (issue.observation.tag !== 'Dispatch') {
          throw new Error(`bench issue unexpected: ${issue.observation.tag}`);
        }
        const ret = broker.step({
          caller: adapter,
          command: { kind: 'Return', invocation: inv.invocation, value: [{ kind: 'Data' }] },
        });
        if (ret.observation.tag !== 'Returned') {
          throw new Error(`bench return unexpected: ${ret.observation.tag}`);
        }
      }
      const fullLifecycleAvgUs = ((performance.now() - tCycle0) * 1000) / iterations;
      // Restore live session for any further interactive use.
      startFreshSession();
      return {
        iterations,
        checkPlanAvgUs,
        fullLifecycleAvgUs,
        perStepAvgUs: fullLifecycleAvgUs / 5, // init + Enter + Call + Issue + Return
      };
    }

    // Expose read-only inspection & test driver surface for automated CDP verification.
    window.__WASM_BROKER_PROTO__ = Object.freeze({
      ready: true,
      bootstrapStats,
      getUiSnapshot: () => shell.getUiSnapshot(),
      getEffectStats: () => ({
        ...broker.stats,
        wasmLatenciesUs: [...broker.stats.wasmLatenciesUs],
        fetchLatenciesUs: [...broker.stats.fetchLatenciesUs],
      }),
      getAuditHistory: () => [...auditHistory],
      runAuthorizedQuery,
      runAuthorizedMutation,
      runAttack,
      runFullMatrix,
      benchmarkBridge,
      allAttacks: [...ALL_ATTACKS],
    });
    document.documentElement.dataset.protoReady = 'true';
  } catch (error) {
    shell.setBadge('error', `WASM load error: ${error.message}`);
    document.documentElement.dataset.protoReady = 'error';
    document.documentElement.dataset.protoError = error.stack || error.message;
  }
}

void boot();
