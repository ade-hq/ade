// A probe, never merged (ADE-472). Presses the buttons of the installed ADE through WebView2's
// debugging port and reports points 2 to 6 of the check. Frames, the keyboard and the list of
// processes come from start-check.ps1, which starts this file.
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";

const script = process.env.ADE_START_CHECK;
const evidence = process.env.ADE_EVIDENCE;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const say = (line) => console.log(line);
const desk = (...args) =>
  execFileSync("pwsh", ["-NoProfile", "-File", script, "-Do", ...args], {
    encoding: "utf8",
    timeout: 90_000,
  }).trim();
const frame = (name) => desk("frame", "-Name", name);

let failed = false;
async function point(name, body) {
  try {
    say(`POINT ${name} proven: ${await body()}`);
    return true;
  } catch (error) {
    failed = true;
    say(`POINT ${name} failed: ${error.message}`);
    return false;
  }
}

async function until(what, seconds, probe) {
  const end = Date.now() + seconds * 1000;
  for (;;) {
    const answer = await probe();
    if (answer) return answer;
    if (Date.now() > end) throw new Error(`${what} within ${seconds} s`);
    await sleep(500);
  }
}

const browser = await until("no debugging port", 60, () =>
  chromium
    .connectOverCDP(`http://127.0.0.1:${process.env.ADE_DEBUG_PORT}`)
    .catch(() => null),
);
const page = await until("no page of ADE", 30, () =>
  browser
    .contexts()
    .flatMap((context) => context.pages())
    .find((candidate) => candidate.url().includes("tauri")),
);
page.setDefaultTimeout(60_000);
page.on("pageerror", (error) => say(`page error: ${error.message}`));

const words = (selector) =>
  page.evaluate(
    (query) =>
      [...document.querySelectorAll(query)]
        .filter((element) => element.getClientRects().length > 0)
        .map((element) => element.innerText.replace(/\s+/g, " ").trim())
        .join(" / "),
    selector,
  );

/** The window is connected to its core. Until then, each thing it says to a person. */
async function live() {
  let said = "";
  try {
    await until("the window did not reach its core", 90, async () => {
      const now = await words("[data-core]");
      if (now !== said) say(`  the window says: ${now.slice(0, 400) || "nothing about its core"}`);
      said = now;
      return page.evaluate(
        () =>
          document.getElementById("projects")?.getClientRects().length > 0 &&
          !document.querySelector("[data-core]"),
      );
    });
  } catch (error) {
    throw new Error(
      `${error.message}; it says: ${(await words("body")).slice(0, 1500)}`,
    );
  }
}

/** Runs in the page and only watches: the keys it gets, the terminal bytes it sends. */
function watch() {
  const about = (element) => {
    if (!element) return "nothing";
    const name = `${element.tagName.toLowerCase()}${[...element.classList].map((one) => `.${one}`).join("")}`;
    return element.closest?.(".xterm") ? `${name} in the terminal` : name;
  };
  const seen = { keys: [], sent: [] };
  window.adeProbe = {
    take() {
      const taken = {
        focus: about(document.activeElement),
        front: document.hasFocus(),
        keys: seen.keys.splice(0),
        sent: seen.sent.splice(0),
      };
      return taken;
    },
    at: (x, y) => about(document.elementFromPoint(x, y)),
  };
  window.addEventListener(
    "keydown",
    (event) => seen.keys.push(`${event.key} on ${about(event.target)}`),
    true,
  );
  const send = window.fetch;
  window.fetch = function (address, options) {
    try {
      const body = options?.body;
      if (String(address).includes("core_send") && ArrayBuffer.isView(body)) {
        // One byte for the kind, then a frame of JSON (ui/src/ipc/carriers.ts).
        const frame = JSON.parse(new TextDecoder().decode(body.subarray(1)));
        if (frame.op === "terminal.input")
          seen.sent.push(
            [...atob(frame.args.data)]
              .map((one) => one.charCodeAt(0).toString(16).padStart(2, "0"))
              .join(" "),
          );
      }
    } catch {
      seen.sent.push("a frame the check could not read");
    }
    return send.apply(this, arguments);
  };
}

