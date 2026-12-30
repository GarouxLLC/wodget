  function mapBrokerCredError(code) {
    switch (code) {
      case 0:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request origin does not match approved credential origin/destination', blocked: true };
      case 1:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request transport is not canonical HTTPS or loopback', blocked: true };
      case 2:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_INVALID: route missing valid 64-hex plan_digest', blocked: true };
      case 3:
        return { code: 'denied', message: 'CREDENTIAL_HEADERS_INVALID: malformed credential header name', blocked: true };
      case 4:
        return { code: 'denied', message: 'CREDENTIAL_DUPLICATE_HEADER: duplicate or case-conflicting credential header', blocked: true };
      case 5:
        return { code: 'denied', message: 'CREDENTIAL_UNDECLARED_HEADER: undeclared host credential header rejected', blocked: true };
      case 6:
        return { code: 'denied', message: 'CREDENTIAL_HEADER_CONFLICT: credential header conflicts with fixed or provider header', blocked: true };
      case 7:
        return { code: 'denied', message: 'CREDENTIAL_INVALID_VALUE: malformed credential header value', blocked: true };
      case 8:
        return { code: 'budget', message: 'CREDENTIAL_HEADER_TOO_LARGE: credential header exceeds max_bytes', blocked: true };
      case 9:
        return { code: 'auth_required', message: 'CREDENTIAL_MISSING: missing required host credential header', blocked: true };
      case 10:
        return { code: 'budget', message: 'REQUEST_BUDGET_EXCEEDED: request including host credential headers exceeds route request_bytes', blocked: true };
      default:
        return { code: 'denied', message: 'CREDENTIAL_BROKER_REJECTED: broker_validate_credentials failed closed', blocked: true };
    }
  }

