//! Native event observation and capture during replay and confirmation.
use std::fmt::Write;

/// Generate narrow, positional writers. Fixed layouts allocate exactly one
/// byte array and one view per call. An event may be held during replay,
/// so the returned array must never alias the next event.
pub(super) fn writers() -> String {
    let mut out = String::new();
    macro_rules! emit {
        ($($tag:literal $kind:ident { $($field:ident : $wire:ident),+ })+) => {
            $( writer(&mut out, $tag, stringify!($kind),
                &[$((stringify!($field), stringify!($wire))),+]); )+
        };
    }
    wodget_dom_vocab::dom_event_payloads!(emit);
    out
}

fn writer(out: &mut String, tag: u8, name: &str, fields: &[(&str, &str)]) {
    write!(out, "function dom{name}(lid").unwrap();
    for (field, _) in fields {
        write!(out, ",{field}").unwrap();
    }
    out.push_str("){\n");
    if fields
        .iter()
        .any(|(_, ty)| matches!(*ty, "str" | "optional_f64"))
    {
        writeln!(out, "const w=new BW(128);w.u8(0);w.u32(lid);w.u8({tag});").unwrap();
        for (field, ty) in fields {
            match *ty {
                "bool" => writeln!(out, "w.u8({field}?1:0);"),
                "optional_f64" => writeln!(
                    out,
                    "if(Number.isFinite({field})){{w.u8(1);w.f64({field});}}else w.u8(0);"
                ),
                "str" | "u8" | "u32" | "i32" | "f64" => writeln!(out, "w.{ty}({field});"),
                _ => unreachable!("unknown native event field"),
            }
            .unwrap();
        }
        out.push_str("return w.out();}\n");
        return;
    }
    // Byte zero is the actor DomEvent discriminant. The listener ID
    // occupies bytes 1..5 and the payload discriminant occupies byte 5.
    let mut pos = 6;
    let mut body = String::new();
    for (field, ty) in fields {
        let (setter, width) = match *ty {
            "bool" | "u8" => ("setUint8", 1),
            "i32" => ("setInt32", 4),
            "u32" => ("setUint32", 4),
            "f64" => ("setFloat64", 8),
            _ => unreachable!("unknown fixed event field"),
        };
        writeln!(body, "v.{setter}({pos},{field},true);").unwrap();
        pos += width;
    }
    writeln!(out,"const b=new Uint8Array({pos}),v=new DataView(b.buffer);v.setUint32(1,lid,true);b[5]={tag};\n{body}return b;}}").unwrap();
}