/** What the core wrote into its terminals after the given line of its own trace. */
function written(from = 0) {
  let lines;
  try {
    lines = readFileSync(process.env.ADE_CORE_TRACE, "utf8").trim().split("\n");
  } catch (error) {
    return { lines: 0, text: `no trace of the core (${error.code})` };
  }
  const fresh = lines.slice(from).flatMap((line) => {
    try {
      return [JSON.parse(line)];
    } catch {
      return [];
    }
  });
  const writes = fresh.filter(({ stage }) => stage === "input_written");
  const own = fresh.filter(({ stage }) => stage === "reply_written").length;
  const wrong = fresh.filter(({ stage }) => /^input_(waited|unsettled)$/.test(stage));
  return {
    lines: lines.length,
    text:
      `${writes.length} writes, ${writes.reduce((sum, { bytes }) => sum + bytes, 0)} bytes` +
      `${own ? `, ${own} of the writes are the core's own replies` : ""}${wrong.length ? `, ${wrong.length} waited or did not settle` : ""}`,
  };
}

/** One key or word: who had the focus, what the page got and sent, what the core wrote. */
async function press(what, send, arrived, seconds = 10) {
  const before = await page.evaluate(() => window.adeProbe.take());
  const { lines } = written();
  say(`  ${what}: the focus is on ${before.focus}, the page is in front: ${before.front}`);
  const answer = await send();
  if (answer) say(`    ${answer}`);
  const now = await until("", seconds, async () => {
    const view = await screen();
    return view && arrived(view.text) ? view : null;
  }).catch(() => null);
  // The trace reaches its file within 100 ms.
  await sleep(300);
  const { keys, sent } = await page.evaluate(() => window.adeProbe.take());
  say(`    the page got: ${keys.join("; ") || "no key"}`);
  say(`    the page sent to the terminal: ${sent.join(" | ") || "nothing"}`);
  say(`    the core wrote to the terminal: ${written(lines).text}`);
  say(`    the terminal ${now ? "shows it" : `does not show it within ${seconds} s`}`);
  const errors = await words('[role="alert"]');
  if (errors) say(`    ADE's messages: ${errors.slice(0, 400)}`);
  return now;
}

const typed = (word) => async () => desk("type", "-Name", word);
const pressed = (name) => async () => desk("press", "-Name", name);

/** A press of the mouse at a place of the terminal, and what is there. */
async function pressAt(name, { x, y }) {
  const there = await page.evaluate(([x, y]) => window.adeProbe.at(x, y), [x, y]);
  const scale = await page.evaluate(() => devicePixelRatio);
  desk("click", "-X", `${Math.round(x * scale)}`, "-Y", `${Math.round(y * scale)}`);
  await sleep(1500);
  const { focus } = await page.evaluate(() => window.adeProbe.take());
  say(`  a press on ${name} at ${Math.round(x)},${Math.round(y)}, on ${there}: the focus is then on ${focus}`);
}

/** Follows an address inside ADE, as its own links do, with a new load. */
async function go(params) {
  const url = new URL("/", page.url());
  for (const [name, value] of Object.entries(params))
    url.searchParams.set(name, value);
  await page.goto(url.href);
}

const tree = () => JSON.parse(desk("tree"));
const same = (one) => (other) =>
  one.id === other.id && one.created === other.created;
function table(title, rows) {
  const lines = rows.map(
    ({ id, parent, name, created }) =>
      `${String(id).padStart(7)} ${String(parent).padStart(7)}  ${created}  ${name}`,
  );
  appendFileSync(
    join(evidence, "processes.txt"),
    `${title}\n     id  parent  started (UTC)    name\n${lines.join("\n")}\n\n`,
  );
}

