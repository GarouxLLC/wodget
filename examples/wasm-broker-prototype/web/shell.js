'use strict';

// Thin synchronous JS DOM shell.
//
// Architectural boundary:
//   - Owns controlled inputs (IME composition safety, caret preservation),
//     keyboard-navigable tabs, filterable listbox, pointer/keyboard reorder
//     board, native <dialog>.showModal() + focus restoration, anchored popover
//     geometry, synchronous preventDefault() shortcuts/form handling, and
//     local DOM patching.
//   - Contains ZERO security policy, ZERO WebAssembly references, and ZERO
//     network/fetch calls.
//   - Emits high-level effect intents ONLY when the user explicitly submits
//     or triggers an effect boundary action.

const utf8Encoder = new TextEncoder();
const controlStates = new WeakMap();

function utf8ByteLength(text) {
  return utf8Encoder.encode(text).length;
}

function hasControlChars(text) {
  return /[\u0000-\u001f\u007f-\u009f]/u.test(text);
}

/**
 * Installs Wodget-style controlled-input semantics (modeled on
 * `src/backends/web/controls.rs`): native edit buffers stay in the DOM,
 * IME composition is never clobbered, and acknowledged edits never rewrite
 * `el.value`, preserving native caret position and undo history.
 */
function installControlledText(el, options) {
  const state = {
    model: el.value,
    draft: false,
    invalid: false,
    composing: false,
    superseded: false,
    writes: 0,
    echoes: new Set(),
    maxBytes: options.maxBytes,
    pattern: options.pattern || null,
    onChange: options.onChange,
    onUiEvent: options.onUiEvent,
  };
  controlStates.set(el, state);

  function validate(text) {
    const bytes = utf8ByteLength(text);
    if (bytes > state.maxBytes) {
      return { ok: false, bytes, reason: `exceeds ${state.maxBytes} UTF-8 bytes` };
    }
    if (hasControlChars(text)) {
      return { ok: false, bytes, reason: 'contains disallowed control bytes' };
    }
    if (state.pattern && text.length > 0 && !state.pattern.test(text)) {
      return { ok: false, bytes, reason: options.patternMessage || 'invalid syntax' };
    }
    return { ok: true, bytes, reason: 'valid' };
  }

  function writeControl(text) {
    if (el.value === text) return;
    el.value = text;
    state.writes += 1;
  }

  function patch(nextValue) {
    const changed = !Object.is(state.model, nextValue);
    state.model = nextValue;
    if (state.composing) {
      if (changed) state.superseded = true;
      return;
    }
    if (state.draft && !changed) return;
    if (state.draft && state.echoes.has(nextValue)) return;
    state.echoes.clear();
    state.draft = false;
    state.invalid = false;
    writeControl(nextValue);
  }

  function publish(eventName) {
    state.onUiEvent(eventName);
    state.draft = true;
    state.echoes.add(el.value);
    const check = validate(el.value);
    state.invalid = !check.ok;
    el.setAttribute('aria-invalid', state.invalid ? 'true' : 'false');
    if (check.ok) {
      state.model = el.value;
    }
    state.onChange({
      value: el.value,
      model: state.model,
      valid: check.ok,
      bytes: check.bytes,
      reason: check.reason,
      writes: state.writes,
      selectionStart: el.selectionStart,
      selectionEnd: el.selectionEnd,
    });
  }

  el.addEventListener('compositionstart', () => {
    state.onUiEvent('compositionstart');
    state.composing = true;
    state.draft = true;
    state.superseded = false;
  });

  el.addEventListener('compositionend', () => {
    state.composing = false;
    if (state.superseded) {
      state.superseded = false;
      state.draft = false;
      writeControl(state.model);
      return;
    }
    publish('compositionend');
  });

  el.addEventListener('input', (event) => {
    if (state.composing || event.isComposing) {
      state.onUiEvent('input:composing');
      return;
    }
    publish('input');
  });

  const initial = validate(el.value);
  state.invalid = !initial.ok;
  el.setAttribute('aria-invalid', state.invalid ? 'true' : 'false');

  return {
    getState() {
      return {
        value: el.value,
        model: state.model,
        valid: !state.invalid && !state.composing,
        composing: state.composing,
        writes: state.writes,
        selectionStart: el.selectionStart,
        selectionEnd: el.selectionEnd,
        bytes: utf8ByteLength(el.value),
      };
    },
    patch,
    reset(value) {
      state.echoes.clear();
      state.draft = false;
      state.composing = false;
      state.superseded = false;
      writeControl(value);
      publish('reset');
    },
  };
}

