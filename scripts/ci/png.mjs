// Reads a PNG far enough to say that it holds a whole picture: every chunk's
// checksum, the end chunk, and pixel data of exactly the size the header
// promises. A file that merely exists, is cut short or shows one flat colour
// proves nothing about a window.
import { crc32, inflateSync } from "node:zlib";

const SIGNATURE = Buffer.from("89504e470d0a1a0a", "hex");
/** Samples per pixel for each PNG colour type. */
const CHANNELS = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 };
/** One flat colour leaves only a handful of different bytes. */
const FEWEST_BYTE_VALUES = 32;

/** The picture's size; throws when the bytes are not a whole picture. */
export function readPng(bytes) {
  if (!bytes.subarray(0, 8).equals(SIGNATURE)) throw new Error("not a PNG");
  let header;
  let ended = false;
  const data = [];
  for (let at = 8; at < bytes.length && !ended;) {
    if (at + 12 > bytes.length) throw new Error("the PNG is cut short");
    const end = at + 8 + bytes.readUInt32BE(at);
    if (end + 4 > bytes.length) throw new Error("the PNG is cut short");
    const chunk = bytes.subarray(at + 4, end);
    if (crc32(chunk) !== bytes.readUInt32BE(end))
      throw new Error("a chunk of the PNG is damaged");
    const type = chunk.toString("latin1", 0, 4);
    if (type === "IHDR") header = chunk.subarray(4);
    if (type === "IDAT") data.push(chunk.subarray(4));
    if (type === "IEND") ended = true;
    at = end + 4;
  }
  if (!header || !ended) throw new Error("the PNG is cut short");

  const width = header.readUInt32BE(0);
  const height = header.readUInt32BE(4);
  const channels = CHANNELS[header[9]];
  if (!channels || header[12] !== 0)
    throw new Error("the PNG is of a kind this check does not read");
  const row = 1 + Math.ceil((width * header[8] * channels) / 8);
  const pixels = inflateSync(Buffer.concat(data));
  if (pixels.length !== row * height)
    throw new Error("the PNG does not hold all its rows");
  if (new Set(pixels).size < FEWEST_BYTE_VALUES)
    throw new Error("the PNG shows one flat colour");
  return { width, height };
}
