// Makes every icon file of the app from the two drawings beside this script:
//
//   node app/src-tauri/icons/make.mjs      after `bun install --frozen-lockfile`
//
// icon.svg is the mark of the window's header on a dark plate. icon-small.svg is the same mark,
// larger and with a thicker line, for every size up to 48 pixels. `tauri icon` draws and encodes
// all of them; it takes one drawing at a time, so this script joins the small sizes of one of its
// ICO and ICNS files with the large sizes of another.
import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const icons = join(root, "app/src-tauri/icons");
const web = join(root, "ui/public/icons");
const LARGEST_SMALL = 48;

const large = readFileSync(join(icons, "icon.svg"), "utf8");
const small = readFileSync(join(icons, "icon-small.svg"), "utf8");

const work = mkdtempSync(join(tmpdir(), "ade-icons-"));

/** Runs `tauri icon` on a drawing and returns the folder of its files. */
function draw(name, svg, ...options) {
  const folder = join(work, name);
  mkdirSync(folder);
  const source = join(work, `${name}.svg`);
  writeFileSync(source, svg);
  const tauri = join(root, "node_modules/@tauri-apps/cli/tauri.js");
  execFileSync(
    process.execPath,
    [tauri, "icon", source, "--output", folder, ...options],
    { cwd: root, stdio: ["ignore", "ignore", "pipe"] },
  );
  return folder;
}

/** The drawing in a square view of `size` units around its centre: a larger view is a margin. */
function view(svg, size) {
  const at = 16 - size / 2;
  return svg.replace(
    'viewBox="0 0 32 32"',
    `viewBox="${at} ${at} ${size} ${size}"`,
  );
}

/** The images of an ICO file: each has a 16-byte row in the directory and its data. */
function icoImages(file) {
  const bytes = readFileSync(file);
  return Array.from({ length: bytes.readUInt16LE(4) }, (_, index) => {
    const row = Buffer.from(bytes.subarray(6 + index * 16, 22 + index * 16));
    const start = row.readUInt32LE(12);
    const data = bytes.subarray(start, start + row.readUInt32LE(8));
    return { size: row[0] || 256, row, data };
  });
}

function writeIco(file, images) {
  const head = Buffer.alloc(6);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(images.length, 4);
  let start = 6 + images.length * 16;
  for (const { row, data } of images) {
    row.writeUInt32LE(start, 12);
    start += data.length;
  }
  const rows = images.map(({ row }) => row);
  const data = images.map((image) => image.data);
  writeFileSync(file, Buffer.concat([head, ...rows, ...data]));
}

/** The ICNS types of 16 and 32 pixels: colours, their masks, and 16 points on a Retina screen. */
const SMALL_ICNS = new Set(["is32", "s8mk", "il32", "l8mk", "ic11"]);

/** The images of an ICNS file, each with its 8-byte head. */
function icnsImages(file) {
  const bytes = readFileSync(file);
  const images = [];
  for (let at = 8; at < bytes.length;) {
    const end = at + bytes.readUInt32BE(at + 4);
    images.push({
      type: bytes.toString("latin1", at, at + 4),
      bytes: bytes.subarray(at, end),
    });
    at = end;
  }
  return images;
}

/** Tauri writes the images in a random order; sorted, the same drawings give the same file. */
function writeIcns(file, images) {
  images.sort((a, b) => (a.type < b.type ? -1 : 1));
  const head = Buffer.from("icns\0\0\0\0", "latin1");
  const all = Buffer.concat([head, ...images.map((image) => image.bytes)]);
  all.writeUInt32BE(all.length, 4);
  writeFileSync(file, all);
}

try {
  // Linux: a file for each size, which the package puts into the hicolor theme.
  const linux = [
    [draw("linux-small", small, "--png", "16,22,24,32,48"), 16, 22, 24, 32, 48],
    [draw("linux-large", large, "--png", "128,256,512"), 128, 256, 512],
  ];
  for (const [folder, ...sizes] of linux)
    for (const name of sizes.map((size) => `${size}x${size}.png`))
      copyFileSync(join(folder, name), join(icons, name));

  // Windows.
  writeIco(join(icons, "icon.ico"), [
    ...icoImages(join(draw("windows-small", small), "icon.ico")).filter(
      ({ size }) => size <= LARGEST_SMALL,
    ),
    ...icoImages(join(draw("windows-large", large), "icon.ico")).filter(
      ({ size }) => size > LARGEST_SMALL,
    ),
  ]);

  // macOS: Apple's plate is 824 of 1024 pixels, and 14 of 16 at the smallest size.
  const macSmall = draw("mac-small", view(small, (32 * 16) / 14));
  const macLarge = draw("mac-large", view(large, (30 * 1024) / 824));
  writeIcns(join(icons, "icon.icns"), [
    ...icnsImages(join(macSmall, "icon.icns")).filter(({ type }) =>
      SMALL_ICNS.has(type),
    ),
    ...icnsImages(join(macLarge, "icon.icns")).filter(
      ({ type }) => !SMALL_ICNS.has(type),
    ),
  ]);

  // The browser's tab, and the phone's home screen, which cuts the corners itself.
  copyFileSync(join(icons, "icon-small.svg"), join(web, "icon.svg"));
  copyFileSync(join(linux[0][0], "32x32.png"), join(web, "icon-32.png"));
  const square = view(large, 30).replace(' rx="6.75"', "");
  copyFileSync(
    join(draw("phone", square, "--png", "180"), "180x180.png"),
    join(web, "apple-touch-icon.png"),
  );
} finally {
  rmSync(work, { recursive: true, force: true });
}
