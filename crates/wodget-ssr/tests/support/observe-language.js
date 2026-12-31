(async ({cases, wasm, hydrated, staticPage}) => {
  const find = selector => document.querySelector(selector);
  const text = selector => find(selector)?.textContent.trim();
  const wait = async (label, test) => {
    const deadline = performance.now() + 6000;
    while (!test()) {
      if (performance.now() > deadline) {
        throw Error(label + " timed out " + document.body.innerText.slice(0, 500));
      }
      await new Promise(resolve => setTimeout(resolve, 15));
    }
  };
  await wait("initial view", () => find(cases ? ".result" : ".matches, .net"));
  if (!staticPage) await wait("ready", () => document.documentElement.dataset.ready === "true");
  if (!cases && allMains() !== 1) throw Error("Expected a single main landmark");
  function allMains() { return document.querySelectorAll('main,[role="main"]').length; }

  // Sample the runtime after every operation, even when its DOM result looks right.
  // The counter distinguishes repeated errors after the bounded history fills.
  const handle = wasm && !staticPage ? globalThis.__WODGET_WASM__ : null;
  if (wasm && !staticPage && !handle) throw Error("Missing WASM handle");
  const status = find("[data-runtime-status]");
  const webErrors = [];
  let errorCount = 0;
  let events = 0;
  function health(label, allowRejection = false) {
    if (!handle) {
      if (!allowRejection && webErrors.length) throw Error(label + " " + webErrors);
      if (webErrors.length > 1) throw Error(label + " multiple rejections");
      return webErrors[0];
    }
    const s = handle.getStats();
    if (!s.ready || s.disposed || s.error || s.staleContext || s.isolatedActorFaults ||
        s.blockedAttacks || s.wfrmRejectedFrames || s.hydrationFallback || s.hydrated !== hydrated) {
      throw Error(label + " unhealthy runtime " + JSON.stringify(s.lastErrors));
    }
    const delta = s.errorCount - errorCount;
    const last = s.lastErrors.at(-1);
    if (delta === 0) return;
    if (!allowRejection || delta !== 1 || s.eventCount !== events + 1 ||
        !["MATH_DOMAIN", "VALUE_REJECTED"].includes(last?.code)) {
      throw Error(label + " unexpected runtime errors " + JSON.stringify(s.lastErrors));
    }
    return last.code;
  }
  const observer = new MutationObserver(() => {
    const message = status.textContent.trim();
    if (message.startsWith("Rejected: ")) webErrors.push(message.slice(10));
  });
  if (!staticPage && !wasm) {
    if (status.textContent.trim().startsWith("Rejected: ")) throw Error(status.textContent);
    observer.observe(status, {childList:true, characterData:true, subtree:true});
  }
  health("mount");

  async function interact(label, run, done, allowRejection = false) {
    health(label);
    events = handle?.getStats().eventCount ?? 0;
    run();
    await wait(label, () => health(label, allowRejection) || done());
    // Allow queued DOM mutations and status notifications to settle.
    await new Promise(resolve => setTimeout(resolve, 0));
    const rejected = health(label, allowRejection);
    if (handle) {
      const stats = handle.getStats();
      if (stats.eventCount !== events + 1) throw Error(label + " missing or duplicate dispatch");
      errorCount = stats.errorCount;
    }
    webErrors.length = 0;
    return rejected;
  }

  if (!cases && find(".net")) {
    const initial = [text(".net"),text(".reference"),text(".selected"),text(".expires")];
    if (staticPage) return initial;
    await interact("month", () => find(".next-month").click(), () => text(".selected") === "2024-02-29");
    await interact("day", () => find(".tomorrow").click(), () => text(".selected") === "2024-03-01");
    const set = (selector, value, done) => interact(selector, () => {
      const field = find(selector);
      field.value = value;
      field.dispatchEvent(new Event("input", {bubbles:true}));
    }, done);
    await set(".price","invalid",()=>text(".net")==="Invalid total");
    await set(".price","0.25",()=>text(".net")==="0.00");
    await set(".ref","invalid",()=>text(".reference")==="Invalid reference");
    return initial;
  }
  if (cases) {
    const result = () => text(".result");
    if (staticPage) return result();
    const outcomes = [];
    for (const id of cases) {
      const before = result();
      const rejected = await interact(id, () => find("." + id).click(), () => result() !== before, true);
      const after = result();
      let snapshot;
      if (rejected) {
        const old = text(".snapshot");
        await interact(id + " recovery", () => find(".readback").click(), () => text(".snapshot") !== old);
        snapshot = text(".snapshot");
      }
      outcomes.push({before, after, rejected, snapshot});
    }
    observer.disconnect();
    return outcomes;
  }

  const all = selector => Array.from(document.querySelectorAll(selector));
  const lines = selector => all(selector).map(el => el.textContent.trim().replace(/\s+/g, " "));
  const report = () => ({
    groups:lines(".total"), bars:all("rect").map(el => el.getAttribute("width")),
    markdown:text(".markdown")
  });
  const invoice = () => ({
    saved:text(".saved"), feedback:text(".feedback"),
    due:find(".due").value, amount:find(".amount").value
  });
const initial = {matches:text(".matches"), ...report(), ...invoice(), submissions:text(".submissions")};
  if (staticPage) return initial;
  const edit = (selector, value, done) => interact(selector, () => {
    const input = find(selector);
    input.focus();
    input.value = value;
    input.dispatchEvent(new Event("input", {bubbles:true}));
    input.blur();
  }, done);
  const deals = () => ({rows:lines(".summary"), actions:lines(".win")});
  await edit(".search", "cED", () => all(".deal").length === 1);
  const filtered = deals();
  await interact("move", () => find(".win").click(), () => !find(".win"));
  const moved = {...deals(), ...report()};
  await edit(".search", "", () => all(".deal").length === 3);
  const restored = deals();
  await interact("close last open deal", () => find(".win").click(), () => all(".total").length === 1);
  const oneGroup = report();
  await interact("reopen Cedar", () => all(".reopen")[2].click(), () => all(".total").length === 2);
  const regrouped = report();

  const submissions = [];
  async function submit() {
    const old = text(".submissions");
    await interact("save", () => find(".save").click(), () => text(".submissions") !== old);
    submissions.push(text(".submissions"));
    return invoice();
  }
  const saved = await submit();
  await edit(".due", "2027-02-29", () => text(".feedback") !== saved.feedback);
  const invalidDay = await submit();
  await edit(".due", "2028-03-01", () => text(".feedback") === saved.feedback);
  await edit(".amount", "19.999", () => text(".feedback") !== saved.feedback);
  const invalidPrice = await submit();
  await edit(".amount", "20.25", () => text(".feedback") === saved.feedback);
  const corrected = invoice();
  const resaved = await submit();
  observer.disconnect();
  return {initial, filtered, moved, restored, oneGroup, regrouped, submissions,
    saved, invalidDay, invalidPrice, corrected, resaved};
})
