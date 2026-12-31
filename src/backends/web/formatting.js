const formattingData = JSON.parse(program.formatting);

function formatBuiltin(a, name, args) {
  try {
    if (name === 'format_currency') {
      const option = formatObject(args[2], ['fraction', 'rounding']);
      const fraction = formatObject(option.fraction, ['tag', 'value']);
      const rule = fraction.tag === 'currency_default'
        ? {kind:'currency_default'} : {kind:fraction.tag, value:fraction.value};
      args = [args[0], args[1], {fraction:rule, rounding:option.rounding}];
    }
    return formatValue(name, args, formattingData);
  } catch (error) {
    // viewBinding preserves upper-case runtime codes. Keep action errors unchanged.
    const code = a.rendering && a.preparation ? 'FORMAT_REJECTED' : error.message;
    throw Object.assign(new Error(error.message), {code});
  }
}

// Local values are immutable. Keep the first value of each cell written by
// this action until its next view evaluation, never across a committed view.
const formatTurns = new WeakMap();
function formatSetState(a, token, path, value) {
  const key = 'state:' + path[0];
  return formatWrite(a, token, a.config.state[path[0]], key, key,
    () => setState(a, path, value));
}

function formatSetScope(a, token, path, field, value) {
  const key = 'scope:' + path + ':' + field[0];
  return formatWrite(a, token, instance(a, path).state[field[0]], key, 'state:' + field[0],
    () => setScope(a, path, field, value));
}

function formatWrite(a, token, field, key, dependency, write) {
  const before = field?.value;
  const result = write();
  const id = executions.get(token).id;
  let turn = formatTurns.get(a);
  if (turn?.id !== id) {
    turn = {id, cells:new Map()};
    formatTurns.set(a, turn);
    // A write with no view dependency may never cause a render.
    queueMicrotask(() => {
      if (!a.dirtyView && formatTurns.get(a) === turn) formatTurns.delete(a);
    });
  }
  const revision = version(a, key);
  let cell = turn.cells.get(field);
  if (!cell || cell.revision !== revision - 1) cell = {before, key, dependency};
  cell.revision = revision;
  turn.cells.set(field, cell);
  return result;
}

function formatRefresh(a) {
  const turn = formatTurns.get(a);
  formatTurns.delete(a);
  try {
    refresh(a);
  } catch (error) {
    if (error.code === 'FORMAT_REJECTED' && turn) {
      for (const [field, cell] of turn.cells) {
        // Never overwrite a newer edit or rewind stale-action detection.
        if (version(a, cell.key) !== cell.revision) continue;
        field.value = cell.before;
        a.versions.set(cell.key, cell.revision + 1);
        invalidate(a, cell.dependency);
      }
    }
    // The failed candidate still drops its queued outputs. Invalidation
    // schedules a fresh render of the restored state through the normal path.
    throw error;
  }
}
