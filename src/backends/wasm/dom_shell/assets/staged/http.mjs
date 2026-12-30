  const refusalCodes=new Map({entries});
  function httpRefusalCode(status) {{
    return refusalCodes.get(status);
  }}
