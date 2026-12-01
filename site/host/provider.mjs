// Trusted host provider for the site app's `compile_program`, `run_program`
// and `describe_contract` capabilities (binding `wodget.compiler`). The app
// sees only typed values. Compilation runs in this page through the
// WebAssembly compiler; running a program hands its emitted files to a fresh
// sandboxed, opaque-origin frame that has no network access.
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

const CONTRACT_FILE = 'flow.contract.json';
const text = (value) => ({ tag: 'text', value: String(value) });
const number = (value) => ({ tag: 'number', value });
const bool = (value) => ({ tag: 'bool', value: Boolean(value) });
const list = (items) => ({ tag: 'list', items });
// Record fields are written in name order.
const record = (type, fields) => ({
  tag: 'record',
  type: 'types.wodget::' + type,
  fields: Object.keys(fields).sort().map((key) => [key, fields[key]]),
});

function member(value, name) {
  if (!value || value.tag !== 'record') throw new Error('Expected a record');
  const pair = value.fields.find(([key]) => key === name);
  if (!pair) throw new Error('Missing field ' + name);
  return pair[1];
}

function textField(value, name) {
  const field = member(value, name);
  if (field.tag !== 'text') throw new Error('Expected text in ' + name);
  return field.value;
}

// The entry source plus any modules the example compiles with it.
function sources(value) {
  const files = { 'app.wodget': textField(value, 'source') };
  const modules = member(value, 'modules');
  if (modules.tag !== 'list') throw new Error('Expected a module list');
  for (const file of modules.items) files[textField(file, 'path')] = textField(file, 'text');
  return files;
}

function problem(diagnostic, index) {
  return record('Problem', {
    id: number(index),
    code: text(diagnostic.code),
    message: text(diagnostic.message),
    file: text(diagnostic.source || 'app.wodget'),
    line: number(Number(diagnostic.line) || 0),
    column: number(Number(diagnostic.column) || 0),
  });
}

function compiled(response) {
  const ok = response.status === 'compiled';
  const flow = response.flow || null;
  return record('Compiled', {
    ok: bool(ok),
    problems: list((ok ? [] : response.diagnostics).map(problem)),
    outputs: list(ok ? Object.keys(response.files).sort().map(text) : []),
    flow_status: text(flow ? flow.status : 'not_reached'),
    rules: list((flow ? flow.rules : []).map((rule) => record('RuleResult', { id: text(rule.id), status: text(rule.status) }))),
  });
}

// Each run gets a new frame, so no state, timers or listeners survive from an
// earlier program. The frame is sandboxed without allow-same-origin.
function preview(files) {
  const panel = document.getElementById('preview-panel');
  const slot = document.getElementById('preview-slot');
  if (!panel || !slot) return;
  const frame = document.createElement('iframe');
  frame.setAttribute('sandbox', 'allow-scripts');
  frame.setAttribute('title', 'Preview of the compiled program');
  frame.className = 'preview-frame';
  const program = {
    kind: 'wodget-program',
    html: files['index.html'],
    css: files['app.css'] || '',
    scripts: [files['ses.js'], files['app.js']],
  };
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
    case 'host_effect':
      return { name: String(endpoint.effect), detail: 'host effect ' + endpoint.effect + path };
    default:
      return { name: String(endpoint.kind), detail: 'unknown endpoint' };
  }
}

function endpointRecord(role, id, endpoint, known) {
  const shown = describeEndpoint(endpoint);
  return record('ContractEndpoint', {
    id: text(id),
    role: text(role),
    kind: text(endpoint.kind),
    name: text(shown.name),
    detail: text(shown.detail),
    json: text(JSON.stringify(endpoint)),
    known: bool(known),
  });
}

function contractView(ok, problems, sourceList, sinkList, rules) {
  return record('ContractView', {
    ok: bool(ok),
    problems: list(problems),
    sources: list(sourceList),
    sinks: list(sinkList),
    rules: list(rules),
  });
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
  const rules = contract.edges.map((edge, index) => record('ContractRule', {
    key: text('r' + index),
    id: text(edge && edge.id),
    source: text(edge && edge.from),
    sink: text(edge && edge.to),
  }));
  return contractView(true, [], endpoints.source, endpoints.sink, rules);
}

async function describeContract(input) {
  const contractText = textField(input, 'contract');
  const response = (await compiler()).compile({ operation: 'discover', entry: 'app.wodget', sources: sources(input) });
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
  };
  if (contract.trim() !== '') request.flow_contract = contract;
  const response = (await compiler()).compile(request);
  if (response.status !== 'compiled' && response.status !== 'rejected') throw new Error('protocol');
  if (run && response.status === 'compiled') preview(response.files);
  return compiled(response);
}

export const compilerFactory = {
  create({ export_id }) {
    return {
      async invoke(input) {
        try {
          const value = export_id === 'describe_contract'
            ? await describeContract(input)
            : await compileProgram(input, export_id === 'run_program');
          return { tag: 'ok', value };
        } catch (error) {
          return { tag: 'failed', code: error && error.message === 'protocol' ? 'protocol' : 'unavailable' };
        }
      },
      dispose() {},
    };
  },
};
