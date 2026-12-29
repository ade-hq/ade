import { expect, it, vi } from "vitest";
import { planSaved, readProjectPlan } from "./project-plan-read";

it("shares one pending project read per connection and retries a refusal", async () => {
  const request = vi.fn(async (): Promise<never> => {
    throw new Error("offline");
  });
  const client = { request };
  const joined = vi.fn();
  const first = readProjectPlan(client, "project", joined);
  expect(readProjectPlan(client, "project", joined)).toBe(first);
  const other = readProjectPlan(client, "other", joined);
  const separate = readProjectPlan({ request }, "project", joined);
  expect(request).toHaveBeenCalledTimes(3);
  expect(joined).toHaveBeenCalledTimes(1);
  await Promise.all(
    [first, other, separate].map((read) =>
      expect(read).rejects.toThrow("offline"),
    ),
  );
  await expect(readProjectPlan(client, "project", joined)).rejects.toThrow(
    "offline",
  );
  expect(request).toHaveBeenCalledTimes(4);
  expect(joined).toHaveBeenCalledTimes(1);
});

it("does not give a reader a pre-save request after saving the plan", async () => {
  const client = {
    request: vi.fn(async (): Promise<never> => {
      throw new Error("offline");
    }),
  };
  const joined = vi.fn();
  const old = readProjectPlan(client, "project", joined);
  planSaved(client);
  const current = readProjectPlan(client, "project", joined);
  expect(current).not.toBe(old);
  await Promise.allSettled([old, current]);
  expect(client.request).toHaveBeenCalledTimes(2);
});

it("shows the shared answer then catches up to a newer project event", async () => {
  const reply = (revision: number) => ({
    revision,
    mode: "legacy" as const,
    plan: null,
    roles: [],
    limits: [],
  });
  let revision = 1;
  const client = { request: vi.fn(async () => reply(revision)) };
  const editor = readProjectPlan(client, "p", vi.fn());
  revision = 2;
  let again = false;
  const list = readProjectPlan(client, "p", () => {
    again = true;
  });
  expect(list).toBe(editor);
  expect((await list).revision).toBe(1);
  expect(again).toBe(true);
  if (again)
    expect((await readProjectPlan(client, "p", vi.fn())).revision).toBe(2);
  expect(client.request).toHaveBeenCalledTimes(2);
});