/** The terminal in view, as its rows. */
const screen = () =>
  page.evaluate(() => {
    const view = [...document.querySelectorAll(".terminal-screen")].find(
      (element) => element.getClientRects().length > 0,
    );
    if (!view) return null;
    const rows = view.querySelectorAll(
      view.dataset.renderer === "dom"
        ? ".xterm-rows > div"
        : ".xterm-accessibility-tree > *",
    );
    const box = view.getBoundingClientRect();
    const grid = view.querySelector(".xterm-screen").getBoundingClientRect();
    return {
      renderer: view.dataset.renderer,
      attached: view.dataset.attachment === "attached",
      // Where run 3 pressed, and the empty end of the first row.
      edge: { x: box.right - 40, y: Math.min(box.bottom, innerHeight) - 14 },
      text_end: { x: grid.right - 60, y: grid.top + 9 },
      text: [...rows]
        .map((row) => row.textContent.replaceAll("\u00a0", " ").trimEnd())
        .join("\n")
        .trim(),
    };
  });

function show(title, text) {
  say(`  ${title}:`);
  for (const line of text.split("\n")) if (line.trim()) say(`    | ${line}`);
}

/** The rows with the mark of a list's chosen line, or the whole text when there is none. */
function choice(text) {
  const marked = text
    .split("\n")
    .filter((line) => /^[\s│|]*[❯›>]\s*\S/.test(line))
    .join("\n");
  return marked || text;
}

/** The client's first screen, once its words are there and its choice stood still for 4 s. */
async function settled(expected) {
  let last = "";
  let chosen = "";
  let since = Date.now();
  try {
    return await until("the client showed no first screen", 90, async () => {
      const now = await screen();
      last = now?.text ?? "";
      if (!now?.attached || choice(last) !== chosen) {
        chosen = choice(last);
        since = Date.now();
        return null;
      }
      return expected.test(last) && Date.now() - since > 4000 ? now : null;
    });
  } catch (error) {
    show("the terminal at the end of the wait", last);
    const errors = await words('[role="alert"]');
    throw new Error(`${error.message}; ADE's messages: ${errors || "none"}`);
  }
}

/** A terminal with nothing of ours in it: a word, Enter, then the arrows. */
async function shell() {
  await page.locator("button.terminal-new:visible").first().click();
  const start = await until("the shell showed no prompt", 90, async () => {
    const now = await screen();
    return now?.attached && />\s*$/.test(now.text) ? now : null;
  }).catch(async (error) => {
    show("the terminal at the end of the wait", (await screen())?.text ?? "");
    throw error;
  });
  await sleep(1500);
  show("the shell", start.text);
  const word = "whoami";
  const times = (text) => text.split(word).length - 1;
  // First as a person finds it, then with less and less of what can be in the way.
  const ways = [
    ["the Windows keyboard, nothing pressed before", async () => {}, desk],
    ["the Windows keyboard after a press on the text", async () => pressAt("the terminal's text", (await screen()).text_end), desk],
    ["keys inside the page", async () => {}, null],
  ];
  const byPage = { Enter: "Enter", Up: "ArrowUp", Down: "ArrowDown" };
  let way = null;
  for (const [name, prepare, keyboard] of ways) {
    await prepare();
    const had = times((await screen()).text);
    const send = keyboard ? typed(word) : () => page.keyboard.type(word, { delay: 40 });
    if (await press(`'${word}' by ${name}`, send, (text) => times(text) > had)) {
      way = { name, keyboard };
      break;
    }
  }
  frame("05-shell-1-typed");
  if (!way) throw new Error("no typed letter reached the shell in any way; the last arrival is above");
  const send = (name) => (way.keyboard ? pressed(name) : () => page.keyboard.press(byPage[name]));
  const failed = [];
  const step = async (name, number, arrived) => {
    const now = await press(name, send(name), arrived);
    frame(`05-shell-${number}-${name.toLowerCase()}`);
    if (!now) failed.push(name);
    await sleep(700);
  };
  // The answer is a row that ends with the account; the prompt goes on after it.
  await step("Enter", 2, (text) => /\\adeuser$/m.test(text));
  const had = times((await screen()).text);
  await step("Up", 3, (text) => times(text) === had + 1);
  await step("Down", 4, (text) => times(text) === had);
  show("the shell at the end", (await screen()).text);
  if (failed.length) throw new Error(`letters arrive by ${way.name}, but not: ${failed.join(", ")}`);
  return `letters, Enter, Up and Down arrive by ${way.name}, frames 05-shell-1 to 05-shell-4`;
}

