const ALLOWED_LAYOUT_TAGS = new Set([
  'div', 'section', 'main', 'header', 'footer', 'nav', 'aside', 'article',
  'span', 'p', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'ul', 'ol', 'li',
  'figure', 'figcaption',
]);
const MAX_LAYOUT_DEPTH = 32;
const MAX_LAYOUT_NODES = 512;
const MAX_LAYOUT_SLOTS = 64;
const MAX_SURFACES_PER_ACTOR = 64;
const MAX_TOTAL_SURFACES = 1023;

function isReservedShellAttr(name, allowWodgetCid = false) {
  const lower = String(name || '').toLowerCase();
  if (
    lower === 'data-wodget'
    || lower === 'data-actor-root'
    || lower === 'data-compartment'
    || lower === 'data-ifc-actor'
  ) {
    return true;
  }
  if (lower.startsWith('data-wodget-')) {
    return !(allowWodgetCid && name === 'data-wodget-cid');
  }
  return false;
}

function isAllowedLayoutAttr(name) {
  if (typeof name !== 'string' || !name || name.length > 64) return false;
  if (name === 'class' || name === 'id' || name === 'role') return true;
  if (name.startsWith('aria-')) {
    return /^aria-[a-z0-9-]+$/.test(name);
  }
  if (name.startsWith('data-')) {
    if (isReservedShellAttr(name, false)) return false;
    return /^data-[a-z0-9_-]+$/.test(name);
  }
  return false;
}
