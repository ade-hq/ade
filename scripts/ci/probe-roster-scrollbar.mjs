import { readFileSync, writeFileSync } from "node:fs";

const source = readFileSync("ui/e2e/global-roster.spec.ts", "utf8");
// The file prefix declares the same roster fixture without registering its cases.
const firstTest = source.indexOf("\ntest(");
if (firstTest === -1) throw new Error("Could not find the roster fixtures");
const measurement = `
// Playwright Chromium otherwise hides native scrollbars in headless mode.
test.use({ launchOptions: { ignoreDefaultArgs: ["--hide-scrollbars"] } });
test("a scrollbar drag takes over while the account answer is held", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 600 });
  const pm = paymentRoles[0]!;
  const design = paymentRoles[3]!;
  await addCore(
    page,
    [
      pm,
      ...Array.from({ length: 5 }, (_, index) => ({
        ...pm,
        key: \`worker-\${index}\`,
        serial: 50 + index,
        title: \`Worker \${index}\`,
      })),
      design,
    ],
    { projects: [payments], holdMissingAccount: "legacy" },
  );
  await openAgents(page, "/?section=agents");
  await page.addStyleTag({
    content: "* { overflow-anchor: none !important; }",
  });
  await page.evaluate(() => {
    const events: object[] = [];
    const card = () =>
      document.querySelector('[data-role-key="design"] .saved-role-start');
    const pane = () => card()?.closest<HTMLElement>(".pane");
    const sample = (label: string) => ({
      label,
      time: Math.round(performance.now()),
      y: pane()?.scrollTop,
      keeping: card()?.closest(".roster")?.hasAttribute("data-keeping"),
      pending: card()?.hasAttribute("data-settling"),
    });
    Object.assign(window, { scrollbarProbe: { events, sample } });
    for (const type of [
      "pointerover",
      "pointerdown",
      "pointermove",
      "pointerup",
      "mouseover",
      "mousedown",
      "mousemove",
      "mouseup",
      "scroll",
    ]) {
      window.addEventListener(
        type,
        (event) => {
          if (!card() || (type === "scroll" && event.target !== pane()))
            return;
          const mouse = event instanceof MouseEvent ? event : undefined;
          const target = event.target;
          events.push({
            ...sample(type),
            trusted: event.isTrusted,
            x: mouse?.clientX,
            pointerY: mouse?.clientY,
            target:
              target instanceof Element
                ? target.tagName + "." + target.className
                : null,
          });
        },
        { capture: true, passive: true },
      );
    }
  });
  await row(page, design.title, payments.name).click();
  const card = page.locator('[data-role-key="design"] .saved-role-start');
  await expect(card).toBeFocused();
  await expect(card.getByRole("button", { name: "Повторить" })).toBeVisible();
  await expect(card.locator("xpath=ancestor::ul")).toHaveAttribute(
    "data-keeping",
    "",
  );

  const geometry = await card.evaluate(async (element) => {
    const pane = element.closest<HTMLElement>(".pane")!;
    pane.scrollTop = pane.scrollHeight;
    for (let index = 0; index < 2; index++)
      await new Promise<void>((done) => requestAnimationFrame(() => done()));
    const box = pane.getBoundingClientRect();
    const style = getComputedStyle(pane);
    const right = parseFloat(style.borderRightWidth);
    const gutter =
      pane.offsetWidth -
      pane.clientWidth -
      right -
      parseFloat(style.borderLeftWidth);
    const thumb = (pane.clientHeight * pane.clientHeight) / pane.scrollHeight;
    return {
      y: pane.scrollTop,
      keeping: element.closest(".roster")?.hasAttribute("data-keeping"),
      pending: element.hasAttribute("data-settling"),
      gutter,
      max: pane.scrollHeight - pane.clientHeight,
      x: box.right - right - (gutter > 1 ? gutter / 2 : 3),
      thumbY: box.bottom - parseFloat(style.borderBottomWidth) - thumb / 2,
    };
  });
  expect(geometry.pending).toBe(true);
  expect(geometry.keeping).toBe(true);
  const read = (label: string) =>
    page.evaluate(
      (name) =>
        (
          window as unknown as {
            scrollbarProbe: {
              sample(label: string): {
                label: string;
                y: number;
                keeping: boolean;
                pending: boolean;
              };
            };
          }
        ).scrollbarProbe.sample(name),
      label,
    );
  await page.mouse.move(geometry.x, geometry.thumbY);
  await shot(page, {
    path: test.info().outputPath("native-scrollbar-before.png"),
  });
  await page.mouse.down();
  const down = await read("down");
  await page.mouse.move(geometry.x, Math.max(170, geometry.thumbY - 180), {
    steps: 8,
  });
  await page.evaluate(
    () =>
      new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      ),
  );
  const moved = await read("moved");
  await page.mouse.up();
  await page.evaluate(
    () =>
      new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      ),
  );
  const end = await read("up");
  const events = await page.evaluate(
    () =>
      (window as unknown as { scrollbarProbe: { events: object[] } })
        .scrollbarProbe.events,
  );
  console.log(
    "scrollbar-probe",
    JSON.stringify({ geometry, down, moved, end, events }),
  );
  await shot(page, {
    path: test.info().outputPath("native-scrollbar-after.png"),
  });
  if (geometry.gutter <= 1 && Math.abs(moved.y - geometry.y) < 2) {
    console.log(
      "scrollbar-probe: no draggable native scrollbar at the sampled edge",
    );
    return;
  }
  expect(end.pending).toBe(true);
  expect(end.keeping).toBe(false);
  expect(moved.y).toBeLessThan(geometry.y);
  expect(end.y).toBe(moved.y);
});
`;
writeFileSync(
  "ui/e2e/native-scrollbar-probe.spec.ts",
  source.slice(0, firstTest) + measurement,
);
