// Trusted host code: runs the Wodget compiler (crates/wodget-wasm built
// for wasm32-wasip1) in the browser. The WASI surface is deliberately tiny:
// one JSON request on stdin, one JSON response on stdout, a clock and random
// bytes. Every other WASI call, including all file-system calls, answers
// ENOSYS, so the compiler sees no files, network or environment.

const ESUCCESS = 0;
const EBADF = 8;
const ENOSYS = 52;
const FILETYPE_CHARACTER_DEVICE = 2;

class Exit {
  constructor(code) {
    this.code = code;
  }
}

async function run(module, input) {
  let memory = null;
  let offset = 0;
  const stdout = [];
  const stderr = [];
  const view = () => new DataView(memory.buffer);
  const bytes = () => new Uint8Array(memory.buffer);
  const vectors = (pointer, count) => {
    const list = [];
    for (let i = 0; i < count; i += 1) {
      list.push([view().getUint32(pointer + i * 8, true), view().getUint32(pointer + i * 8 + 4, true)]);
    }
    return list;
  };
  const provided = {
    args_sizes_get(count, size) {
      view().setUint32(count, 0, true);
      view().setUint32(size, 0, true);
      return ESUCCESS;
    },
    args_get() {
      return ESUCCESS;
    },
    environ_sizes_get(count, size) {
      view().setUint32(count, 0, true);
      view().setUint32(size, 0, true);
      return ESUCCESS;
    },
    environ_get() {
      return ESUCCESS;
    },
    fd_write(fd, pointer, count, written) {
      if (fd !== 1 && fd !== 2) return EBADF;
      let total = 0;
      for (const [start, length] of vectors(pointer, count)) {
        (fd === 1 ? stdout : stderr).push(bytes().slice(start, start + length));
        total += length;
      }
      view().setUint32(written, total, true);
      return ESUCCESS;
    },
    fd_read(fd, pointer, count, read) {
      if (fd !== 0) return EBADF;
      let total = 0;
      for (const [start, length] of vectors(pointer, count)) {
        const chunk = input.subarray(offset, offset + length);
        bytes().set(chunk, start);
        offset += chunk.length;
        total += chunk.length;
        if (chunk.length < length) break;
      }
      view().setUint32(read, total, true);
      return ESUCCESS;
    },
    fd_fdstat_get(fd, pointer) {
      if (fd > 2) return EBADF;
      bytes().fill(0, pointer, pointer + 24);
      view().setUint8(pointer, FILETYPE_CHARACTER_DEVICE);
      return ESUCCESS;
    },
    fd_prestat_get() {
      return EBADF;
    },
    fd_close() {
      return ESUCCESS;
    },
    clock_time_get(id, precision, pointer) {
      view().setBigUint64(pointer, BigInt(Date.now()) * 1000000n, true);
      return ESUCCESS;
    },
    random_get(pointer, length) {
      for (let done = 0; done < length; done += 65536) {
        crypto.getRandomValues(bytes().subarray(pointer + done, pointer + Math.min(length, done + 65536)));
      }
      return ESUCCESS;
    },
    sched_yield() {
      return ESUCCESS;
    },
    proc_exit(code) {
      throw new Exit(code);
    },
  };
  const wasi = {};
  for (const entry of WebAssembly.Module.imports(module)) {
    if (entry.module !== 'wasi_snapshot_preview1' || entry.kind !== 'function') {
      throw new Error('Unexpected compiler import ' + entry.module + '.' + entry.name);
    }
    wasi[entry.name] = provided[entry.name] || (() => ENOSYS);
  }
  const instance = await WebAssembly.instantiate(module, { wasi_snapshot_preview1: wasi });
  memory = instance.exports.memory;
  let code = 0;
  try {
    instance.exports._start();
  } catch (error) {
    if (!(error instanceof Exit)) throw error;
    code = error.code;
  }
  const join = (chunks) => {
    const out = new Uint8Array(chunks.reduce((sum, chunk) => sum + chunk.length, 0));
    let at = 0;
    for (const chunk of chunks) {
      out.set(chunk, at);
      at += chunk.length;
    }
    return new TextDecoder().decode(out);
  };
  if (code !== 0) {
    throw new Error('Compiler exited with status ' + code + ': ' + join(stderr));
  }
  return JSON.parse(join(stdout));
}

// Load and compile the module once; each compilation gets a fresh instance,
// so no state survives from one program to the next.
export async function loadCompiler(url) {
  const response = await fetch(url, { credentials: 'omit' });
  if (!response.ok) throw new Error('Cannot load the compiler (' + response.status + ')');
  const module = await WebAssembly.compile(await response.arrayBuffer());
  return {
    compile(request) {
      return run(module, new TextEncoder().encode(JSON.stringify(request)));
    },
  };
}
