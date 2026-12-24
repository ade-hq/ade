import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fixtureWelcome } from "../ipc/fake/core";
import {
  keepBuild,
  keepWelcome,
  pairedWith,
  readCore,
  readWelcome,
  saveCore,
} from "./pairing";

const core = { endpoint: "a".repeat(64), relay: "https://relay.example" };
const other = { endpoint: "b".repeat(64), relay: "https://relay.example" };

describe("what is kept beside the paired core (ADE-677)", () => {
  beforeEach(() => {
    const kept = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => kept.get(key) ?? null,
      setItem: (key: string, value: string) => void kept.set(key, value),
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("stays until the phone is paired anew or revoked", () => {
    saveCore(core, true);
    expect(pairedWith(core)).toEqual({ core, paired: true });
    keepBuild(core, "b1");
    expect(pairedWith(core)).toEqual({ core, paired: true, build: "b1" });
    saveCore(core, true);
    expect(pairedWith(core)?.build).toBeUndefined();
    keepBuild(core, "b2");
    saveCore(core, false);
    expect(pairedWith(core)).toBeNull();
    expect(readCore()).toEqual({ core, paired: false });
  });

  it("gives a core's last welcome back for that core only", () => {
    saveCore(core, true);
    expect(readWelcome(core)).toBeUndefined();
    keepWelcome(core, fixtureWelcome);
    expect(readWelcome(core)).toEqual(fixtureWelcome);
    expect(readWelcome(other)).toBeUndefined();
  });

  it("does not bring back a core that another tab has replaced", () => {
    saveCore(other, true);
    keepBuild(core, "b1");
    expect(readCore()).toEqual({ core: other, paired: true });
    keepWelcome(core, fixtureWelcome);
    expect(readWelcome(core)).toBeUndefined();
  });
});
