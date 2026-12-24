// ADE-658, a probe: how long the phone's page says «нет данных» when it comes
// back from the background, on a real core, a real relay and real QUIC streams.
// The page is told that it was hidden and is seen again, as in
// connection.spec.ts; the process never sleeps, and a phone's radio is not here.
// ADE-661 adds a mark for every frame of the relay's socket and for every
// request and its answer (client.ts), so the trips show in their order.
import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  relay: string;
  slowRelay: string;
  projectName: string;
};

const returns = 3;

/** What the page showed and since when, in ms after its return. */
type Moment = {
  at: number;
  /** «нет данных» in the agent's card or in the limits. */
  empty: boolean;
  /** The agent's row and the account's limits are not on the page. */
  agent: boolean;
  limits: boolean;
  /** The badge «Нет связи». */
  away: boolean;
  /** What the line above says of the connection. */
  strip: string | null;
};

type Mark = { at: number; what: string };

test.use({ locale: "ru-RU", viewport: { width: 390, height: 844 } });

const median = (values: readonly number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length / 2;
  return sorted.length % 2
    ? sorted[Math.floor(middle)]!
    : (sorted[middle - 1]! + sorted[middle]!) / 2;
};

for (const roundTrip of [100])
  test(`returns with ${String(roundTrip)} ms added`, async ({
    page,
    request,
    browserName,
  }) => {
    test.setTimeout(180_000);
    const hosts: string[] = [];
    // The encrypted frames cannot be read here, so they are only counted.
    await page.addInitScript(() => {
      const shared = globalThis as { adeMarks?: Mark[] };
      const mark = (what: string) =>
        (shared.adeMarks ??= []).push({ at: performance.now(), what });
      const Plain = globalThis.WebSocket;
      globalThis.WebSocket = class extends Plain {
        #out = 0;
        #in = 0;
        constructor(url: string | URL, protocols?: string | string[]) {
          super(url, protocols);
          mark("socket dialled");
          this.addEventListener("open", () => mark("socket open"));
          this.addEventListener("message", () => {
            this.#in += 1;
            if (this.#in <= 4) mark(`socket in ${String(this.#in)}`);
          });
        }
        override send(data: Parameters<WebSocket["send"]>[0]) {
          this.#out += 1;
          if (this.#out <= 4) mark(`socket out ${String(this.#out)}`);
          super.send(data);
        }
      };
    });
    page.on("websocket", (socket) => hosts.push(new URL(socket.url()).host));
    const relay = roundTrip === 0 ? fixture.relay : fixture.slowRelay;
    expect(
      (
        await request.post(`/_phone-e2e/network?ms=${String(roundTrip)}`)
      ).status(),
    ).toBe(204);
    const offer = await request.post("/_phone-e2e/offer");
    expect(offer.ok()).toBe(true);
    const link = new URL(((await offer.json()) as { link: string }).link);
    const fields = new URLSearchParams(link.hash.slice(1));
    fields.set("r", new URL(relay).origin);
    link.hash = fields.toString();
    await page.goto(link.href);
    await page
      .locator("#projects .project-item")
      .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
      .click({ timeout: 30_000 });
    const agent = page.locator(".single-agent-card .single-agent-row").first();
    const limits = page.locator('[data-block="agent-limits"]');
    await expect(agent).toBeVisible({ timeout: 20_000 });
    await expect(limits.locator(".ov-agent-limits")).toBeVisible();
    const before = [await agent.innerText(), await limits.innerText()];

    const all: Moment[][] = [];
    const trips: Mark[][] = [];
    for (let time = 0; time < returns; time += 1) {
      const { moments, marks } = await page.evaluate(async () => {
        const pause = (ms: number) =>
          new Promise((done) => setTimeout(done, ms));
        const look = () => ({
          empty: Boolean(
            document.querySelector(
              '.single-agent-card > .ov-empty, [data-block="agent-limits"] .ov-empty',
            ),
          ),
          agent: !document.querySelector(
            ".single-agent-card .single-agent-row",
          ),
          limits: !document.querySelector(
            '[data-block="agent-limits"] .ov-agent-limits',
          ),
          away: [
            ...document.querySelectorAll(".project-head .state-badge"),
          ].some((badge) => badge.textContent?.includes("Нет связи")),
          strip:
            document
              .querySelector(".core-status[data-core]")
              ?.getAttribute("data-core") ?? null,
        });
        Object.defineProperty(document, "visibilityState", {
          configurable: true,
          value: "hidden",
        });
        document.dispatchEvent(new Event("visibilitychange"));
        await pause(200);
        Reflect.deleteProperty(document, "visibilityState");
        const shared = globalThis as { adeMarks?: Mark[] };
        shared.adeMarks = [];
        const moments: Moment[] = [];
        let last = JSON.stringify(look());
        const start = performance.now();
        const observer = new MutationObserver(() => {
          const now = look();
          const said = JSON.stringify(now);
          if (said === last) return;
          last = said;
          moments.push({ at: performance.now() - start, ...now });
        });
        observer.observe(document.body, {
          attributes: true,
          characterData: true,
          childList: true,
          subtree: true,
        });
        document.dispatchEvent(new Event("visibilitychange"));
        // Back is what stays for half a second, so a second blink counts too.
        const whole = () => {
          const now = moments.at(-1);
          return (
            now !== undefined &&
            !now.empty &&
            !now.agent &&
            !now.limits &&
            !now.away &&
            now.strip === null &&
            performance.now() - start - now.at > 500 &&
            fresh()
          );
        };
        // Every request that went out is answered, and nothing new for 0.5 s.
        const fresh = () => {
          const seen = shared.adeMarks ?? [];
          const count = (word: string) =>
            seen.filter(({ what }) => what.startsWith(word)).length;
          const asked = seen.filter(({ what }) => !what.startsWith("socket"));
          return (
            count("sent ") > 0 &&
            count("sent ") === count("answered ") &&
            performance.now() - (asked.at(-1)?.at ?? 0) > 500
          );
        };
        // Nothing said in 3 s: the page did not notice its return.
        while (
          !whole() &&
          performance.now() - start < (moments.length > 0 ? 20_000 : 3_000)
        )
          await pause(25);
        observer.disconnect();
        return {
          moments,
          marks: (shared.adeMarks ?? []).map(({ at, what }) => ({
            at: at - start,
            what,
          })),
        };
      });
      all.push(moments);
      trips.push(marks);
    }
    const after = [await agent.innerText(), await limits.innerText()];

    /** From the first moment `said` holds to the last one it ends, and when. */
    const span = (moments: Moment[], said: (moment: Moment) => boolean) => {
      const first = moments.findIndex(said);
      if (first < 0) return { from: 0, lasts: 0, back: 0 };
      const end = moments.map(said).lastIndexOf(true) + 1;
      const back = moments[end]?.at ?? Number.POSITIVE_INFINITY;
      return {
        from: moments[first]!.at,
        lasts: back - moments[first]!.at,
        back,
      };
    };
    const line = (name: string, values: number[]) =>
      console.log(
        `ADE-658 ${browserName} +${String(roundTrip)} ms | ${name}: n ${String(values.length)}, median ${median(values).toFixed(0)}, worst ${Math.max(...values).toFixed(0)}, best ${Math.min(...values).toFixed(0)} | ${values.map((value) => value.toFixed(0)).join(" ")}`,
      );
    const noData = all.map((one) => span(one, (now) => now.empty));
    const gone = all.map((one) => span(one, (now) => now.agent || now.limits));
    line(
      "return to «нет данных»",
      noData.map(({ from }) => from),
    );
    line(
      "«нет данных» stands",
      noData.map(({ lasts }) => lasts),
    );
    line(
      "return to all values again",
      gone.map(({ back }) => back),
    );
    for (const [name, said] of [
      ["no agent's row", (now) => now.agent],
      ["no limits", (now) => now.limits],
      ["badge «Нет связи»", (now) => now.away],
      ["strip above", (now) => now.strip !== null],
    ] as const satisfies [string, (moment: Moment) => boolean][])
      line(
        `${name} stands`,
        all.map((one) => span(one, said).lasts),
      );
    console.log(
      `ADE-658 ${browserName} +${String(roundTrip)} ms | causes: ${String(all.flat().filter(({ strip }) => strip === "failed").length)}, blinked twice: ${String(all.filter((one) => one.filter((now, at) => now.limits && !one[at - 1]?.limits).length > 1).length)}, sockets: ${String(hosts.length)}, same words after: ${String(before.join() === after.join())}`,
    );
    line(
      "return to the last answer",
      trips.map(
        (one) =>
          one.filter(({ what }) => what.startsWith("answered ")).at(-1)?.at ??
          Number.POSITIVE_INFINITY,
      ),
    );
    for (const [at, one] of trips.entries())
      console.log(
        `ADE-661 return ${String(at)} | ${one
          .filter(({ what }) => !what.startsWith("socket"))
          .map((mark) => `${mark.at.toFixed(0)} ${mark.what}`)
          .join(" ; ")}`,
      );
    // Each kind of mark: the first of its kind in every return, in their order.
    const kinds = [
      ...new Set(trips.flatMap((one) => one.map(({ what }) => what))),
    ].map((what) => {
      const first = trips.flatMap((one) => {
        const found = one.find((mark) => mark.what === what);
        return found ? [found.at] : [];
      });
      const most = Math.max(
        ...trips.map((one) => one.filter((mark) => mark.what === what).length),
      );
      return { what, first, most, middle: median(first) };
    });
    for (const { what, first, most, middle } of [...kinds].sort(
      (a, b) => a.middle - b.middle,
    ))
      console.log(
        `ADE-661 ${browserName} +${String(roundTrip)} ms | ${what}: median ${middle.toFixed(0)}, worst ${Math.max(...first).toFixed(0)}, in ${String(first.length)} returns, at most ${String(most)} in one`,
      );
    // The last of each kind says which reads the last trips are spent on.
    for (const { what } of kinds.filter(
      ({ what }) => !what.startsWith("socket"),
    )) {
      const lasts = trips.flatMap((one) => {
        const found = one.filter((mark) => mark.what === what).at(-1);
        return found ? [found.at] : [];
      });
      console.log(
        `ADE-661 ${browserName} +${String(roundTrip)} ms | last ${what}: median ${median(lasts).toFixed(0)}, worst ${Math.max(...lasts).toFixed(0)}`,
      );
    }
    console.log(
      `ADE-661 ${browserName} +${String(roundTrip)} ms | unanswered in a return: ${String(trips.filter((one) => one.filter(({ what }) => what.startsWith("sent ")).length !== one.filter(({ what }) => what.startsWith("answered ")).length).length)}`,
    );
    expect(all.every((one) => one.length > 0)).toBe(true);
    expect(new Set(hosts)).toEqual(new Set([new URL(relay).host]));
  });
