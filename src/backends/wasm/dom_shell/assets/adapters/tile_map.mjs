// Wodget lazy host-view adapter: tile_map (OP_SYNC_HOST opaque container).
export function mountAdapter(el, hostCtx) {
      const { cfg, getLid, dispatchJsonEvent, recordError, stats } = hostCtx;
      const conf = (cfg && typeof cfg === 'object') ? cfg : {};
