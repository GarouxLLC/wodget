const q = selector => document.querySelector(selector);
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const expect = (value, message) => { if (!value) throw Error(message); };
const data = document.documentElement.dataset;
async function until(test, message) {
  for (let i = 0; i < 300; i++) {
    if (test()) return;
    await pause(20);
  }
  throw Error(message);
}
async function drive(kind, value) {
  data[kind] = value;
  await until(() => !(kind in data), kind);
}
async function click(selector) {
  const node = q(selector);
  node.focus();
  node.click();
  await pause(60);
}
async function write(selector, text) {
  q(selector).focus();
  await drive("testType", text);
  await until(() => q(selector).value === text, "edited " + selector);
}
async function open(revision) {
  await click(".toggle");
  await until(() => q("iframe"), "frame mounted");
  expect(document.activeElement === q(".toggle") && q(".toggle").textContent === "Close preview", "focus on preview toggle");
  const frame = q("iframe");
  expect(document.querySelectorAll("iframe").length === 1, "one frame");
  expect(frame.title.endsWith(revision) && frame.src.endsWith("/" + revision + "/preview.pdf"), "pinned frame");
  expect(new URL(frame.src).origin !== location.origin && frame.referrerPolicy === "no-referrer", "preview origin");
  return frame;
}
async function select(revision) {
  const button = [...document.querySelectorAll(".head button")].find(b => b.textContent.trim() === revision);
  button.click();
  await pause(80);
}

try {
  await until(() => q(".toggle"), "review mount");
  expect(!q("iframe"), "no early frame");
  const first = await open("R2");
  await pause(1500);
  if ("__MODE__" === "end") {
    // Exercise a desktop resize before navigating the native document.
    // Give the child compositor time to redraw at both viewport sizes.
    for (const width of [1280, 1440]) {
      await drive("testMetrics", JSON.stringify({width, height: 1000, deviceScaleFactor: 1}));
      await until(() => window.innerWidth === width, "desktop viewport");
      await pause(750);
      expect(q("iframe") === first, "desktop resize preserved preview");
    }
  }
  const rect = first.getBoundingClientRect();
  expect(rect.width > 400 && rect.height > 300 && rect.right < q("form").getBoundingClientRect().left, "adjacent panes");
  if ("__MODE__" === "end") {
    await drive("testClick", JSON.stringify([rect.x + rect.width / 2, rect.y + rect.height / 2]));
    await drive("testKey", "End");
    await pause(1500);
  }
  await click(".save");
  expect(q(".error"), "empty review rejected");
  await write(".reviewer", "Alex River");
  await write(".notes", "Checked both banks.");
  await click(".save");
  expect(q(".status").textContent.includes("Saved for R2") && !q(".error"), "save R2");
  expect(q("iframe") === first, "form did not replace viewer");

  if ("__MODE__" === "recovery") {
    await select("R1");
    expect(!first.isConnected && !q("iframe") && !q(".notes").value, "retire R2 and isolate drafts");
    const second = await open("R1");
    await write(".notes", "Keep this draft");
    await select("R2");
    expect(q(".warning") && q(".save").disabled && second.isConnected, "warn before discard");
    await click(".stay");
    expect(!q(".warning") && !q(".save").disabled, "keep editing cancels the switch");
    expect(q("iframe") === second && q(".notes").value === "Keep this draft" &&
      q("form h2").textContent.includes("R1"), "keep editing retains the R1 frame and draft");
    expect(document.activeElement === q(".toggle"), "focus after keep editing");
    await drive("testMetrics", JSON.stringify({width: 360, height: 900, deviceScaleFactor: 1}));
    await until(() => innerWidth === 360, "narrow viewport");
    expect(q("form").getBoundingClientRect().top > second.getBoundingClientRect().bottom, "stacked panes");
    expect(document.documentElement.scrollWidth <= innerWidth && q("iframe") === second, "reflow without reload");
    await click(".toggle");
    expect(!q("iframe") && q(".notes").value === "Keep this draft", "close preserves draft");
    expect(document.activeElement === q(".toggle"), "focus returns on close");
    await open("R1");
    await pause(750);
    await click(".alternate");
    expect(document.activeElement === q(".toggle"), "focus after alternate options");
    expect(!q("iframe") && q(".notes").value === "Keep this draft", "fallback preserves draft");
    expect(q("a").href.endsWith("/R1/view") && q("a").rel.includes("noopener"), "pinned external action");
    expect(q("a:last-of-type").href.endsWith("/R1/download"), "pinned download");
    await select("R0");
    await click(".discard");
    expect(document.activeElement === q(".toggle"), "focus after discard");
    await write(".notes", "No embed");
    await click(".toggle");
    expect(document.activeElement === q(".toggle"), "focus after unsupported preview");
    expect(q(".toggle").textContent === "Close preview" &&
      q("section [role=status]").textContent.includes("Preview unavailable"), "R0 explicitly reports unavailable");
    expect(!q("iframe") && q(".notes").value === "No embed" && q("a").href.endsWith("/R0/view"), "unsupported revision");
    await select("R2");
    await click(".discard");
    expect(document.activeElement === q(".toggle"), "focus after discard");
    await drive("testMetrics", JSON.stringify({width: 1440, height: 1000, deviceScaleFactor: 1}));
    expect(q(".notes").value === "Checked both banks.", "saved R2 snapshot restored");
    await open("R2");
    await pause(1500);
  }
  // Leave a paint interval for the native PDF in the screenshot. Only
  // inspection of the capture can confirm the expected visible page.
  await pause(1500);
  data.testResult = "pass";
} catch (e) {
  const error = document.createElement("pre");
  error.textContent = e.stack || e.message;
  document.body.append(error);
  data.testResult = "fail";
}
