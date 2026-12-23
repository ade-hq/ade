import { expect, it } from "vitest";
import { detectPlatform, type KeyLike } from "../actions/keys";
import { isMacOS, wordMove } from "./word-keys";

const press = (fields: Partial<KeyLike>): KeyLike => ({
  key: "ArrowLeft",
  code: "ArrowLeft",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: true,
  ...fields,
});

it("moves by word with Option and an arrow on a Mac", () => {
  expect(wordMove(press({}), "mac")).toBe("\x1bb");
  expect(
    wordMove(press({ key: "ArrowRight", code: "ArrowRight" }), "mac"),
  ).toBe("\x1bf");
});

it("leaves every other key and every other system to xterm", () => {
  expect(wordMove(press({}), "other")).toBeUndefined();
  expect(wordMove(press({ altKey: false }), "mac")).toBeUndefined();
  for (const modifier of ["ctrlKey", "metaKey", "shiftKey"] as const)
    expect(wordMove(press({ [modifier]: true }), "mac")).toBeUndefined();
  expect(
    wordMove(press({ key: "ArrowUp", code: "ArrowUp" }), "mac"),
  ).toBeUndefined();
  expect(wordMove(press({ key: "∫", code: "KeyB" }), "mac")).toBeUndefined();
});

// What each browser reports of its device. iPadOS in desktop mode is the
// Safari default on an iPad: it names a Mac and has a touch screen.
const mac =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15";
const devices = {
  macChrome: {
    userAgentData: { platform: "macOS" },
    platform: "MacIntel",
    userAgent: mac,
    maxTouchPoints: 0,
  },
  macSafari: { platform: "MacIntel", userAgent: mac, maxTouchPoints: 0 },
  iPadDesktopMode: { platform: "MacIntel", userAgent: mac, maxTouchPoints: 5 },
  iPad: {
    platform: "iPad",
    userAgent: "Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X)",
    maxTouchPoints: 5,
  },
  iPhone: {
    platform: "iPhone",
    userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)",
    maxTouchPoints: 5,
  },
  linux: {
    userAgentData: { platform: "Linux" },
    platform: "Linux x86_64",
    userAgent: "Mozilla/5.0 (X11; Linux x86_64)",
    maxTouchPoints: 0,
  },
};

it("offers Option as Meta on macOS only, while an iPhone and an iPad keep ⌘", () => {
  expect(isMacOS(devices.macChrome)).toBe(true);
  expect(isMacOS(devices.macSafari)).toBe(true);
  for (const device of ["iPadDesktopMode", "iPad", "iPhone"] as const) {
    expect(isMacOS(devices[device]), device).toBe(false);
    expect(detectPlatform(devices[device]), device).toBe("mac");
  }
  expect(isMacOS(devices.linux)).toBe(false);
  expect(isMacOS(undefined)).toBe(false);
});