async function agent({ key, button, tab, first, edgeFirst }) {
  const before = tree();
  table(`${tab}: before the start`, before);
  let start;
  const started = await point(`4 ${key}`, async () => {
    await page
      .locator("button.more-menu-toggle[title='Terminal with an agent']:visible")
      .click();
    await page
      .locator(".more-menu-list:visible button")
      .filter({ hasText: button })
      .click();
    await until(`no tab of ${tab}`, 60, async () =>
      (
        await words('.terminal-tab[role="tab"][aria-selected="true"]')
      ).startsWith(tab),
    );
    try {
      start = await settled(first);
    } catch (error) {
      frame(`04-${key}`);
      throw error;
    }
    show(`the first screen of ${tab}, drawn by ${start.renderer}`, start.text);
    frame(`04-${key}`);
    return `frame 04-${key}.png`;
  });
  if (started)
    await point(`5 ${key}`, async () => {
      try {
        const moved = (text) => choice(text) !== choice(start.text);
        if (edgeFirst) {
          await pressAt("the edge, as in run 3", start.edge);
          start = await screen();
          if (await press("Down after it", pressed("Down"), moved, 8))
            return `the Down key moved the choice, frame 05-${key}-keys.png`;
        }
        await pressAt("the terminal's text", start.text_end);
        // What the press itself changes is not the key's work.
        start = await screen();
        if (choice(start.text) === start.text)
          say("  no row has a list's mark, so the whole text is compared");
        let how = "the Down key of the Windows keyboard";
        let now = await press("Down", pressed("Down"), moved, 15);
        if (!now) {
          how = "only a key event inside the page, not the Windows keyboard,";
          now = await press("Down inside the page", () => page.keyboard.press("ArrowDown"), moved, 15);
        }
        if (!now) throw new Error("the choice did not move");
        const old = start.text.split("\n");
        show(
          "rows that changed",
          now.text
            .split("\n")
            .flatMap((line, row) =>
              line === old[row] ? [] : [`was: ${old[row] ?? ""}`, `now: ${line}`],
            )
            .join("\n"),
        );
        return `${how} moved the choice, frame 05-${key}-keys.png`;
      } finally {
        frame(`05-${key}-keys`);
      }
    });

  const running = tree();
  table(`${tab}: while it runs`, running);
  // Children of the core, and whatever is named like a client; not the browser of the window.
  const client = /claude|codex|node|conhost|openconsole/i;
  const fromCore = (row, depth = 0) => {
    const parent = running.find(({ id }) => id === row.parent);
    return Boolean(
      parent &&
        depth < 20 &&
        (parent.name === "ade-core.exe" || fromCore(parent, depth + 1)),
    );
  };
  const fresh = (rows) => rows.filter((row) => !before.some(same(row)));
  const own = fresh(running).filter(
    (row) => client.test(row.name) || fromCore(row),
  );
  say(
    `  the client's processes: ${own.map(({ id, name }) => `${name} ${id}`).join(", ") || "none"}`,
  );
  await point(`6 ${key}`, async () => {
    if (!started && own.length === 0)
      throw new Error("not shown, the client never ran");
    if (!own.some(({ name }) => /claude|codex|node/i.test(name)))
      throw new Error("no process of the client was there to stop");
    await page
      .getByRole("button", { name: "Close terminal", exact: true })
      .click();
    let after = [];
    try {
      await until("processes are left", 40, () => {
        after = tree();
        return (
          !own.some((row) => after.some(same(row))) &&
          !fresh(after).some(({ name }) => client.test(name))
        );
      });
    } catch (error) {
      const left = after.filter(
        (row) =>
          own.some(same(row)) || (client.test(row.name) && !before.some(same(row))),
      );
      throw new Error(
        `${error.message}: ${left.map(({ id, name }) => `${name} ${id}`).join(", ")}`,
      );
    } finally {
      table(`${tab}: after ADE closed its terminal`, after);
      frame(`06-${key}-stopped`);
    }
    const late = fresh(after);
    say(
      `  processes that are there now and were not before the start: ${late.map(({ id, name }) => `${name} ${id}`).join(", ") || "none"}`,
    );
    return `all ${own.length} processes of the client ended, processes.txt and frame 06-${key}-stopped.png`;
  });
}

