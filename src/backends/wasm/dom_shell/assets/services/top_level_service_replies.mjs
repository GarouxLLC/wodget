
function makeServiceOk(value) {
  return { tag: 'Ok', value };
}

function makeServiceError(code, message, retry = 'never') {
  return { tag: 'Error', value: { code, retry, message } };
}
