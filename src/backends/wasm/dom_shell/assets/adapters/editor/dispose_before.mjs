          if (!activeBlockId || !docState.blocks.some((b) => b.id === activeBlockId)) {
            activeBlockId = docState.blocks.length ? docState.blocks[0].id : '';
          }
          renderDoc();
          if (revChanged) {
            emitSelection();
          }
        } else if (prevEditable !== Boolean(v.editable)) {
          renderDoc();
        }
        if (isFirst) {
          sendEvent({
            tag: 'Ready',
            value: { revision: Number(v.revision) || 0, blocks: docState.blocks.length },
          });
          emitSelection();
        }
        if (v.command && typeof v.command_seq === 'number' && v.command_seq > lastCommandSeq) {
          lastCommandSeq = v.command_seq;
          const changed = applyCommand(v.command);
          sendEvent({
            tag: 'CommandApplied',
            value: { command_seq: v.command_seq, changed, sequence },
          });
        }
      } finally {
        pendingUpdateEvents = null;
      }
      if (batch.length) {
        queueMicrotask(() => {
          if (!live) return;
          for (const ev of batch) {
            if (!live) break;
            emit(ev);
          }
        });
      }
    },
    dispose() {
      live = false;
      domAbort.abort();