/**
 * Mounts the policy-free synchronous UI shell onto the document and wires it
 * to an injected effect handler callback (`onEffectIntent`).
 */
export function mountShell(root, handlers) {
  const uiTelemetry = {
    uiEventsHandled: 0,
    preventDefaultCalls: 0,
    domPatches: 0,
    tabSwitches: 0,
    listboxSelections: 0,
    boardReorders: 0,
    dialogCycles: 0,
    popoverToggles: 0,
    inUiTurn: false,
  };

  const els = {
    form: root.querySelector('#effect-form'),
    recordInput: root.querySelector('#record-id'),
    queryInput: root.querySelector('#query-text'),
    payloadInput: root.querySelector('#payload-text'),
    recordStatus: root.querySelector('#record-status'),
    queryStatus: root.querySelector('#query-status'),
    payloadStatus: root.querySelector('#payload-status'),
    previewText: root.querySelector('#live-preview'),
    shortcutStatus: root.querySelector('#shortcut-status'),
    queryBtn: root.querySelector('#btn-query'),
    mutateBtn: root.querySelector('#btn-mutate'),
    retryBtn: root.querySelector('#btn-retry'),
    matrixBtn: root.querySelector('#btn-run-matrix'),
    tabs: Array.from(root.querySelectorAll('[role="tab"]')),
    panels: Array.from(root.querySelectorAll('[role="tabpanel"]')),
    listboxFilter: root.querySelector('#listbox-filter'),
    listbox: root.querySelector('#record-listbox'),
    listboxSelected: root.querySelector('#listbox-selected'),
    reorderBoard: root.querySelector('#reorder-board'),
    boardOrder: root.querySelector('#board-order'),
    openDialogBtn: root.querySelector('#btn-open-dialog'),
    togglePopoverBtn: root.querySelector('#btn-toggle-popover'),
    overlayStatus: root.querySelector('#overlay-status'),
    popover: root.querySelector('#anchored-popover'),
    dialog: root.querySelector('#confirm-dialog'),
    dialogApply: root.querySelector('#dialog-apply'),
    dialogCancel: root.querySelector('#dialog-cancel'),
    metricUiEvents: root.querySelector('#metric-ui-events'),
    metricWasmUi: root.querySelector('#metric-wasm-ui'),
    metricWasmEffect: root.querySelector('#metric-wasm-effect'),
    metricNativeFetch: root.querySelector('#metric-native-fetch'),
    metricControlWrites: root.querySelector('#metric-control-writes'),
    metricCaret: root.querySelector('#metric-caret'),
    metricWasmUs: root.querySelector('#metric-wasm-us'),
    metricFetchUs: root.querySelector('#metric-fetch-us'),
    auditBody: root.querySelector('#audit-body'),
    statusBadge: root.querySelector('#runtime-badge'),
  };

  let activeTabIndex = 0;
  let dialogOpener = null;
  let popoverOpen = false;
  let draggedCard = null;

  function runUiTurn(fn) {
    uiTelemetry.inUiTurn = true;
    try {
      return fn();
    } finally {
      uiTelemetry.inUiTurn = false;
    }
  }

  function recordUiEvent() {
    uiTelemetry.uiEventsHandled += 1;
    els.metricUiEvents.textContent = String(uiTelemetry.uiEventsHandled);
    els.shortcutStatus.textContent = `preventDefault: ${uiTelemetry.preventDefaultCalls}`;
    uiTelemetry.domPatches += 2;
  }

  function syncPreviewAndButtons() {
    const rec = recordCtrl.getState();
    const qry = queryCtrl.getState();
    const pay = payloadCtrl.getState();
    const allValid = rec.valid && qry.valid && pay.valid && rec.value.length > 0;
    els.queryBtn.disabled = !allValid;
    els.mutateBtn.disabled = !allValid;
    els.previewText.textContent =
      `/api/records/${rec.value || '<empty>'}?q=${encodeURIComponent(qry.value)}  |  bytes=${pay.bytes}`;
    els.metricControlWrites.textContent = String(rec.writes + qry.writes + pay.writes);
    els.metricCaret.textContent = `${qry.selectionStart ?? '-'}:${qry.selectionEnd ?? '-'}`;
    uiTelemetry.domPatches += 4;
  }

  function updateOverlayStatus() {
    els.overlayStatus.textContent =
      `Dialog: ${els.dialog.open ? 'open' : 'closed'} | Popover: ${popoverOpen ? 'open' : 'closed'}`;
    uiTelemetry.domPatches += 1;
  }

  // --- 1. Controlled inputs (IME + caret preservation) ---
  const recordCtrl = installControlledText(els.recordInput, {
    maxBytes: 32,
    pattern: /^[A-Za-z0-9_-]+$/,
    patternMessage: 'alphanumeric, _ or - only (no /, %, ..)',
    onUiEvent: () => runUiTurn(recordUiEvent),
    onChange(info) {
      runUiTurn(() => {
        els.recordStatus.textContent = `${info.bytes}/32 B — ${info.reason}`;
        els.recordStatus.className = info.valid ? 'status-ok' : 'status-err';
        syncPreviewAndButtons();
      });
    },
  });

  const queryCtrl = installControlledText(els.queryInput, {
    maxBytes: 64,
    onUiEvent: () => runUiTurn(recordUiEvent),
    onChange(info) {
      runUiTurn(() => {
        els.queryStatus.textContent = `${info.bytes}/64 B — ${info.reason}`;
        els.queryStatus.className = info.valid ? 'status-ok' : 'status-err';
        syncPreviewAndButtons();
      });
    },
  });

  const payloadCtrl = installControlledText(els.payloadInput, {
    maxBytes: 256,
    onUiEvent: () => runUiTurn(recordUiEvent),
    onChange(info) {
      runUiTurn(() => {
        els.payloadStatus.textContent = `${info.bytes}/256 B — ${info.reason}`;
        els.payloadStatus.className = info.valid ? 'status-ok' : 'status-err';
        syncPreviewAndButtons();
      });
    },
  });

  // --- 2. Keyboard-navigable Tabs (roving tabindex + preventDefault) ---
  function activateTab(nextIndex, moveFocus) {
    const clamped = (nextIndex + els.tabs.length) % els.tabs.length;
    if (clamped !== activeTabIndex) {
      uiTelemetry.tabSwitches += 1;
    }
    activeTabIndex = clamped;
    els.tabs.forEach((tab, idx) => {
      const selected = idx === clamped;
      tab.setAttribute('aria-selected', selected ? 'true' : 'false');
      tab.tabIndex = selected ? 0 : -1;
      const panelId = tab.getAttribute('aria-controls');
      const panel = root.querySelector(`#${panelId}`);
      if (panel) panel.hidden = !selected;
    });
    if (moveFocus) els.tabs[clamped].focus();
    uiTelemetry.domPatches += els.tabs.length * 2;
  }

  els.tabs.forEach((tab, idx) => {
    tab.addEventListener('click', () => runUiTurn(() => {
      recordUiEvent();
      activateTab(idx, false);
    }));
    tab.addEventListener('keydown', (event) => runUiTurn(() => {
      recordUiEvent();
      if (event.key === 'ArrowRight') {
        event.preventDefault();
        uiTelemetry.preventDefaultCalls += 1;
        activateTab(idx + 1, true);
      } else if (event.key === 'ArrowLeft') {
        event.preventDefault();
        uiTelemetry.preventDefaultCalls += 1;
        activateTab(idx - 1, true);
      } else if (event.key === 'Home') {
        event.preventDefault();
        uiTelemetry.preventDefaultCalls += 1;
        activateTab(0, true);
      } else if (event.key === 'End') {
        event.preventDefault();
        uiTelemetry.preventDefaultCalls += 1;
        activateTab(els.tabs.length - 1, true);
      }
      els.shortcutStatus.textContent = `preventDefault: ${uiTelemetry.preventDefaultCalls}`;
    }));
  });

  // --- 3. Filterable Keyboard Listbox (preventDefault + live selection) ---
  function visibleOptions() {
    return Array.from(els.listbox.querySelectorAll('[role="option"]')).filter((opt) => !opt.hidden);
  }

  function setActiveOption(option) {
    for (const opt of els.listbox.querySelectorAll('[role="option"]')) {
      opt.classList.toggle('active', opt === option);
    }
    if (option && option.id) {
      els.listbox.setAttribute('aria-activedescendant', option.id);
    } else {
      els.listbox.removeAttribute('aria-activedescendant');
    }
    uiTelemetry.domPatches += 1;
  }

  function selectOption(option) {
    if (!option) return;
    for (const opt of els.listbox.querySelectorAll('[role="option"]')) {
      opt.setAttribute('aria-selected', opt === option ? 'true' : 'false');
    }
    setActiveOption(option);
    const id = option.dataset.record;
    els.listboxSelected.textContent = `Selected: ${id}`;
    uiTelemetry.listboxSelections += 1;
    recordCtrl.reset(id);
  }

  els.listboxFilter.addEventListener('input', () => runUiTurn(() => {
    recordUiEvent();
    const needle = els.listboxFilter.value.trim().toLowerCase();
    for (const opt of els.listbox.querySelectorAll('[role="option"]')) {
      opt.hidden = needle.length > 0 && !opt.textContent.toLowerCase().includes(needle);
    }
    const visible = visibleOptions();
    if (visible.length > 0) setActiveOption(visible[0]);
    uiTelemetry.domPatches += 4;
  }));

  function handleListboxKey(event) {
    const visible = visibleOptions();
    if (visible.length === 0) return;
    const currentIndex = Math.max(0, visible.findIndex((o) => o.classList.contains('active')));
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      uiTelemetry.preventDefaultCalls += 1;
      setActiveOption(visible[(currentIndex + 1) % visible.length]);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      uiTelemetry.preventDefaultCalls += 1;
      setActiveOption(visible[(currentIndex - 1 + visible.length) % visible.length]);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      uiTelemetry.preventDefaultCalls += 1;
      selectOption(visible[currentIndex]);
    } else if (event.key === 'Escape' && els.listboxFilter.value.length > 0) {
      event.preventDefault();
      uiTelemetry.preventDefaultCalls += 1;
      els.listboxFilter.value = '';
      for (const opt of els.listbox.querySelectorAll('[role="option"]')) opt.hidden = false;
      setActiveOption(visibleOptions()[0]);
    }
    els.shortcutStatus.textContent = `preventDefault: ${uiTelemetry.preventDefaultCalls}`;
  }

  els.listbox.addEventListener('keydown', (event) => runUiTurn(() => {
    recordUiEvent();
    handleListboxKey(event);
  }));
  els.listboxFilter.addEventListener('keydown', (event) => runUiTurn(() => {
    if (['ArrowDown', 'ArrowUp', 'Enter', 'Escape'].includes(event.key)) {
      recordUiEvent();
      handleListboxKey(event);
    }
  }));
  els.listbox.addEventListener('click', (event) => runUiTurn(() => {
    const opt = event.target.closest('[role="option"]');
    if (!opt || opt.hidden) return;
    recordUiEvent();
    selectOption(opt);
  }));

  // --- 4. Pointer-Capture + Keyboard Reorder Board (modeled on crm-board) ---
  function readBoardOrder() {
    return Array.from(els.reorderBoard.querySelectorAll('li')).map((li) => li.dataset.card);
  }

  function updateBoardStatus() {
    els.boardOrder.textContent = `Order: ${readBoardOrder().join(', ')}`;
    uiTelemetry.domPatches += 1;
  }

  function moveCard(li, delta) {
    const items = Array.from(els.reorderBoard.querySelectorAll('li'));
    const idx = items.indexOf(li);
    const target = idx + delta;
    if (idx < 0 || target < 0 || target >= items.length) return;
    if (delta < 0) {
      els.reorderBoard.insertBefore(li, items[target]);
    } else {
      els.reorderBoard.insertBefore(li, items[target].nextSibling);
    }
    li.focus();
    uiTelemetry.boardReorders += 1;
    updateBoardStatus();
  }

  els.reorderBoard.addEventListener('keydown', (event) => runUiTurn(() => {
    const li = event.target.closest('li[data-card]');
    if (!li) return;
    if (event.altKey && event.key === 'ArrowUp') {
      event.preventDefault();
      uiTelemetry.preventDefaultCalls += 1;
      recordUiEvent();
      moveCard(li, -1);
    } else if (event.altKey && event.key === 'ArrowDown') {
      event.preventDefault();
      uiTelemetry.preventDefaultCalls += 1;
      recordUiEvent();
      moveCard(li, 1);
    }
    els.shortcutStatus.textContent = `preventDefault: ${uiTelemetry.preventDefaultCalls}`;
  }));

  els.reorderBoard.addEventListener('pointerdown', (event) => runUiTurn(() => {
    const li = event.target.closest('li[data-card]');
    if (!li) return;
    recordUiEvent();
    draggedCard = li;
    li.classList.add('dragging');
    try { li.setPointerCapture(event.pointerId); } catch {}
  }));

  els.reorderBoard.addEventListener('pointermove', (event) => runUiTurn(() => {
    if (!draggedCard) return;
    const siblings = Array.from(els.reorderBoard.querySelectorAll('li'));
    for (const item of siblings) {
      if (item === draggedCard) continue;
      const rect = item.getBoundingClientRect();
      if (event.clientY >= rect.top && event.clientY <= rect.bottom) {
        const before = event.clientY < rect.top + rect.height / 2;
        els.reorderBoard.insertBefore(draggedCard, before ? item : item.nextSibling);
        uiTelemetry.boardReorders += 1;
        updateBoardStatus();
        break;
      }
    }
  }));

  const endDrag = () => runUiTurn(() => {
    if (!draggedCard) return;
    recordUiEvent();
    draggedCard.classList.remove('dragging');
    draggedCard = null;
  });
  els.reorderBoard.addEventListener('pointerup', endDrag);
  els.reorderBoard.addEventListener('pointercancel', endDrag);

  // --- 5. Native Modal <dialog> & Anchored Popover ---
  function closePopover(restoreFocus) {
    if (!popoverOpen) return;
    popoverOpen = false;
    if (typeof els.popover.hidePopover === 'function') {
      try { els.popover.hidePopover(); } catch {}
    } else {
      els.popover.hidden = true;
    }
    els.togglePopoverBtn.setAttribute('aria-expanded', 'false');
    if (restoreFocus) els.togglePopoverBtn.focus();
    updateOverlayStatus();
  }

  function openPopover() {
    const rect = els.togglePopoverBtn.getBoundingClientRect();
    const top = Math.min(window.innerHeight - 140, rect.bottom + 6);
    const left = Math.min(window.innerWidth - 220, Math.max(8, rect.left));
    els.popover.style.top = `${top}px`;
    els.popover.style.left = `${left}px`;
    if (typeof els.popover.showPopover === 'function') {
      els.popover.showPopover();
    } else {
      els.popover.hidden = false;
    }
    popoverOpen = true;
    els.togglePopoverBtn.setAttribute('aria-expanded', 'true');
    uiTelemetry.popoverToggles += 1;
    updateOverlayStatus();
    const firstItem = els.popover.querySelector('[role="menuitem"]');
    if (firstItem) firstItem.focus();
  }

  els.togglePopoverBtn.addEventListener('click', () => runUiTurn(() => {
    recordUiEvent();
    if (popoverOpen) closePopover(true);
    else openPopover();
  }));

  els.popover.addEventListener('click', (event) => runUiTurn(() => {
    const item = event.target.closest('[data-popover-action]');
    if (!item) return;
    recordUiEvent();
    const action = item.dataset.popoverAction;
    if (action === 'load-rec-02') recordCtrl.reset('rec-02');
    else if (action === 'load-rec-03') recordCtrl.reset('rec-03');
    closePopover(true);
  }));

  els.popover.addEventListener('keydown', (event) => runUiTurn(() => {
    if (event.key === 'Escape') {
      event.preventDefault();
      uiTelemetry.preventDefaultCalls += 1;
      recordUiEvent();
      closePopover(true);
    }
  }));

  els.openDialogBtn.addEventListener('click', () => runUiTurn(() => {
    recordUiEvent();
    closePopover(false);
    dialogOpener = els.openDialogBtn;
    if (!els.dialog.open) {
      els.dialog.showModal();
      uiTelemetry.dialogCycles += 1;
      updateOverlayStatus();
    }
  }));

  els.dialogApply.addEventListener('click', () => runUiTurn(() => {
    recordUiEvent();
    recordCtrl.reset('rec-04');
    els.dialog.close('apply');
  }));

  els.dialogCancel.addEventListener('click', () => runUiTurn(() => {
    recordUiEvent();
    els.dialog.close('cancel');
  }));

  els.dialog.addEventListener('cancel', (event) => runUiTurn(() => {
    event.preventDefault();
    uiTelemetry.preventDefaultCalls += 1;
    recordUiEvent();
    els.dialog.close('escape');
  }));

  els.dialog.addEventListener('click', (event) => runUiTurn(() => {
    if (event.target !== els.dialog) return;
    const rect = els.dialog.getBoundingClientRect();
    const inside =
      event.clientX >= rect.left &&
      event.clientX <= rect.right &&
      event.clientY >= rect.top &&
      event.clientY <= rect.bottom;
    if (!inside) {
      recordUiEvent();
      els.dialog.close('backdrop');
    }
  }));

  els.dialog.addEventListener('close', () => runUiTurn(() => {
    recordUiEvent();
    updateOverlayStatus();
    if (dialogOpener && dialogOpener.isConnected) {
      dialogOpener.focus();
    }
    dialogOpener = null;
  }));

  // --- 6. Synchronous preventDefault() keyboard shortcuts ---
  root.addEventListener('keydown', (event) => {
    let submitIntent = false;
    runUiTurn(() => {
      recordUiEvent();
      if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
        event.preventDefault();
        uiTelemetry.preventDefaultCalls += 1;
        els.shortcutStatus.textContent = `preventDefault: ${uiTelemetry.preventDefaultCalls}`;
        if (!els.queryBtn.disabled) {
          submitIntent = true;
        }
      } else if (
        event.key === 'Escape' &&
        !els.dialog.open &&
        !popoverOpen &&
        document.activeElement === els.queryInput
      ) {
        event.preventDefault();
        uiTelemetry.preventDefaultCalls += 1;
        els.shortcutStatus.textContent = `preventDefault: ${uiTelemetry.preventDefaultCalls}`;
        queryCtrl.reset('');
      }
    });
    if (submitIntent) {
      emitIntent('query');
    }
  });

  for (const input of [els.recordInput, els.queryInput, els.payloadInput]) {
    input.addEventListener('keyup', () => runUiTurn(() => {
      recordUiEvent();
      syncPreviewAndButtons();
    }));
    input.addEventListener('click', () => runUiTurn(() => {
      recordUiEvent();
      syncPreviewAndButtons();
    }));
  }

  // --- 7. Explicit Effect Boundary Intent Emission ---
  function emitIntent(kind) {
    const rec = recordCtrl.getState();
    const qry = queryCtrl.getState();
    const pay = payloadCtrl.getState();
    if (!rec.valid || !qry.valid || !pay.valid || rec.value.length === 0) {
      return;
    }
    handlers.onEffectIntent({
      kind,
      recordId: rec.value,
      queryText: qry.value,
      payloadText: pay.value,
    });
  }

  els.form.addEventListener('submit', (event) => {
    event.preventDefault();
    runUiTurn(() => {
      uiTelemetry.preventDefaultCalls += 1;
      recordUiEvent();
    });
    emitIntent('query');
  });

  els.mutateBtn.addEventListener('click', () => {
    runUiTurn(recordUiEvent);
    emitIntent('mutation');
  });

  els.retryBtn.addEventListener('click', () => {
    runUiTurn(recordUiEvent);
    handlers.onEffectIntent({
      kind: 'retry',
      recordId: recordCtrl.getState().value || 'rec-01',
      queryText: queryCtrl.getState().value || 'retry-check',
      payloadText: payloadCtrl.getState().value,
    });
  });

  els.matrixBtn.addEventListener('click', () => {
    runUiTurn(recordUiEvent);
    handlers.onRunMatrix();
  });

  for (const btn of root.querySelectorAll('[data-attack]')) {
    btn.addEventListener('click', () => {
      runUiTurn(recordUiEvent);
      handlers.onRunAttack(btn.dataset.attack);
    });
  }

  syncPreviewAndButtons();
  updateBoardStatus();
  updateOverlayStatus();

  return {
    isInUiTurn() {
      return uiTelemetry.inUiTurn;
    },
    getUiSnapshot() {
      return {
        uiEventsHandled: uiTelemetry.uiEventsHandled,
        preventDefaultCalls: uiTelemetry.preventDefaultCalls,
        domPatches: uiTelemetry.domPatches,
        tabSwitches: uiTelemetry.tabSwitches,
        listboxSelections: uiTelemetry.listboxSelections,
        boardReorders: uiTelemetry.boardReorders,
        dialogCycles: uiTelemetry.dialogCycles,
        popoverToggles: uiTelemetry.popoverToggles,
        activeTabIndex,
        boardOrder: readBoardOrder(),
        dialogOpen: els.dialog.open,
        popoverOpen,
        record: recordCtrl.getState(),
        query: queryCtrl.getState(),
        payload: payloadCtrl.getState(),
      };
    },
    setBadge(state, text) {
      els.statusBadge.dataset.state = state;
      els.statusBadge.textContent = text;
    },
    updateEffectTelemetry(stats) {
      els.metricWasmUi.textContent = String(stats.wasmCallsDuringUi);
      els.metricWasmEffect.textContent = String(stats.wasmCallsOnEffectBoundary);
      els.metricNativeFetch.textContent = String(stats.nativeFetchDispatches);
      els.metricWasmUs.textContent =
        stats.lastWasmUs === null ? '—' : `${stats.lastWasmUs.toFixed(1)} µs`;
      els.metricFetchUs.textContent =
        stats.lastFetchUs === null ? '—' : `${stats.lastFetchUs.toFixed(1)} µs`;
      const wasmUiCard = els.metricWasmUi.closest('.metric');
      if (wasmUiCard) {
        wasmUiCard.dataset.tone = stats.wasmCallsDuringUi === 0 ? 'ok' : 'danger';
      }
    },
    appendAuditRow(entry) {
      const tr = document.createElement('tr');
      const cells = [
        entry.step,
        entry.scenario,
        entry.observation,
        entry.dispatched ? 'YES (fetch)' : 'NO (blocked)',
        entry.wasmUs !== null ? `${entry.wasmUs.toFixed(1)} µs` : '—',
        entry.fetchUs !== null ? `${entry.fetchUs.toFixed(1)} µs` : '—',
        entry.detail,
      ];
      cells.forEach((text, index) => {
        const td = document.createElement('td');
        if (index === 2) {
          const span = document.createElement('span');
          span.className = `tag ${entry.tone || 'info'}`;
          span.textContent = text;
          td.append(span);
        } else {
          td.textContent = text;
        }
        tr.append(td);
      });
      els.auditBody.prepend(tr);
    },
  };
}
