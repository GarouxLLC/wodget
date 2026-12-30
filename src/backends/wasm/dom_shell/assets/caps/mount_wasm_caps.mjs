  function findApprovedManifestCap(bindingName, opName, capKey = null) {
    const approvedCaps = Array.isArray(config.capabilities && config.capabilities.approved)
      ? config.capabilities.approved
      : [];
    return approvedCaps.find((c) =>
      (bindingName && c.binding === bindingName)
      || (opName && Array.isArray(c.operations) && c.operations.includes(opName))
      || (capKey && (c.binding === capKey || (Array.isArray(c.operations) && c.operations.includes(capKey))))
    ) || null;
  }

