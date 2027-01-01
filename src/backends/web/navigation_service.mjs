 if (adapter === "external_open") {
   const url = externalUrl(op.provider.configuration, arg);
   if (!await allowNavigation(signal) || signal.aborted || !navigationCurrent()) fail("CANCELLED");
   if (op.provider.configuration.new_tab) {
     window.open(url, "_blank", "noopener,noreferrer");
   } else {
     approveDocumentUnload();
     try { location.assign(url); }
     catch (error) { revokeDocumentUnload(); throw error; }
   }
   return {};
 }
 if (!adapter.startsWith("preference_")) return historyRequest(op,arg,signal,onItem,navigationCurrent);
