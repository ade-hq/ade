// ADE-676, a probe, never merged: how long the phone's page needs until its
// connection has answered after a return, by how the link fared meanwhile.
import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  relay: string;
  projectName: string;
};
const returns = 5;
const delays = [0, 100, 300] as const;
type Mark = { at: number; what: string };

test.use({ viewport: { width: 390, height: 844 } });

const median = (values: readonly number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length / 2;
  return sorted.length % 2
    ? sorted[Math.floor(middle)]!
    : (sorted[middle - 1]! + sorted[middle]!) / 2;
};

for (const cut of ["lives", "silent", "closed", "later"])
  test(`return, link ${cut}`, async ({ page, request, browserName }) => {
    test.setTimeout(240_000);
    const medians: number[] = [];
    const lasts: number[] = [];
    await page.addInitScript(() => {
      const Plain = globalThis.WebSocket;
      globalThis.WebSocket = class extends Plain {
        constructor(url: string | URL, protocols?: string | string[]) {
          super(url, protocols);
          const shared = globalThis as { adeMarks?: Mark[] };
          (shared.adeMarks ??= []).push({
            at: performance.now(),
            what: "socket",
          });
        }
      };
    });
    for (const trip of delays) {
      await request.post(`/_phone-e2e/link?round-trip=${String(trip)}`);
      const offer = await request.post("/_phone-e2e/offer");
      const url = new URL(((await offer.json()) as { link: string }).link);
      const fields = new URLSearchParams(url.hash.slice(1));
      fields.set("r", new URL(fixture.relay).origin);
      url.hash = fields.toString();
      await page.goto("about:blank");
      await page.goto(url.href);
      await page
        .locator("#projects .project-item")
        .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
        .click({ timeout: 40_000 });
      await page.waitForTimeout(2_000);
      const live: number[] = [];
      const last: number[] = [];
      const sockets: number[] = [];
      for (let time = 0; time < returns; time += 1) {
        await page.evaluate(() => {
          Object.defineProperty(document, "visibilityState", {
            configurable: true,
            value: "hidden",
          });
          document.dispatchEvent(new Event("visibilitychange"));
        });
        if (cut !== "lives") await request.post(`/_phone-e2e/link?cut=${cut}`);
        const marks = await page.evaluate(async () => {
          const shared = globalThis as { adeMarks?: Mark[] };
          Reflect.deleteProperty(document, "visibilityState");
          shared.adeMarks = [];
          const start = performance.now();
          document.dispatchEvent(new Event("visibilitychange"));
          const seen = () => shared.adeMarks ?? [];
          // Connected, answered, and nothing new for a second.
          while (
            performance.now() - start < 20_000 &&
            !(
              seen().some(({ what }) => what.startsWith("answered")) &&
              !document.querySelector(".core-status[data-core]") &&
              performance.now() - (seen().at(-1)?.at ?? 0) > 1_000
            )
          )
            await new Promise((done) => setTimeout(done, 25));
          return seen().map(({ at, what }) => ({ at: at - start, what }));
        });
        const at = (what: string) =>
          marks.find((mark) => mark.what === what)?.at;
        // A new subscription, or the kept connection's own answer.
        const answered =
          at("answered events.subscribe") ?? at("answered core.status");
        live.push(answered ?? Number.POSITIVE_INFINITY);
        last.push(
          marks.filter(({ what }) => what.startsWith("answered")).at(-1)?.at ??
            Number.POSITIVE_INFINITY,
        );
        sockets.push(marks.filter(({ what }) => what === "socket").length);
      }
      medians.push(median(live));
      lasts.push(median(last));
      const round = (values: number[]) =>
        values.map((value) => value.toFixed(0)).join(" ");
      console.log(
        `ADE-676 ${browserName} ${cut} +${String(trip)} | connected: median ${median(live).toFixed(0)}, worst ${Math.max(...live).toFixed(0)} | ${round(live)} | last answer: median ${median(last).toFixed(0)}, worst ${Math.max(...last).toFixed(0)} | ${round(last)} | sockets dialled ${round(sockets)}`,
      );
      expect(live.every(Number.isFinite)).toBe(true);
    }
    // The slope between +100 and +300 ms: what waits for a trip, and nothing else.
    const trips = ([, near, far]: number[]) =>
      ((far! - near!) / (delays[2] - delays[1])).toFixed(1);
    console.log(
      `ADE-676 ${browserName} ${cut} | round trips: connected ${trips(medians)}, last answer ${trips(lasts)}`,
    );
  });
