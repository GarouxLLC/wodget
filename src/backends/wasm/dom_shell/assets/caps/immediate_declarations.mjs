  function getDeclaredCredentialHeaders(route) {
    if (!route || !route.credential_headers || typeof route.credential_headers !== 'object') {
      return null;
    }
    const keys = Object.keys(route.credential_headers);
    if (keys.length === 0) return null;
    const declared = Object.create(null);
    for (const rawKey of keys) {
      const maxBytes = route.credential_headers[rawKey];
      if (
        !rawKey
        || !RFC7230_HEADER_TOKEN_RE.test(rawKey)
        || Object.prototype.hasOwnProperty.call(declared, rawKey)
        || typeof maxBytes !== 'number'
        || !Number.isInteger(maxBytes)
        || maxBytes <= 0
      ) {
        return { invalid: true, declared: null };
      }
      declared[rawKey] = maxBytes;
    }
    return { invalid: false, declared };
  }

