          e.preventDefault();
          if (!live || !current || !current.editable) {
            sendEvent({ tag: 'Rejected', value: { reason: 'readonly' } });
            return;
          }
          const dt = e.clipboardData;
          const types = dt ? Array.from(dt.types || []) : [];
          if (!dt || !types.includes('text/plain') || (types.includes('text/html') && dt.getData('text/html').trim() !== '')) {
            sendEvent({ tag: 'Rejected', value: { reason: 'paste_rejected' } });
            return;
          }
          const pasted = dt.getData('text/plain').replace(/\r\n/g, '\n').replace(/\r/g, '\n');
