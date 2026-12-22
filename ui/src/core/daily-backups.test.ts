import { flush } from "solid-js";
import { beforeEach, expect, it, vi } from "vitest";
import { createDailyBackups, readDailyReply } from "./daily-backups";

const bridge = vi.hoisted(() => ({
  invoke: vi.fn<(command: string, args?: { id: string }) => Promise<unknown>>(),
  isTauri: vi.fn<() => boolean>(),
}));
vi.mock("@tauri-apps/api/core", () => bridge);

const copy = { id: "opaque-copy", date: "2026-12-20", schema: 27 };
const other = { ...copy, id: "opaque-other-copy" };
const empty = { status: "ready", choices: [] };
const listed = { status: "ready", choices: [copy] };
const pending = { status: "pending", choices: [copy] };
const restored = { status: "restored", choices: [] };
const active = () => true;

beforeEach(() => {
  bridge.invoke.mockReset();
  bridge.isTauri.mockReturnValue(true);
});

it("validates the operation, choice count and safe metadata without parsing the ID", () => {
  expect(readDailyReply("list", listed)).toEqual(listed);
  expect(readDailyReply("list", empty)).toEqual(empty);
  expect(readDailyReply("status", pending)).toEqual({
    status: "pending",
    choice: copy,
  });
  expect(readDailyReply("restore", restored)).toEqual({ status: "restored" });
  for (const response of [
    { status: "ready", choices: [copy, copy] },
    { status: "pending", choices: [] },
    { status: "pending", choices: [copy, other] },
    { status: "busy", choices: [copy] },
    { status: "ready", choices: [{ ...copy, date: "2026-02-31" }] },
    { status: "ready", choices: [{ ...copy, date: "/private/path" }] },
  ]) {
    expect(readDailyReply("list", response)).toEqual({ status: "failed" });
  }
  expect(readDailyReply("status", listed)).toEqual({ status: "failed" });
  expect(readDailyReply("list", restored)).toEqual({ status: "failed" });
  expect(readDailyReply("restore", pending)).toEqual({ status: "failed" });
});

it("keeps the confirmed copy across the preflight and blocks duplicate work", async () => {
  const backups = createDailyBackups(() => "old-core");
  bridge.invoke.mockResolvedValueOnce(listed).mockResolvedValueOnce(restored);
  const first = backups.restore(copy, false, active);
  await backups.restore(copy, false, active);
  await first;
  flush();
  expect(bridge.invoke.mock.calls).toEqual([
    ["daily_backup_list"],
    ["daily_backup_restore", { id: copy.id }],
  ]);
  expect(backups.notice()).toEqual({
    kind: "restored",
    previousInstance: "old-core",
  });
});

it("requires new confirmation when preflight sees another ID with identical metadata", async () => {
  const backups = createDailyBackups(() => undefined);
  bridge.invoke
    .mockResolvedValueOnce(pending)
    .mockResolvedValueOnce({ status: "pending", choices: [other] });
  await backups.check(true);
  flush();
  const first = backups.notice();
  if (first?.kind !== "pending") throw new Error("Expected a pending choice");
  await backups.restore(first.choice, true, active);
  flush();
  expect(backups.notice()).toEqual({ kind: "pending", choice: other });
  await backups.restore(first.choice, true, active);
  expect(bridge.invoke.mock.calls).toEqual([
    ["daily_backup_status"],
    ["daily_backup_status"],
  ]);
});

it("uses only the status reply to offer a pending retry found while listing", async () => {
  const backups = createDailyBackups(() => undefined);
  bridge.invoke.mockResolvedValueOnce(pending).mockResolvedValueOnce({
    status: "pending",
    choices: [other],
  });
  expect(await backups.list(active)).toBeUndefined();
  flush();
  expect(backups.notice()).toEqual({ kind: "pending", choice: other });
  expect(bridge.invoke.mock.calls).toEqual([
    ["daily_backup_list"],
    ["daily_backup_status"],
  ]);
});

it("discards a preflight result after its panel is left", async () => {
  const backups = createDailyBackups(() => undefined);
  let current = true;
  bridge.invoke.mockImplementationOnce(async () => {
    current = false;
    return listed;
  });
  await backups.restore(copy, false, () => current);
  expect(bridge.invoke.mock.calls).toEqual([["daily_backup_list"]]);
});

it("reports unavailable outside Tauri without invoking the bridge", async () => {
  bridge.isTauri.mockReturnValue(false);
  const backups = createDailyBackups(() => undefined);
  expect(await backups.list(active)).toEqual({ status: "unavailable" });
  expect(bridge.invoke).not.toHaveBeenCalled();
});
