const preHydrateJournal = ensurePreHydrateJournal();
if (
  typeof document !== 'undefined' &&
  document.querySelector &&
  document.querySelector('[data-wodget-ssr="true"]:not([data-wodget-hydrated="true"])')
) {
  preHydrateJournal.install();
}
