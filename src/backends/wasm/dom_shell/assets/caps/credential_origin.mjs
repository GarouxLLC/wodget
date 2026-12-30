  function isAllowedCredentialOrigin(parsedUrl) {
    if (!parsedUrl || parsedUrl.username || parsedUrl.password) return false;
    if (parsedUrl.protocol === 'https:') return true;
    if (parsedUrl.protocol === 'http:') {
      return parsedUrl.hostname === 'localhost' || parsedUrl.hostname === '127.0.0.1';
    }
    return false;
  }

