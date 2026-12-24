// Probe: runs this file on the branch of ADE-461 for its pictures.
// ADE-280: shots of the terminal's rendering for the side-by-side comparison
// with a native terminal (the same sample in foot, captured once on the CI
// runner while ADE-280 was open). The demo terminal draws
// research-terminal-render.sample.ts at device pixel ratios 1, 1.25 and 1.5,
// with the WebGL renderer and with the DOM one it falls back to, and the page
// at the four window widths. Each test writes what the renderer measured
// (columns, rows, the cell in CSS and device pixels, the WebGL glyph canvas,
// the terminal's font faces) to metrics.json beside its shot and prints it to
// the log, and fails when the renderer is not the one asked for, the glyph
// canvas would clip or stretch the grid, or the WebGL renderer draws the Nerd
// icons as missing-glyph boxes.
import { writeFile } from "node:fs/promises";
import { inflateSync } from "node:zlib";
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import {
  columns,
  renderSample,
  sampleLines,
} from "./research-terminal-render.sample";
import { shot } from "./support/core-build";

type Renderer = "webgl" | "dom";
type Metrics = NonNullable<Awaited<ReturnType<typeof measure>>>;

const widest = Math.max(...sampleLines.map(columns));

async function openSample(page: Page, renderer: Renderer) {
  await page.addInitScript(
    ({ transcript, dom }) => {
      window.ADE_DEMO_TRANSCRIPT = transcript;
      if (dom) window.ADE_RENDERER = "dom";
    },
    { transcript: renderSample, dom: renderer === "dom" },
  );
  await page.goto("./?terminal=demo");
  const screen = page.locator(".terminal-screen");
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  await expect(screen).toHaveAttribute("data-renderer", renderer);
  // The sample is written once the view has sent its size.
  await expect(screen.locator(".terminal-empty")).toHaveCount(0);
  await expect(screen).not.toHaveAttribute("data-cols", "32");
  await screen.getByRole("textbox", { name: "Ввод в терминал" }).focus();
  await settle(page);
  return screen;
}

async function settle(page: Page) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    for (let frame = 0; frame < 4; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });
}

