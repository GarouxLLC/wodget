  function isValidCredentialHeaderValue(val) {
    if (typeof val !== 'string') return false;
    for (let i = 0; i < val.length; i++) {
      const c = val.charCodeAt(i);
      if (c < 0x20 || c > 0x7e) return false;
    }
    return true;
  }

  const RFC7230_HEADER_TOKEN_RE = /^[a-z0-9!#$%&'*+.^_`|~-]+$/;

