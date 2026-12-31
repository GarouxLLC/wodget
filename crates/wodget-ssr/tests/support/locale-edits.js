(async ({hydrated, failure}) => {
  const find = name => document.querySelector("." + name);
  const read = name => find(name)?.textContent.trim();
  const until = async condition => {
    const deadline = performance.now() + 5000;
    while (!condition()) {
      if (performance.now() > deadline) throw Error("timed out: " + document.body.innerText.slice(0, 300));
      await new Promise(resolve => setTimeout(resolve, 15));
    }
  };
  await until(() => document.documentElement.dataset.ready === "true" && find("currency-edit"));
  if (hydrated) {
    const stats = globalThis.__WODGET_WASM__.getStats();
    if (!stats.hydrated || stats.hydrationFallback) throw Error("expected SSR adoption");
  }
  function expect(label, expected) {
    for (const [name, value] of Object.entries(expected)) {
      if (read(name) !== value) throw Error(label + " " + name + ": expected " + value + ", got " + read(name));
    }
  }
  // Wait for a subsequent successful action before checking for partial writes.
  let ticks = 0;
  async function check(label, expected) {
    find("tick").click();
    ticks++;
    await until(() => read("ticks") === String(ticks));
    expect(label, expected);
  }
  if (failure) {
    find("change").click();
    await check("accepted", {code:"KWD", count:"1"});
    find(failure).click();
    await check(failure, {code:"KWD", precision:"2", money:"KWD 1.23", count:"1"});
    find("exact").click();
    await check("recovered", {precision:"10", money:"KWD 1.2345000000", count:"2"});
    find(failure).click();
    await check("repeated rejection", {precision:"10", money:"KWD 1.2345000000", count:"2"});
    find("reject").click();
    find("advance").click();
    await check("scoped recovery", {"scoped-money":"KWD 2.35", clicks:"1", count:"2"});
    if (document.querySelector("[data-runtime-error],[data-ifc-runtime-error]"))
      throw Error("recovery notice remained after a successful update");
    return true;
  }
  function edit(name, value) {
    const input = find(name);
    input.focus();
    input.value = value;
    input.dispatchEvent(new Event("input", {bubbles:true}));
  }
  const submit = () => document.querySelector("form").requestSubmit();
  edit("currency-edit", "ZZZ");
  await check("invalid edit", {"currency-model":"USD", observed:"USD", edits:"1"});
  submit();
  await check("invalid currency", {submitted:"None"});
  edit("currency-edit", "KWD");
  await check("accepted edit", {"currency-model":"KWD", observed:"KWD", edits:"2"});
  edit("zone-edit", "Asia/Tokyo");
  await check("invalid edit", {"zone-model":"utc"});
  submit();
  await check("invalid zone", {submitted:"None"});
  edit("zone-edit", "Europe/London");
  await check("accepted zone", {"zone-model":"Europe/London"});
  submit();
  await check("recovered", {submitted:"KWD"});
  edit("units", "12");
  await check("numeric event", {"unit-model":"12", entered:"12"});
  const choices = find("choices");
  for (const option of choices.options) option.selected = true;
  choices.dispatchEvent(new Event("change", {bubbles:true}));
  await check("multiple selection", {selected:"2", entered:"one"});
  for (const action of ["lower", "upper", "combine"]) {
    find(action).click();
    await check(action, {code:"USD", "zone-model":"Europe/London", count:"0", precision:"2", money:"KWD 1.23"});
  }
  find("change").click();
  await check("replace", {code:"KWD", count:"1"});
  find("exact").click();
  await check("16 bytes", {precision:"10", money:"KWD 1.2345000000", count:"2"});
  return true;
})
