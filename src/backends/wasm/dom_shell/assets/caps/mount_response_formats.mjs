
  function isValidJsonText(text) {
    try {
      JSON.parse(text);
      return true;
    } catch {
      return false;
    }
  }

  function httpRefusalCode(status) {
    if (status === 401) return 'auth_required';
    if (status === 403) return 'forbidden';
    if (status === 404) return 'not_found';
    if (status === 409) return 'conflict';
    if ([400, 405, 412, 413, 415, 422, 429].includes(status)) return 'denied';
    return null;
  }

