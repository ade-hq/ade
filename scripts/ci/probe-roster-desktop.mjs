import { readFileSync, writeFileSync } from "node:fs";
import hooks from "./probe-roster-scroll-hooks.mjs";

function replace(source, before, after) {
  if (source.split(before).length !== 2) {
    throw new Error(`Expected one probe insertion at ${before}`);
  }
  return source.replace(before, () => after);
}

const target = "ui/src/team/roster-target.ts";
let roster = readFileSync(target, "utf8");
roster = replace(
  roster,
  "const settledMs = 1000;",
  `const settledMs = 1000;

function probe(event: string, fields: Record<string, unknown> = {}) {
  const record = Reflect.get(globalThis, "__adeRosterProbe") as
    | ((name: string, fields: Record<string, unknown>) => void)
    | undefined;
  record?.(event, fields);
}`,
);
roster = replace(
  roster,
  "  let wait = 0;\n  const stop = () => {",
  `  let wait = 0;
  probe("attach", { list, selector });
  const stop = (reason: string | Event = "effect cleanup") => {
    probe("release", {
      reason: typeof reason === "string" ? reason : reason.type,
      keeping: list.hasAttribute("data-keeping"),
      settling: list.querySelectorAll("[data-settling]").length,
    });`,
);
roster = replace(
  roster,
  '      if (list.querySelector("[data-settling]")) settle();\n      else stop();',
  `      if (list.querySelector("[data-settling]")) {
        probe("timer still settling");
        settle();
      } else stop("settle timer");`,
);
roster = replace(
  roster,
  '    shown.scrollIntoView({ block: "nearest" });',
  `    probe("keep in view", {
      settling: list.querySelectorAll("[data-settling]").length,
    });
    shown.scrollIntoView({ block: "nearest" });`,
);
roster = replace(
  roster,
  "    (found) => {\n      if (!found || shown) return;",
  `    (found) => {
      probe("selector effect", { found, shown });
      if (!found || shown) return;`,
);
roster = replace(
  roster,
  "        release?.();",
  '        probe("effect cleanup", { found, shown });\n        release?.();',
);
writeFileSync(target, roster);

const scenario = "ui/e2e/desktop/real-core.js";
let desktop = readFileSync(scenario, "utf8");
desktop = replace(
  desktop,
  '        rowsOf("Overview team")\n          .find((row) => nameOf(row) === "Дизайн")',
  `        const selector = '[data-role-key="design"] .saved-role-start[data-waiting-start]';
        let card;
        const events = [];
        let resize;
        const identity = new WeakMap();
        let nextId = 0;
        const element = (node) => {
          if (!node) return null;
          if (!identity.has(node)) identity.set(node, ++nextId);
          return {
            id: identity.get(node), tag: node.tagName, class: node.className,
            role: node.closest("[data-role-key]")?.dataset.roleKey,
            connected: node.isConnected,
          };
        };
        const bounds = (node) => {
          if (!node) return null;
          const { top, bottom, height } = node.getBoundingClientRect();
          return { ...element(node), top, bottom, height, text: text(node).slice(0, 140) };
        };
        const scroll = (node) => ({
          ...element(node), y: node.scrollTop, max: node.scrollHeight - node.clientHeight,
        });
        const snapshot = () => {
          const current = document.querySelector(selector);
          const positions = [];
          for (let node = current ?? card; node; node = node.parentElement) {
            if (node.scrollHeight > node.clientHeight || node === document.scrollingElement)
              positions.push(scroll(node));
          }
          const list = current?.closest(".roster") ?? card?.closest(".roster");
          return {
            innerHeight, active: element(document.activeElement),
            held: bounds(card), current: bounds(current), positions,
            keeping: list?.hasAttribute("data-keeping") ?? false,
            settling: all("[data-settling]").map((node) => ({
              ...element(node), text: text(node).slice(0, 100),
            })),
          };
        };
        const record = (event, fields = {}) => {
          const { list, ...data } = fields;
          events.push({ t: Math.round(performance.now()), event, ...data });
          if (list && !resize) {
            resize = new ResizeObserver(([entry]) => {
              events.push({
                t: Math.round(performance.now()), event: "list size",
                height: entry.contentRect.height,
                width: entry.contentRect.width,
                ...snapshot(),
              });
            });
            resize.observe(list);
          }
        };
        ${hooks}
        try {
        rowsOf("Overview team")
          .find((row) => nameOf(row) === "Дизайн")`,
);
desktop = replace(
  desktop,
  '        const card = await until("Дизайн\'s card in focus",',
  '        card = await until("Дизайн\'s card in focus",',
);
desktop = replace(
  desktop,
  "        // On the screen, not only in the page: a phone scrolls to it.",
  `        if (width === 800) record("focused and account text ready", snapshot());
        // On the screen, not only in the page: a phone scrolls to it.`,
);
desktop = replace(
  desktop,
  '        const tab = all(".project-tab").find(\n          (item) => shown(item) && text(item) === "Агенты",',
  `        if (width === 800) record("viewport check passed", snapshot());
        } finally {
          if (width === 800) {
            for (const dispose of undo.reverse()) dispose();
            record("final", snapshot());
            delete globalThis.__adeRosterProbe;
            resize?.disconnect();
            for (const event of events) await log("roster-probe " + JSON.stringify(event));
          }
        }
        const tab = all(".project-tab").find(
          (item) => shown(item) && text(item) === "Агенты",`,
);
writeFileSync(scenario, desktop);