async function measure(page: Page, info: TestInfo, name: string) {
  const metrics = await page.evaluate(() => {
    const screen = document.querySelector(".terminal-screen");
    const grid = screen?.querySelector<HTMLElement>(".xterm-screen");
    if (!screen || !grid) return null;
    // xterm's overlay layers (the link underline) are canvases with an
    // `xterm-<name>-layer` class at the grid's logical size; the WebGL
    // renderer draws the glyphs into its own canvas, which has no class and
    // takes its backing size from the browser's device-pixel observer.
    const glyphs = grid.querySelector<HTMLCanvasElement>(
      'canvas:not([class$="-layer"])',
    );
    const overlay = grid.querySelector<HTMLCanvasElement>(
      'canvas[class$="-layer"]',
    );
    const cols = Number(screen.getAttribute("data-cols"));
    const rows = Number(screen.getAttribute("data-rows"));
    const box = grid.getBoundingClientRect();
    const glyphBox = glyphs?.getBoundingClientRect();
    const dpr = window.devicePixelRatio;
    // The bundled faces of the terminal's stack and whether each has loaded.
    const fonts: string[] = [];
    document.fonts.forEach((face) => {
      const family = face.family.replace(/^["']|["']$/g, "");
      if (/^(JetBrains Mono|ADE Terminal)/.test(family))
        fonts.push(`${family} ${face.weight} ${face.status}`);
    });
    return {
      dpr,
      fonts,
      renderer: screen.getAttribute("data-renderer"),
      cols,
      rows,
      cssCell: { width: box.width / cols, height: box.height / rows },
      deviceCell: glyphs
        ? { width: glyphs.width / cols, height: glyphs.height / rows }
        : null,
      glyphCanvas:
        glyphs && glyphBox
          ? {
              width: glyphs.width,
              height: glyphs.height,
              cssWidth: glyphBox.width,
              cssHeight: glyphBox.height,
              // An existing WebGL2 context comes back; a 2D canvas gives null.
              webgl2: glyphs.getContext("webgl2") !== null,
            }
          : null,
      logicalCanvas: overlay
        ? { width: overlay.width, height: overlay.height }
        : null,
      // Where the grid starts, in device pixels; a fraction here resamples it.
      deviceOrigin: { x: box.left * dpr, y: box.top * dpr },
    };
  });
  const line = `${info.project.name} ${name} ${JSON.stringify(metrics)}`;
  console.log(`ADE-280 metrics ${line}`);
  await writeFile(
    info.outputPath(`${info.project.name}-${name}-metrics.json`),
    JSON.stringify(metrics, null, 2),
  );
  return metrics;
}

/**
 * The WebGL glyph canvas holds the whole grid at whole device pixels: backed
 * at the size xterm laid the grid out at (smaller clips the right and bottom
 * columns), a whole number of device pixels per cell, and shown at its
 * backing size (a CSS box that differs stretches every glyph).
 */
function expectWholeGrid(metrics: Metrics | null) {
  expect(metrics, "the terminal's metrics").not.toBeNull();
  if (!metrics || metrics.renderer !== "webgl") return;
  const { glyphCanvas, logicalCanvas, cols, rows, dpr } = metrics;
  expect(glyphCanvas, "the WebGL glyph canvas").not.toBeNull();
  expect(logicalCanvas, "xterm's overlay canvas").not.toBeNull();
  if (!glyphCanvas || !logicalCanvas) return;
  expect(glyphCanvas.webgl2, "the glyph canvas draws with WebGL2").toBe(true);
  expect(
    { width: glyphCanvas.width, height: glyphCanvas.height },
    "the glyph canvas backs the whole grid",
  ).toEqual(logicalCanvas);
  expect(
    Number.isInteger(glyphCanvas.width / cols) &&
      Number.isInteger(glyphCanvas.height / rows),
    `whole device pixels per cell: ${glyphCanvas.width}/${cols} by ${glyphCanvas.height}/${rows}`,
  ).toBe(true);
  expect(
    Math.abs(glyphCanvas.cssWidth * dpr - glyphCanvas.width),
    "the glyph canvas is shown at its backing width",
  ).toBeLessThanOrEqual(1);
  expect(
    Math.abs(glyphCanvas.cssHeight * dpr - glyphCanvas.height),
    "the glyph canvas is shown at its backing height",
  ).toBeLessThanOrEqual(1);
}

/** PNG's Paeth predictor: whichever neighbour is nearest left + up - corner. */
function paeth(left: number, up: number, corner: number) {
  const guess = left + up - corner;
  const fromLeft = Math.abs(guess - left);
  const fromUp = Math.abs(guess - up);
  const fromCorner = Math.abs(guess - corner);
  if (fromLeft <= fromUp && fromLeft <= fromCorner) return left;
  return fromUp <= fromCorner ? up : corner;
}

/** The pixels of an 8-bit, non-interlaced RGB or RGBA PNG, row by row. */
function decodePng(png: Buffer) {
  let at = 8;
  let width = 0;
  let height = 0;
  let header = "";
  const compressed: Buffer[] = [];
  while (at < png.length) {
    const length = png.readUInt32BE(at);
    const type = png.toString("latin1", at + 4, at + 8);
    const data = png.subarray(at + 8, at + 8 + length);
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      header = [data[8], data[9], data[12]].join(",");
    } else if (type === "IDAT") compressed.push(data);
    else if (type === "IEND") break;
    at += 12 + length;
  }
  // Bit depth 8, colour type 2 (RGB) or 6 (RGBA), no interlace.
  expect(["8,2,0", "8,6,0"], "the screenshot's PNG format").toContain(header);
  const channels = header === "8,6,0" ? 4 : 3;
  const raw = inflateSync(Buffer.concat(compressed));
  const stride = width * channels;
  const rows = new Uint8Array(height * stride);
  const byte = (array: Uint8Array, index: number) => array[index] ?? 0;
  // Checked once for the image below: an assertion per byte is a recorded
  // step each, millions per screenshot, and ran the hosted shards out of time.
  const unknownFilters = new Set<number>();
  for (let y = 0; y < height; y++) {
    const filter = byte(raw, y * (stride + 1));
    if (filter > 4) unknownFilters.add(filter);
    for (let x = 0; x < stride; x++) {
      const value = byte(raw, y * (stride + 1) + 1 + x);
      const left = x >= channels ? byte(rows, y * stride + x - channels) : 0;
      const up = y > 0 ? byte(rows, (y - 1) * stride + x) : 0;
      let predicted = 0;
      if (filter === 1) predicted = left;
      else if (filter === 2) predicted = up;
      else if (filter === 3) predicted = (left + up) >> 1;
      else if (filter === 4) {
        const corner =
          x >= channels && y > 0
            ? byte(rows, (y - 1) * stride + x - channels)
            : 0;
        predicted = paeth(left, up, corner);
      }
      rows[y * stride + x] = (value + predicted) & 255;
    }
  }
  expect(
    { bytes: raw.length, unknownFilters: [...unknownFilters] },
    "the screenshot's pixel data: one filter byte and a full row per line",
  ).toEqual({ bytes: height * (stride + 1), unknownFilters: [] });
  return { width, height, channels, rows };
}

// The Nerd icons of the powerline line: folder, Node, branch, Rust, Linux.
const icons = ["\uf07b", "\ue718", "\uf418", "\ue7a8", "\uf17c"];
const iconLine = sampleLines.findIndex((line) => line.includes("\uf418"));

/**
 * The WebGL renderer drew the Nerd icons, not the missing-glyph box. Five
 * different icons have different shapes, while a face that never loaded leaves
 * one box in every cell. A cell's ink is its pixels that differ from its most
 * common colour (the background) by more than 45 % of the cell's strongest
 * difference, so neither the icons' colours nor their contrast count. Measured
 * on the hosted shots of ADE-280 (gate 49935141814 and 49893691659): five boxes
 * overlap pairwise with a median of 0.93 to 1, five drawn icons 0.29 to 0.42.
 */
async function expectIconsDrawn(page: Page, metrics: Metrics) {
  const { deviceCell, rows } = metrics;
  if (!deviceCell) return;
  const png = await shot(page.locator(".terminal-screen .xterm-screen"), {
    animations: "disabled",
  });
  const image = decodePng(png);
  const line = sampleLines[iconLine] ?? "";
  const row = rows - sampleLines.length + iconLine;
  const inks = icons.map((icon) => {
    const col = columns(line.slice(0, line.indexOf(icon)));
    const pixels: number[][] = [];
    for (let y = 0; y < deviceCell.height; y++)
      for (let x = 0; x < deviceCell.width; x++) {
        const offset =
          ((row * deviceCell.height + y) * image.width +
            col * deviceCell.width +
            x) *
          image.channels;
        pixels.push([0, 1, 2].map((c) => image.rows[offset + c] ?? 0));
      }
    const counts = new Map<string, number>();
    for (const pixel of pixels) {
      const key = pixel.join(",");
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    const background = [...counts].sort((a, b) => b[1] - a[1])[0]?.[0] ?? "";
    const [r = 0, g = 0, b = 0] = background.split(",").map(Number);
    const distance = pixels.map(
      ([pr = 0, pg = 0, pb = 0]) =>
        Math.abs(pr - r) + Math.abs(pg - g) + Math.abs(pb - b),
    );
    const cut = Math.max(48, Math.max(...distance) * 0.45);
    const ink = new Set<number>();
    distance.forEach((value, index) => {
      if (value > cut) ink.add(index);
    });
    return { col, ink };
  });
  const area = deviceCell.width * deviceCell.height;
  const found = inks.map(({ col, ink }) => `col ${col}: ${ink.size}/${area}`);
  for (const { ink } of inks)
    expect(ink.size, `every icon has ink (${found})`).toBeGreaterThan(
      area * 0.04,
    );
  // How much two cells' ink overlaps, from 0 (none) to 1 (the same shape).
  const overlaps = inks.flatMap(({ ink: first }, a) =>
    inks.slice(a + 1).map(({ ink: second }) => {
      let shared = 0;
      for (const pixel of first) if (second.has(pixel)) shared++;
      return shared / (first.size + second.size - shared);
    }),
  );
  overlaps.sort((a, b) => a - b);
  const median = ((overlaps[4] ?? 1) + (overlaps[5] ?? 1)) / 2;
  expect(
    median,
    `the icons differ in shape, not one missing-glyph box (${found}; overlaps ${overlaps.map((o) => o.toFixed(2))})`,
  ).toBeLessThan(0.7);
}

/**
 * A page at a device pixel ratio, in a browser of its own. Chromium's
 * device-pixel observer, which sizes the WebGL glyph canvas, follows the
 * browser's own scale rather than the emulated one: at an emulated 1.25 the
 * canvas was backed at its CSS size, stretched, and cut the grid a fifth from
 * the right. So Chromium starts at the scale it emulates, as a display at that
 * scale would run it. Launch options are fixed per worker, so the browser is
 * started here, per test, rather than through the shared one.
 */
const scaled = test.extend<{ dpr: number; scaledPage: Page }>({
  dpr: [1, { option: true }],
  scaledPage: async (
    {
      dpr,
      browserName,
      playwright,
      launchOptions,
      baseURL,
      colorScheme,
      locale,
    },
    use,
  ) => {
    const browser = await playwright[browserName].launch({
      ...launchOptions,
      args: [
        ...(launchOptions.args ?? []),
        ...(browserName === "chromium"
          ? [`--force-device-scale-factor=${dpr}`]
          : []),
      ],
    });
    try {
      const context = await browser.newContext({
        baseURL,
        colorScheme,
        locale,
        deviceScaleFactor: dpr,
        viewport: { width: 1024, height: 1100 },
      });
      await use(await context.newPage());
    } finally {
      await browser.close();
    }
  },
});

for (const dpr of [1, 1.25, 1.5]) {
  scaled.describe(`terminal rendering at device pixel ratio ${dpr}`, () => {
    scaled.use({ dpr });

    for (const renderer of ["webgl", "dom"] as const) {
      scaled(
        `the sample with the ${renderer} renderer`,
        async ({ scaledPage: page }, info) => {
          const screen = await openSample(page, renderer);
          const name = `dpr${dpr}-${renderer}`;
          const metrics = await measure(page, info, name);
          await shot(screen, {
            path: info.outputPath(`${info.project.name}-${name}.png`),
          });
          // The page ran at the scale asked for, and the whole sample is on
          // screen, unwrapped; checked after the shot is kept.
          expect(metrics?.dpr, "the page's device pixel ratio").toBe(dpr);
          expect(metrics?.rows ?? 0).toBeGreaterThanOrEqual(sampleLines.length);
          expect(metrics?.cols ?? 0).toBeGreaterThanOrEqual(widest);
          expectWholeGrid(metrics);
          if (renderer === "webgl" && metrics)
            await expectIconsDrawn(page, metrics);

          if (dpr !== 1 || renderer !== "webgl" || !metrics) return;
          // A selection over three lines of the listing, the pointer left on
          // the terminal so its scrollbar shows.
          const grid = await screen.locator(".xterm-screen").boundingBox();
          if (!grid) return;
          const { width, height } = metrics.cssCell;
          const row = (line: number) =>
            metrics.rows - sampleLines.length + line;
          const at = (col: number, line: number) => ({
            x: grid.x + (col + 0.5) * width,
            y: grid.y + (row(line) + 0.5) * height,
          });
          const start = at(0, 22);
          const end = at(44, 24);
          await page.mouse.move(start.x, start.y);
          await page.mouse.down();
          await page.mouse.move(end.x, end.y, { steps: 6 });
          await page.mouse.up();
          await settle(page);
          await shot(screen, {
            path: info.outputPath(`${info.project.name}-${name}-selection.png`),
          });
        },
      );
    }
  });
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`the demo terminal page with the sample at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: 1100 });
    await openSample(page, "webgl");
    const metrics = await measure(page, info, `page-${width}`);
    await shot(page, {
      path: info.outputPath(`${info.project.name}-page-${width}.png`),
      fullPage: true,
      animations: "disabled",
    });
    expectWholeGrid(metrics);
  });
}
