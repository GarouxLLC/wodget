  function resolveAuthoritativeWasmSpec(bindingName, opName, capSpec) {
    const manifestCap = findApprovedManifestCap(bindingName, opName, bindingName || opName);
    const rawBytes = capSpec && capSpec.bytes;
    const inMemoryBytes = (rawBytes instanceof Uint8Array || rawBytes instanceof ArrayBuffer)
      ? rawBytes
      : null;
    const capUrl = (capSpec && (capSpec.url || capSpec.wasmUrl))
      || (typeof rawBytes === 'string' ? rawBytes : null);

    let expectedDigest = capSpec && capSpec.expectedDigest
      ? String(capSpec.expectedDigest).toLowerCase()
      : null;
    if (manifestCap && manifestCap.trust === 'confined_wasm' && !manifestCap.source_digest) {
      throw new Error('CAP_DIGEST_MISMATCH: missing required manifest source_digest pin for confined_wasm');
    }
    if (manifestCap && manifestCap.source_digest) {
      const pinnedDigest = String(manifestCap.source_digest).toLowerCase();
      if (expectedDigest && expectedDigest !== pinnedDigest) {
        throw new Error(`CAP_DIGEST_MISMATCH: injection expectedDigest (${expectedDigest}) conflicts with manifest pin (${pinnedDigest})`);
      }
      expectedDigest = pinnedDigest;
    }

    let allowedImports = capSpec ? capSpec.allowedImports : undefined;
    const hasManifestImportPin = Boolean(
      manifestCap && (
        manifestCap.trust === 'confined_wasm'
        || (Array.isArray(manifestCap.allowed_imports) && manifestCap.allowed_imports.length > 0)
      )
    );
    if (hasManifestImportPin) {
      const manifestImports = Array.isArray(manifestCap.allowed_imports) ? manifestCap.allowed_imports : [];
      const manifestAllowedSet = normalizeAllowedImports(manifestImports);
      if (capSpec && Array.isArray(capSpec.allowedImports)) {
        for (const imp of capSpec.allowedImports) {
          const s = String(imp);
          const dot = s.includes(':') ? s.replace(':', '.') : s;
          const colon = s.includes('.') ? s.replace('.', ':') : s;
          if (!manifestAllowedSet.has(s) && !manifestAllowedSet.has(dot) && !manifestAllowedSet.has(colon)) {
            throw new Error(`CAP_FORBIDDEN_IMPORT: injection allowedImports widens manifest pin (${s})`);
          }
        }
        allowedImports = capSpec.allowedImports;
      } else {
        allowedImports = manifestImports;
      }
    }

    const scopeKey = (manifestCap && manifestCap.binding) || bindingName || opName || '';
    const isConfinedWasm = !manifestCap
      || manifestCap.trust === 'confined_wasm'
      || (manifestCap.trust === 'direct_broker' && Boolean(expectedDigest));
    return {
      expectedDigest,
      allowedImports,
      hasManifestCap: Boolean(manifestCap),
      isConfinedWasm,
      capUrl: typeof capUrl === 'string' && capUrl ? capUrl : null,
      inMemoryBytes,
      cacheKey: `${scopeKey}:${expectedDigest || ''}:${Array.isArray(allowedImports) ? allowedImports.join(',') : 'default'}`,
    };
  }