pub(super) const HYDRATION_EVENTS: &str = r#"
  function measureStrictEventBytes(item) {
    if (!item || typeof item !== 'object') return 16;
    if (item.kind === 'encoded') {
      return item.payload && typeof item.payload.byteLength === 'number'
        ? Math.max(16, item.payload.byteLength)
        : 16;
    }
    if (item.kind === 'json') {
      try {
        return Math.max(16, enc.encode(JSON.stringify(item.json ?? null)).byteLength);
      } catch {
        return 64;
      }
    }
    if (item.kind === 'journal_edit') {
      const e = item.entry;
      if (!e || typeof e !== 'object') return 16;
      if (e.kind === 'text' && typeof e.value === 'string') {
        return Math.max(16, enc.encode(e.value).byteLength);
      }
      if (e.kind === 'select' && Array.isArray(e.values)) {
        let total = 16;
        for (const v of e.values) total += enc.encode(String(v)).byteLength;
        return total;
      }
      return 32;
    }
    return 16;
  }

  function queueStrictEvent(item, prepend = false) {
    if (stats.disposed || !strictHydrationHold) return false;
    const itemBytes = measureStrictEventBytes(item);
    if (pendingStrictEvents.length >= MAX_PENDING_STRICT_EVENTS) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    if (pendingStrictBytes + itemBytes > MAX_PENDING_STRICT_BYTES) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    pendingStrictBytes += itemBytes;
    if (prepend) pendingStrictEvents.unshift(item);
    else pendingStrictEvents.push(item);
    return true;
  }

  function assertStrictQueueWithinBounds() {
    if (!pendingStrictOverflowReason && strictHydrationHold) {
      const peeked = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.peekEdits === 'function'
        ? preHydrateJournal.peekEdits(rootEl)
        : [];
      if (peeked.length > 0) {
        if (pendingStrictEvents.length + peeked.length > MAX_PENDING_STRICT_EVENTS) {
          pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
          recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
        } else {
          let extraBytes = 0;
          for (let i = 0; i < peeked.length; i++) {
            extraBytes += measureStrictEventBytes({ kind: 'journal_edit', entry: peeked[i] });
            if (pendingStrictBytes + extraBytes > MAX_PENDING_STRICT_BYTES) {
              pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
              recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
              break;
            }
          }
        }
      }
    }
    if (pendingStrictOverflowReason) {
      const err = new Error(pendingStrictOverflowReason);
      err.code = 'STRICT_HYDRATION_QUEUE_OVERFLOW';
      throw err;
    }
  }

  function ingestPreHydrateJournalIntoStrictQueue() {
    if (!strictHydrationHold) return;
    const preEdits = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.takeEdits === 'function'
      ? preHydrateJournal.takeEdits(rootEl)
      : [];
    for (let i = preEdits.length - 1; i >= 0; i--) {
      queueStrictEvent({ kind: 'journal_edit', entry: preEdits[i] }, true);
    }
    if (rootEl) rootEl._wodgetStrictBound = true;
  }

  function flushPendingListeners() {
    if (stats.disposed || strictHydrationHold || isHydrationGateBlocked()) return;
    if (pendingListeners.size > 0) {
      const staged = Array.from(pendingListeners.values());
      pendingListeners.clear();
      for (const rec of staged) {
        if (stats.disposed) break;
        if (isActorFaulted(rec.actorIdx)) continue;
        if (actorNodesMap(rec.actorIdx).get(rec.id) !== rec.el) continue;
        installDomListener(rec.actorIdx, rec.id, rec.ev, rec.lid, rec.flags, rec.el);
      }
    }
    if (pendingCompositionEls.size > 0) {
      const compList = Array.from(pendingCompositionEls.values());
      pendingCompositionEls.clear();
      for (const rec of compList) {
        if (stats.disposed) break;
        if (isActorFaulted(rec.actorIdx)) continue;
        if (actorNodesMap(rec.actorIdx).get(rec.id) !== rec.el) continue;
        attachCompositionListeners(rec.el);
      }
    }
    if (pendingAuxBindings.size > 0) {
      const auxList = Array.from(pendingAuxBindings.values());
      pendingAuxBindings.clear();
      for (const rec of auxList) {
        if (stats.disposed) break;
        if (rec.actorIdx !== null && rec.actorIdx >= 0 && isActorFaulted(rec.actorIdx)) continue;
        if (!rec.el || !rec.el.isConnected) continue;
        try { rec.bindFn(rec.el); } catch {}
      }
    }
  }

  function flushDeferredHostViews() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || deferredHostViewSyncs.length === 0) return;
    const list = deferredHostViewSyncs.splice(0, deferredHostViewSyncs.length);
    for (const [hid, hop, hlid, harg, hActor] of list) {
      if (stats.disposed) break;
      syncHostView(hid, hop, hlid, harg, hActor);
    }
  }

  function flushDeferredImgNotifies() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || deferredImgNotifies.length === 0) return;
    const list = deferredImgNotifies.splice(0, deferredImgNotifies.length);
    for (const entry of list) {
      if (stats.disposed) break;
      try { (typeof entry === 'function' ? entry : entry.run)(); } catch {}
    }
  }

  function flushPendingDomActivations() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || pendingDomActivations.length === 0) return;
    const list = pendingDomActivations.splice(0, pendingDomActivations.length);
    for (const entry of list) {
      if (stats.disposed) break;
      try { (typeof entry === 'function' ? entry : entry.run)(); } catch {}
    }
  }

  function flushPendingStrictEvents(savedFocus = undefined) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    if (pendingStrictEvents.length > 0) {
      const queued = pendingStrictEvents.splice(0, pendingStrictEvents.length);
      pendingStrictBytes = 0;
      pendingStrictOverflowReason = null;
      for (const item of queued) {
        if (stats.disposed) break;
        if (item.kind === 'journal_edit') {
          if (typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.replaySingleEdit === 'function') {
            preHydrateJournal.replaySingleEdit(rootEl, item.entry, getAllListeners());
          }
          continue;
        }
        if (item.kind === 'dom_activation') {
          item.run();
          continue;
        }
        if (isActorFaulted(item.actorIdx)) continue;
        if (item.kind === 'json') {
          dispatchJsonEventForActor(item.actorIdx, item.lid, item.json, true);
        } else if (item.kind === 'focuswithin') {
          const targetEl = actorNodesMap(item.actorIdx).get(item.nodeId);
          if (!targetEl || !targetEl.isConnected) continue;
          if (item.within) {
            if (!targetEl._fw) {
              targetEl._fw = true;
              dispatchJsonEventForActor(item.actorIdx, item.lid, { within: true });
            }
          } else if (targetEl._fw) {
            targetEl._fw = false;
            dispatchJsonEventForActor(item.actorIdx, item.lid, { within: false });
          }
        } else if (item.kind === 'encoded') {
          const slotEx = getActorExports(item.actorIdx);
          if (!slotEx) continue;
          try {
            const res = callWasm(slotEx, 'actor', 'actor_dispatch_event', item.payload);
            stats.eventCount += 1;
            if (res.rc >= 0) applyFrame(res.out, null, false, item.actorIdx);
          } catch (err) {
            if (isPerActor && item.actorIdx !== null && item.actorIdx !== undefined) {
              isolateActorFault(item.actorIdx, 'actor_dispatch_event', String(err && err.message || err));
            } else {
              throw err;
            }
          }
        }
      }
    }
    if (
      savedFocus !== undefined
      && !stats.disposed
      && typeof preHydrateJournal !== 'undefined'
      && typeof preHydrateJournal.finishStrictReplay === 'function'
    ) {
      preHydrateJournal.finishStrictReplay(rootEl, savedFocus);
    }
    if (pendingStrictHistoryNotify && !stats.disposed) {
      pendingStrictHistoryNotify = false;
      if (typeof notifyHistoryWatchers === 'function') notifyHistoryWatchers();
    }
  }
