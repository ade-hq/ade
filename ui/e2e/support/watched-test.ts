import { writeFileSync } from "node:fs";
import { test as base } from "@playwright/test";

/** Reports a subgrid that lays the same children out in more lines. */
function watch() {
  const tell = (window as unknown as { subgridSeen: (line: string) => void })
    .subgridSeen;
  const seen = new WeakMap<Element, { rows: number; key: string }>();
  const met = new Set<string>();
  const look = () => {
    for (const node of [
      ...document.querySelectorAll(
        ".worktree-sandbox-row, .usage-item, .usage-spend, .agent-row-details, .tc-row",
      ),
    ].slice(0, 80)) {
      const style = getComputedStyle(node);
      if (!style.gridTemplateColumns.startsWith("subgrid")) continue;
      const box = node.getBoundingClientRect();
      if (!box.width) continue;
      const name = node.classList.contains("usage-spend")
        ? "usage-spend"
        : (node.classList[0] ?? node.tagName);
      if (!met.has(name)) {
        met.add(name);
        tell(`met ${name}`);
      }
      const rows = style.gridTemplateRows.split(" ").length;
      const key = `${String(node.childElementCount)} ${String(Math.round(box.width))} ${node.textContent ?? ""}`;
      const last = seen.get(node);
      if (last && last.key === key && last.rows !== rows)
        tell(
          `lost ${name} ${String(last.rows)} to ${String(rows)} lines, ${style.gridTemplateRows}`,
        );
      seen.set(node, { rows, key });
    }
    requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
}

export const test = base.extend({
  page: async ({ page }, use, info) => {
    const lines: string[] = [];
    await page.exposeFunction("subgridSeen", (line: string) => {
      lines.push(line);
    });
    await page.addInitScript(watch);
    await use(page);
    writeFileSync(
      info.outputPath("subgrid.json"),
      JSON.stringify({ file: info.file, title: info.title, lines }),
    );
  },
});
