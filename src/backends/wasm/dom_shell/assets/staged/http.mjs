  const WIRE_TABLE={WIRE_TABLE},MAX_WIRE_RESPONSES={MAX_WIRE_RESPONSES};
  const CAP_PACKET={CAP_PACKET},CAP_NEXT={CAP_NEXT},CAP_EOF={CAP_EOF},CAP_ITEM={CAP_ITEM},CAP_END={CAP_END};
  const CAP_UNREAD={CAP_UNREAD},CAP_CARDINALITY={CAP_CARDINALITY};
  const refusalCodes=new Map({entries});
  function httpRefusalCode(status) {{
    return refusalCodes.get(status);
  }}
