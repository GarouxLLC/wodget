
  function runActivationService(adapter, arg, nativeEvent) {
    if (adapter === 'print_page' && config.target === 'wasm-embed') {
      return Promise.resolve(makeServiceError('denied', 'print_page is not allowed in embedded shared-document mode.'));
    }
    const isTrusted = Boolean(nativeEvent && nativeEvent.isTrusted);
    const isActive = Boolean(navigator.userActivation && navigator.userActivation.isActive);
    if (!isTrusted || !isActive) {
      return Promise.resolve(makeServiceError('activation_required', 'A new native user activation is required.'));
    }
    const isClipboard = adapter === 'clipboard_write';
    const hasHook = isClipboard
      ? Boolean(hostEnv.clipboard && typeof hostEnv.clipboard.writeText === 'function')
      : Boolean(hostEnv.print && typeof hostEnv.print === 'function');
    const hasNative = isClipboard
      ? Boolean(navigator.clipboard && typeof navigator.clipboard.writeText === 'function')
      : typeof window.print === 'function';
    if (!hasHook && !hasNative) {
      return Promise.resolve(makeServiceError('unsupported', 'This browser service is unavailable.'));
    }
    const mapError = (err) => {
      if (err && (err.name === 'NotAllowedError' || err.name === 'SecurityError')) {
        return makeServiceError('denied', 'The browser refused this operation.');
      }
      return makeServiceError('io_failure', String((err && err.message) || err || 'service error'));
    };
    try {
      const res = isClipboard
        ? (hasHook ? hostEnv.clipboard.writeText(String((arg && arg.text) ?? '')) : navigator.clipboard.writeText(String((arg && arg.text) ?? '')))
        : (hasHook ? hostEnv.print() : window.print());
      return Promise.resolve(res).then(() => makeServiceOk(isClipboard ? 'copied' : 'requested'), mapError);
    } catch (err) {
      return Promise.resolve(mapError(err));
    }
  }

