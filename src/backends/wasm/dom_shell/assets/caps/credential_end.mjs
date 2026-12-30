    }
    return {
      ok: false,
      code: 'denied',
      message: 'CREDENTIAL_BROKER_REJECTED: broker_validate_credentials wire error',
      blocked: true,
    };
  }