"#;

pub(super) const CAPTURE: &str = r#"
  function modifierBits(e) {
    return (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
  }

  function captureInput(lid, flags, t) {
    if (t && t.tagName === 'SELECT') {
      const keys = Array.from(t.selectedOptions || [])
        .filter(o => !o.disabled && !(o.closest && o.closest('optgroup[disabled]')))
        .map(o => o._optKey !== undefined ? o._optKey : o.value);
      if ((flags & 4) && t.multiple) return domJson(lid, JSON.stringify(keys));
      return domInput(lid, keys.length ? String(keys[0]) : '', false, null);
    }
    if (t && t.type === 'range') {
      const n = snapRangeValue(t, t.value);
      if (Number.isFinite(n)) {
        if (String(t.value) !== String(n)) t.value = String(n);
        if (flags & 4) return domJson(lid, JSON.stringify(n));
        return domInput(lid, String(n), false, n);
      }
    }
    const value = t && 'value' in t ? String(t.value ?? '') : '';
    const number = t && t.type === 'number' ? Number(value) : NaN;
    if ((flags & 4) && value !== '' && Number.isFinite(number)) {
      return domJson(lid, JSON.stringify(number));
    }
    return domInput(lid, value, t && t.checked, number);
  }

  function encodeDomEvent(lid, ev, flags, e) {
    const t = e.target, mods = modifierBits(e);
    if ((flags & 4) || ev === 'input' || ev === 'change') return captureInput(lid, flags, t);
    if (ev === 'keydown' || ev === 'keyup') {
      return domKey(lid, e.key || '', e.code || '', mods, e.repeat, e.isComposing,
                    t && 'value' in t ? t.value : '', e.timeStamp || 0);
    }
    if (ev.startsWith('pointer') || ev === 'click') {
      return domPointer(lid, mods, e.clientX || 0, e.clientY || 0, e.button || 0,
                        e.buttons || 0, e.pointerId || 0);
    }
    if (ev === 'toggle') {
      const open = e.newState ? e.newState === 'open' : Boolean(t && (t.open || (t.matches && t.matches(':popover-open'))));
      return domToggle(lid, open);
    }
    if (ev === 'cancel') return domCancel(lid, e && e.detail && e.detail.reason ? String(e.detail.reason) : 'escape');
    return domNone(lid, mods);
  }
"#;
