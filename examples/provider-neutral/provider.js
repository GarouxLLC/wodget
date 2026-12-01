({
  create({ export_id }) {
    const utf8 = text => {
      const escaped = encodeURIComponent(text), bytes = [];
      for (let i = 0; i < escaped.length; i++) {
        if (escaped[i] === '%') { bytes.push(parseInt(escaped.slice(i + 1, i + 3), 16)); i += 2; }
        else bytes.push(escaped.charCodeAt(i));
      }
      return bytes;
    };
    const text = bytes => decodeURIComponent(bytes.map(b => '%' + b.toString(16).padStart(2, '0')).join(''));
    const note = value => ({ tag: 'record', type: 'types.ifc::Note', fields: [
      ['body', { tag: 'text', value: value.body }], ['id', { tag: 'text', value: value.id }]
    ] });
    if (export_id === 'events') return {
      async subscribe(input, context, emit) {
        const response = await context.endowments.transport.open_stream({ path: {}, query: {}, headers: {}, body: null });
        let line = [];
        while (true) {
          const chunk = await response.read();
          if (chunk.tag === 'eof') {
            if (line.length) throw Error('Incomplete record');
            return { tag: 'end' };
          }
          for (const byte of chunk.bytes) {
            if (byte === 10) {
              const value = JSON.parse(text(line)); line = [];
              await emit({ tag: 'text', value });
            } else {
              if (line.length >= 8192) throw Error('Record limit');
              line.push(byte);
            }
          }
        }
      },
      dispose() {}
    };
    return {
      async invoke(input, context) {
        const write = export_id === 'save_note';
        const body = write ? utf8(JSON.stringify({ body: input.fields.find(([name]) => name === 'body')[1].value })) : null;
        const response = await context.endowments.transport.issue({ path: {}, query: write ? {} : { prefix: input.value }, headers: {}, body });
        if (response.status === 400) return { tag: 'failed', code: 'denied' };
        const value = JSON.parse(text(response.body));
        return { tag: 'ok', value: write ? note(value) : { tag: 'list', items: value.map(note) } };
      },
      dispose() {}
    };
  }
})
