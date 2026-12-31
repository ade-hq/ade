import { readFileSync, writeFileSync } from "node:fs";

function instrument(file, replacements, helpers = "recordOverview") {
  const path = `ui/e2e/${file}.spec.ts`;
  let body = readFileSync(path, "utf8");
  for (const [anchor, replacement] of replacements) {
    if (body.split(anchor).length !== 2) {
      throw new Error(`Expected one anchor in ${path}: ${anchor}`);
    }
    body = body.replace(anchor, replacement);
  }
  writeFileSync(
    path,
    `import { ${helpers} } from "./support/overview-measurement";\n` + body,
  );
}

instrument("shell", [
  [
    "      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);",
    `      const point = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
      await recordOverview(page, block + " before mouse move", point);
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await recordOverview(page, block + " after mouse move", point);`,
  ],
]);

instrument("team", [
  [
    "      const demo = await overviewHeight(page);",
    `      const demo = await overviewHeight(page);
      await recordOverview(page, "task-height demo", { taskRow, height: demo });`,
  ],
  [
    "      const worst = await overviewHeight(page);",
    `      const worst = await overviewHeight(page);
      await recordOverview(page, "task-height worst", { taskRow, height: worst });`,
  ],
]);

instrument(
  "usage",
  [
    [
      "const spendFrames = [",
      `const spendFrames = [
  { locale: "ru", width: 320, height: 568 },
  { locale: "en", width: 320, height: 568 },
  { locale: "ru", width: 768, height: 1024 },
  { locale: "en", width: 768, height: 1024 },`,
    ],
    [
      '      await expect(button).toHaveAttribute("aria-expanded", "false");\n      await expectSpendSummary(',
      `      await expect(button).toHaveAttribute("aria-expanded", "false");
      await captureUsageGeometry(page, frame);
      if (width === 320 || width === 768) return;
      await expectSpendSummary(`,
    ],
  ],
  "captureUsageGeometry",
);
