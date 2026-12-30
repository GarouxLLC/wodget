  const CAP_PACKET={CAP_PACKET},CAP_NEXT={CAP_NEXT},CAP_EOF={CAP_EOF},CAP_ITEM={CAP_ITEM},CAP_END={CAP_END};
  const CAP_UNREAD={CAP_UNREAD};
  const refusalCodes=new Map({entries});
  function httpRefusalCode(status) {{
    return refusalCodes.get(status);
  }}