const byCheck = process.env.ADE_CORE_BY_CHECK === "1";
if (!byCheck)
  await point("2 window", async () => {
    frame("02-first-screen");
    return `the installed window is open at ${page.url()}`;
  });
const connected = await point(byCheck ? "2 core, not started by ADE" : "2 core", async () => {
  await live();
  await sleep(1500);
  frame("02-first-screen");
  say(`  the page is ${page.url()}, its language ${await page.evaluate(() => document.documentElement.lang)}`);
  return "frame 02-first-screen.png";
});

if (connected) {
  await page.addInitScript(watch);
  // «Terminal screen reader», a setting of ADE: it keeps the terminal's text beside a canvas.
  await page.evaluate(() =>
    localStorage.setItem("ade.ui.terminal-screen-reader.v1", "true"),
  );
  await go({});
  await live();

  await point("3", async () => {
    await page.getByRole("button", { name: "Check setup" }).click();
    await until("the setup checks did not end", 90, () =>
      page.evaluate(() => {
        const rows = [...document.querySelectorAll("[data-setup-result]")];
        return (
          rows.length > 0 &&
          rows.every((row) => row.dataset.setupResult !== "checking")
        );
      }),
    );
    say(`  ${await words(".setup-check-row")}`);
    await page.locator(".setup-checks").scrollIntoViewIfNeeded();
    frame("03-found");
    await go({ section: "settings", settings: "accounts" });
    const found = [];
    for (const client of ["claude_code", "codex"]) {
      const line = `section[data-client="${client}"] .accounts-client-head .accounts-install`;
      const text = await until(`nothing about ${client}`, 90, () =>
        words(line),
      );
      say(`  ${client}: ${text}`);
      found.push(text);
    }
    await page
      .locator('section[data-client="claude_code"]')
      .evaluate((element) => element.scrollIntoView({ block: "start" }));
    frame("03-versions");
    if (!found.every((text) => /^Installed, version \d/.test(text)))
      throw new Error(`ADE says: ${found.join("; ")}`);
    return "frames 03-found.png and 03-versions.png";
  });

  const opened = await point("4 project", async () => {
    await go({});
    await live();
    await page.locator('.candidate[data-repository="demo"] button').click();
    await page.locator("#projects a.project-item").first().click();
    await page
      .locator("button.project-tab[aria-label='Terminals']")
      .first()
      .click();
    return "the repository is a project of ADE, its Terminals tab is open";
  });
  if (opened) {
    await point("5 shell", shell);
    await point("shell closed", async () => {
      await page.getByRole("button", { name: "Close terminal", exact: true }).click();
      await until("its tab is still there", 30, async () => !(await screen()));
      return "the clients start without it";
    });
    await agent({
      key: "claude",
      edgeFirst: true,
      button: "Start Claude",
      tab: "Claude Code",
      first: /text style|theme|log ?in|trust/i,
    });
    await agent({
      key: "codex",
      button: "Start Codex",
      tab: "Codex",
      first: /sign in|trust/i,
    });
  }
}
process.exit(!connected && !byCheck ? 3 : failed ? 1 : 0);
