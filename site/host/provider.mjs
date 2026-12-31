// Trusted host provider for the site app's `compile_program`, `run_program`
// and `describe_contract` capabilities (binding `wodget.compiler`). The app
// sees only plain JSON values matching `types.wodget` records. Compilation runs
// in this page through the WebAssembly compiler; running a program hands its
// emitted WASM bundle (`manifest.json`, `dom-shell.mjs`, manifest-declared
// `.wir` slices, CSS, HTML) and preloaded shared WASM runtime binaries to a
// fresh sandboxed, opaque-origin frame with zero JS `eval()` and no network
// access.
//
// `describe_contract` serves the playground's visual contract editor: it asks
// the compiler which input sites and capabilities the program has, reads the
// contract text, and returns both as typed records. It decides nothing; the
// compiler checks the contract when the program is checked or run.

import { loadCompiler } from './compiler.mjs';

let compilerLoad = null;
const compiler = () => {
  compilerLoad = compilerLoad || loadCompiler(new URL('wodget.wasm', import.meta.url));
  return compilerLoad;
};

const runtimeCache = new Map();
function loadRuntime(filename) {
  if (!runtimeCache.has(filename)) {
    const url = new URL('../runtime/' + filename, import.meta.url);
    const pending = fetch(url, { credentials: 'same-origin' })
      .then(async (response) => {
        if (!response.ok) {
          throw new Error('Cannot load runtime ' + filename + ' (' + response.status + ')');
        }
        return new Uint8Array(await response.arrayBuffer());
      })
      .catch((error) => {
        runtimeCache.delete(filename);
        throw error;
      });
    runtimeCache.set(filename, pending);
  }
  return runtimeCache.get(filename);
}

const CONTRACT_FILE = 'flow.contract.json';

function finiteNumber(value) {
  const n = Number(value);
  return Number.isFinite(n) ? n : 0;
}

function textField(value, name) {
  if (!value || typeof value !== 'object') throw new Error('Expected a record');
  const field = value[name];
  if (typeof field !== 'string') throw new Error('Expected text in ' + name);
  return field;
}

// The entry source plus any modules the example compiles with it.
function sources(value) {
  const files = { 'app.wodget': textField(value, 'source') };
  const modules = value.modules;
  if (!Array.isArray(modules)) throw new Error('Expected a module list');
  for (const file of modules) {
    files[textField(file, 'path')] = textField(file, 'text');
  }
  return files;
}

function problem(diagnostic, index) {
  return {
    id: finiteNumber(index),
    code: String((diagnostic && diagnostic.code) || ''),
    message: String((diagnostic && diagnostic.message) || ''),
    file: String((diagnostic && diagnostic.source) || 'app.wodget'),
    line: finiteNumber(diagnostic && diagnostic.line),
    column: finiteNumber(diagnostic && diagnostic.column),
  };
}

function compiled(response) {
  const ok = response.status === 'compiled';
  const flow = response.flow || null;
  const outputNames = ok
    ? Array.from(
        new Set([
          ...Object.keys(response.files || {}),
          ...(Array.isArray(response.binary_files) ? response.binary_files : []),
        ]),
      ).sort()
    : [];
  return {
    ok,
    problems: ok ? [] : (Array.isArray(response.diagnostics) ? response.diagnostics : []).map(problem),
    outputs: outputNames,
    flow_status: String(flow && flow.status ? flow.status : 'not_reached'),
    rules: (flow && Array.isArray(flow.rules) ? flow.rules : []).map((rule) => ({
      id: String((rule && rule.id) || ''),
      status: String((rule && rule.status) || ''),
    })),
  };
}

