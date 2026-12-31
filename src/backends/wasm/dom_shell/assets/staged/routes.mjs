
  let guardSeq=0;
  const historyWatchers=new Map();
  const navGuards=new Set();

  function routeResult(w){
    const r=observeFacts(w);
    const result=r.s();
    r.end();
    return result;
  }
  function parseRouteUrl(cfg,pathname,search){
    const w=serviceSample(ROUTE_PARSE);
    w.str(JSON.stringify(cfg??{}));
    w.str(applicationBase);
    w.str(pathname);
    w.str(search);
    return {route:JSON.parse(routeResult(w))};
  }
  function formatRouteUrl(cfg,route){
    const w=serviceSample(ROUTE_FORMAT);
    w.str(JSON.stringify(cfg??{}));
    w.str(applicationBase);
    w.str(JSON.stringify(route??null));
    return routeResult(w);
  }