function decodeBase64(encoded) {
  const binary = atob(encoded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function runtimeFilename(ref, fallbackFull) {
  if (typeof ref === 'string') {
    const file = ref.replace(/^\.\//, '').split('/').pop();
    if (file === 'actor_wasm_runtime_core.wasm' || file === 'actor_wasm_runtime.wasm') {
      return file;
    }
  }
  return fallbackFull ? 'actor_wasm_runtime.wasm' : 'actor_wasm_runtime_core.wasm';
}

function brokerRuntimeFilename(ref) {
  if (typeof ref === 'string') {
    const file = ref.replace(/^\.\//, '').split('/').pop();
    if (file === 'fetch_broker_wasm.wasm') {
      return file;
    }
  }
  return 'fetch_broker_wasm.wasm';
}

// Each run gets a new frame, so no state, timers or listeners survive from an
// earlier program. The frame is sandboxed without allow-same-origin.
async function preview(response) {
  const panel = document.getElementById('preview-panel');
  const slot = document.getElementById('preview-slot');
  if (!panel || !slot) return;

  const files = response.files || {};
  const binaryContents = response.binary_contents || {};
  const manifestText = files['manifest.json'];
  const domShellMjs = files['dom-shell.mjs'];
  if (
    typeof files['index.html'] !== 'string' ||
    typeof manifestText !== 'string' ||
    typeof domShellMjs !== 'string'
  ) {
    throw new Error('protocol');
  }

  let manifest;
  try {
    manifest = JSON.parse(manifestText);
  } catch {
    throw new Error('protocol');
  }
  if (!manifest || typeof manifest !== 'object') {
    throw new Error('protocol');
  }
  const runtimeRefs = manifest.runtime && typeof manifest.runtime === 'object' ? manifest.runtime : {};
  const actorModules = Array.isArray(runtimeRefs.actor_modules) ? runtimeRefs.actor_modules : null;
  const fallbackFull = Boolean(manifest.runtime_profile === 'full' || manifest.needs_doc_engine);
  const isPerActor =
    manifest.actor_isolation === 'per_actor' ||
    (manifest.actor_isolation == null && actorModules !== null && actorModules.length > 0);
  const isNotApplicable = manifest.actor_isolation === 'not_applicable';

  const program = {
    kind: 'wodget-program',
    target: 'wasm',
    html: files['index.html'],
    css: files['app.css'] || '',
    manifest,
    domShellMjs,
  };
  if (runtimeRefs.adapters && typeof runtimeRefs.adapters === 'object') {
    const adapterModules = {};
    for (const ref of Object.values(runtimeRefs.adapters)) {
      if (!ref || typeof ref !== 'object' || typeof ref.module !== 'string' || !ref.module) {
        throw new Error('protocol');
      }
      const key = ref.module.replace(/^\.\//, '');
      if (typeof files[key] !== 'string') {
        throw new Error('protocol');
      }
      adapterModules[key] = files[key];
    }
    if (Object.keys(adapterModules).length > 0) {
      program.adapterModules = adapterModules;
    }
  }

  if (isPerActor) {
    if (!actorModules || actorModules.length === 0) {
      throw new Error('protocol');
    }
    const actorWirBytes = {};
    const neededRuntimes = new Set();
    for (const modRef of actorModules) {
      if (!modRef || typeof modRef !== 'object') {
        throw new Error('protocol');
      }
      neededRuntimes.add(runtimeFilename(modRef.wasm, fallbackFull));
      if (modRef.needs_wir) {
        if (typeof modRef.wir !== 'string' || !modRef.wir) {
          throw new Error('protocol');
        }
        const wirKey = modRef.wir.replace(/^\.\//, '');
        const wirBase64 = binaryContents[wirKey];
        if (typeof wirBase64 !== 'string') {
          throw new Error('protocol');
        }
        actorWirBytes[wirKey] = decodeBase64(wirBase64);
      }
    }
    const runtimeFiles = Array.from(neededRuntimes);
    const brokerFile = brokerRuntimeFilename(runtimeRefs.broker_wasm);
    const [brokerWasmBytes, loadedActorRuntimes] = await Promise.all([
      loadRuntime(brokerFile),
      Promise.all(runtimeFiles.map(async (file) => [file, await loadRuntime(file)])),
    ]);
    const actorWasmBytesByFile = {};
    for (const [file, bytes] of loadedActorRuntimes) {
      actorWasmBytesByFile[file] = bytes;
    }
    program.actorWirBytes = actorWirBytes;
    program.actorWasmBytesByFile = actorWasmBytesByFile;
    program.brokerWasmBytes = brokerWasmBytes;
  } else if (isNotApplicable) {
    const actorFile = runtimeFilename(runtimeRefs.actor_wasm, fallbackFull);
    const brokerFile = brokerRuntimeFilename(runtimeRefs.broker_wasm);
    const [actorWasmBytes, brokerWasmBytes] = await Promise.all([
      loadRuntime(actorFile),
      loadRuntime(brokerFile),
    ]);
    program.actorWasmBytes = actorWasmBytes;
    program.brokerWasmBytes = brokerWasmBytes;
  } else {
    const wirRef = typeof runtimeRefs.wir === 'string' && runtimeRefs.wir ? runtimeRefs.wir : 'app.wir';
    const wirKey = wirRef.replace(/^\.\//, '');
    const wirBase64 = binaryContents[wirKey];
    if (typeof wirBase64 !== 'string') {
      throw new Error('protocol');
    }
    const actorFile = runtimeFilename(runtimeRefs.actor_wasm, fallbackFull);
    const brokerFile = brokerRuntimeFilename(runtimeRefs.broker_wasm);
    const [actorWasmBytes, brokerWasmBytes] = await Promise.all([
      loadRuntime(actorFile),
      loadRuntime(brokerFile),
    ]);
    program.wirBytes = decodeBase64(wirBase64);
    program.actorWasmBytes = actorWasmBytes;
    program.brokerWasmBytes = brokerWasmBytes;
  }

  const frame = document.createElement('iframe');
  frame.setAttribute('sandbox', 'allow-scripts');
  frame.setAttribute('title', 'Preview of the compiled program');
  frame.className = 'preview-frame';
  const ready = (event) => {
    if (event.source !== frame.contentWindow || !event.data || event.data.kind !== 'wodget-preview-ready') return;
    window.removeEventListener('message', ready);
    frame.contentWindow.postMessage(program, '*');
  };
  window.addEventListener('message', ready);
  frame.src = new URL('../preview.html', import.meta.url).href;
  slot.replaceChildren(frame);
  panel.hidden = false;
  document.body.classList.add('preview-open');
}

// --- The visual contract editor ------------------------------------------

// One spelling per endpoint, so a contract node and a discovered endpoint
// that select the same thing compare equal.
function canonical(value) {
  if (Array.isArray(value)) return '[' + value.map(canonical).join(',') + ']';
  if (value && typeof value === 'object') {
    return '{' + Object.keys(value).sort().map((key) => JSON.stringify(key) + ':' + canonical(value[key])).join(',') + '}';
  }
  return JSON.stringify(value);
}

// A node ID the contract grammar admits: a letter, then letters, digits,
// `_`, `.` or `-`, at most 128 bytes.
function nodeId(base, taken) {
  let id = String(base).replace(/[^A-Za-z0-9_.-]+/g, '_').replace(/^[^A-Za-z]+/, '');
  id = (id || 'node').slice(0, 120);
  let candidate = id;
  for (let n = 2; taken.has(candidate); n++) candidate = id + '_' + n;
  taken.add(candidate);
  return candidate;
}

function describeEndpoint(endpoint) {
  const path = Array.isArray(endpoint.field_path) && endpoint.field_path.length
    ? ' at ' + endpoint.field_path.map((segment) => typeof segment === 'string' ? segment : JSON.stringify(segment)).join('.')
    : '';
  switch (endpoint.kind) {
    case 'user_input': {
      const input = String(endpoint.input);
      return { name: input.slice(input.lastIndexOf('/') + 1), detail: 'typed at ' + input + path };
    }
    case 'capability_result':
      return { name: String(endpoint.capability), detail: (endpoint.port ? endpoint.port : 'result') + ' of ' + endpoint.capability + path };
    case 'capability_argument':
      return { name: String(endpoint.capability), detail: 'argument of ' + endpoint.capability + path };
    case 'capability_occurrence':
      return { name: String(endpoint.capability), detail: 'occurrence of ' + endpoint.capability };
    case 'host_effect':
      return { name: String(endpoint.effect), detail: 'host effect ' + endpoint.effect + path };
    default:
      return { name: String(endpoint.kind), detail: 'unknown endpoint' };
  }
}

function endpointRecord(role, id, endpoint, known) {
  const shown = describeEndpoint(endpoint);
  return {
    id: String(id),
    role: String(role),
    kind: String(endpoint.kind || ''),
    name: String(shown.name),
    detail: String(shown.detail),
    json: JSON.stringify(endpoint),
    known: Boolean(known),
  };
}

function contractView(ok, problems, sourceList, sinkList, rules) {
  return {
    ok: Boolean(ok),
    problems,
    sources: sourceList,
    sinks: sinkList,
    rules,
  };
}

function hostProblem(code, message) {
  return problem({ code, message, source: CONTRACT_FILE, line: 0, column: 0 }, 0);
}

function describe(discovered, contractText) {
  const candidates = { source: [], sink: [] };
  for (const input of discovered.input_sites) {
    candidates.source.push({ kind: 'user_input', input, field_path: [] });
  }
  for (const capability of discovered.capabilities) {
    if (capability.kind === 'view') continue;
    if (capability.kind !== 'write') {
      candidates.source.push({ kind: 'capability_result', capability: capability.name, field_path: [] });
    }
    candidates.sink.push({ kind: 'capability_argument', capability: capability.name, field_path: [] });
  }

  let contract = { nodes: [], edges: [] };
  if (contractText.trim() !== '') {
    try {
      contract = JSON.parse(contractText);
    } catch (error) {
      return contractView(false, [hostProblem('JSON', 'The contract is not valid JSON. Fix it in the Text view: ' + error.message)], [], [], []);
    }
    if (!contract || !Array.isArray(contract.nodes) || !Array.isArray(contract.edges)) {
      return contractView(false, [hostProblem('FLOW_CONTRACT_INVALID', 'The contract needs a nodes list and an edges list. Fix it in the Text view.')], [], [], []);
    }
    if (contract.schema_version === 2) {
      if (!Array.isArray(contract.restrictions)) {
        return contractView(false, [hostProblem('FLOW_CONTRACT_INVALID', 'A schema_version 2 contract needs nodes, edges, and restrictions lists. Fix it in the Text view.')], [], [], []);
      }
      if (contract.allow_lists !== undefined && !Array.isArray(contract.allow_lists)) {
        return contractView(false, [hostProblem('FLOW_CONTRACT_INVALID', 'A schema_version 2 contract allow_lists member must be an array. Fix it in the Text view.')], [], [], []);
      }
      const hasAllowLists = Array.isArray(contract.allow_lists) && contract.allow_lists.length > 0;
      const hasOccurrence = contract.nodes.some((n) => n && n.endpoint && n.endpoint.kind === 'capability_occurrence');
      if (contract.restrictions.length > 0 || hasAllowLists || hasOccurrence) {
        return contractView(false, [hostProblem('FLOW_CONTRACT_V2', 'Visual editing supports schema_version 1 forbid edges. This schema_version 2 contract uses allow_only restrictions, allow_lists, or capability_occurrence endpoints — edit it in the Text view; Check and Run enforce all rules without dropping them.')], [], [], []);
      }
    }
  }

  const taken = new Set();
  const byKey = new Map();
  const endpoints = { source: [], sink: [] };
  // Nodes keep the IDs the contract gives them.
  for (const node of contract.nodes) {
    if (!node || (node.kind !== 'source' && node.kind !== 'sink') || !node.endpoint || typeof node.id !== 'string') {
      return contractView(false, [hostProblem('FLOW_CONTRACT_INVALID', 'Each node needs an id, a kind of source or sink, and an endpoint. Fix it in the Text view.')], [], [], []);
    }
    const key = node.kind + ' ' + canonical(node.endpoint);
    if (byKey.has(key) || taken.has(node.id)) continue;
    taken.add(node.id);
    const known = candidates[node.kind].some((candidate) => canonical(candidate) === canonical(node.endpoint));
    byKey.set(key, node.id);
    endpoints[node.kind].push(endpointRecord(node.kind, node.id, node.endpoint, known));
  }
  for (const role of ['source', 'sink']) {
    for (const endpoint of candidates[role]) {
      const key = role + ' ' + canonical(endpoint);
      if (byKey.has(key)) continue;
      const shown = describeEndpoint(endpoint);
      const suffix = endpoint.kind === 'user_input' ? '' : role === 'source' ? '_result' : '_argument';
      const id = nodeId(shown.name + suffix, taken);
      byKey.set(key, id);
      endpoints[role].push(endpointRecord(role, id, endpoint, true));
    }
  }
  const rules = contract.edges.map((edge, index) => ({
    key: 'r' + index,
    id: String((edge && edge.id) || ''),
    source: String((edge && edge.from) || ''),
    sink: String((edge && edge.to) || ''),
  }));
  return contractView(true, [], endpoints.source, endpoints.sink, rules);
}

async function describeContract(input) {
  const contractText = textField(input, 'contract');
  const response = await (await compiler()).compile({ operation: 'discover', entry: 'app.wodget', sources: sources(input) });
  if (response.status === 'rejected') {
    return contractView(false, response.diagnostics.map(problem), [], [], []);
  }
  if (response.status !== 'discovered') throw new Error('protocol');
  return describe(response, contractText);
}

async function compileProgram(input, run) {
  const contract = textField(input, 'contract');
  const request = {
    entry: 'app.wodget',
    sources: sources(input),
    policy: textField(input, 'policy'),
    target: 'wasm',
  };
  if (contract.trim() !== '') request.flow_contract = contract;
  const response = await (await compiler()).compile(request);
  if (response.status !== 'compiled' && response.status !== 'rejected') throw new Error('protocol');
  if (run && response.status === 'compiled') await preview(response);
  return compiled(response);
}

export function compilerCapability(ctx) {
  const operation = ctx && ctx.operation;
  return {
    async invoke(arg) {
      if (operation === 'describe_contract') return describeContract(arg);
      if (operation === 'compile_program') return compileProgram(arg, false);
      if (operation === 'run_program') return compileProgram(arg, true);
      throw new Error('Unknown compiler operation: ' + String(operation));
    },
    dispose() {},
  };
}
