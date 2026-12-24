// ADE-677, a probe, never merged: a full load of the phone's page, from its
// opening to fresh values, on a real core, a real relay and real QUIC streams.
// The site answers with the public site's cache rules. A load gets a new tab;
// "without cache" also gets a new browser profile that knows only the pairing.
// The links add delay alone: bandwidth, TCP's slow start and loss are not here.
import { readFileSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type BrowserContext } from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  relay: string;
  slowRelay: string;
  slowSite: string;
  projectName: string;
  build: string;
  /** The page under test: before the change or after it. */
  probed: "before" | "after";
};
/** Each load has to need exactly these, or the numbers mean something else. */
const connections = fixture.probed === "before" ? 2 : 1;

const loads = 5;

type Mark = { at: number; what: string };
type Asset = { name: string; from: number; to: number; bytes: number };
type Load = { marks: Mark[]; assets: Asset[]; served: [string, number][] };

const median = (values: readonly number[]) =>
  [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)] ??
  Number.NaN;

/** Marks when each part of the page is first there to see. */
function watch() {
  const shared = globalThis as { adeMarks?: Mark[] };
  const left = new Map([
    ["sees the waiting page", ".phone-pairing [role='status']"],
    ["sees the app's frame", "#main.shell"],
    ["sees the project", "#project-title"],
    ["sees the agent", ".single-agent-card .single-agent-row"],
    ["sees the limits", '[data-block="agent-limits"] .ov-agent-limits'],
  ]);
  new MutationObserver(() => {
    for (const [what, selector] of left)
      if (document.querySelector(selector)) {
        left.delete(what);
        (shared.adeMarks ??= []).push({ at: performance.now(), what });
      }
  }).observe(document, { attributes: true, childList: true, subtree: true });
}

/** Live, both values shown, all requests answered and nothing new for 0.5 s. */
function fresh() {
  const marks = (globalThis as { adeMarks?: Mark[] }).adeMarks ?? [];
  const count = (word: string) =>
    marks.filter(({ what }) => what.startsWith(word)).length;
  const asked = marks.filter(({ what }) => /^(sent|answered) /.test(what));
  return (
    ["live", "sees the agent", "sees the limits"].every((name) =>
      marks.some(({ what }) => what === name),
    ) &&
    count("sent ") === count("answered ") &&
    performance.now() - (asked.at(-1)?.at ?? 0) > 500
  );
}

const collect = () => ({
  marks: (globalThis as { adeMarks?: Mark[] }).adeMarks ?? [],
  assets: [
    ...(performance.getEntriesByType(
      "navigation",
    ) as PerformanceResourceTiming[]),
    ...(performance.getEntriesByType(
      "resource",
    ) as PerformanceResourceTiming[]),
  ].map((entry) => ({
    name: new URL(entry.name).pathname,
    from: entry.startTime,
    to: entry.responseEnd,
    bytes: entry.transferSize,
  })),
});

for (const roundTrip of [0, 100, 300])
  test(`loads with ${String(roundTrip)} ms added`, async ({
    playwright,
    request,
    browserName,
  }, info) => {
    test.setTimeout(400_000);
    const site = roundTrip === 0 ? fixture.origin : fixture.slowSite;
    const relay = roundTrip === 0 ? fixture.relay : fixture.slowRelay;
    const profiles: string[] = [];
    const browser = async (saved?: Record<string, string>) => {
      const profile = await mkdtemp(join(tmpdir(), "ade-677-"));
      profiles.push(profile);
      const context = await playwright[browserName].launchPersistentContext(
        profile,
        {
          locale: "ru-RU",
          colorScheme: "dark",
          viewport: { width: 390, height: 844 },
        },
      );
      await context.addInitScript(watch);
      if (saved)
        await context.addInitScript(
          ({ origin, values }) => {
            if (location.origin !== origin) return;
            for (const [key, value] of Object.entries(values))
              localStorage.setItem(key, value);
          },
          { origin: new URL(site).origin, values: saved },
        );
      return context;
    };
    /** Sets the delay and ends the site's connections, as a long pause does. */
    const settle = async () => {
      const set = await request.post(
        `/_phone-e2e/network?ms=${String(roundTrip)}`,
      );
      expect(set.status()).toBe(204);
      await request.get("/_phone-e2e/served");
    };
    const load = async (
      context: BrowserContext,
      address: string,
    ): Promise<Load> => {
      await settle();
      const tab = await context.newPage();
      await tab.goto(address, { waitUntil: "commit" });
      try {
        await tab.waitForFunction(fresh, undefined, {
          polling: 50,
          timeout: 45_000,
        });
      } catch (problem) {
        console.log(
          `ADE-677 not fresh: ${JSON.stringify(await tab.evaluate(collect))}`,
        );
        throw problem;
      }
      const seen = await tab.evaluate(collect);
      const served = (await (
        await request.get("/_phone-e2e/served")
      ).json()) as [string, number][];
      await tab.close();
      return { ...seen, served };
    };

    const report = (kind: string, all: Load[]) => {
      const head = `ADE-677 ${fixture.probed} ${browserName} +${String(roundTrip)} ms ${kind}`;
      const nth = (one: Load, what: string, at = 0) =>
        one.marks.filter((mark) => mark.what === what)[at]?.at ?? Number.NaN;
      const answered = (one: Load) =>
        one.marks.filter(({ what }) => what.startsWith("answered "));
      // The app's files and the connection code load beside each other after
      // the change, so the later one of the two ends that part.
      const files = (one: Load) =>
        Math.max(nth(one, "wasm ready"), nth(one, "app files here"));
      const steps: [string, (one: Load) => number][] = [
        ["page and its files: page runs", (one) => nth(one, "page runs")],
        ["connection code: wasm ready", (one) => nth(one, "wasm ready")],
        ...(connections === 2
          ? ([
              [
                "first connection: build known",
                (one) => nth(one, "answered hello"),
              ],
            ] as [string, (one: Load) => number][])
          : []),
        ["app's files: here", files],
        ["app starts: its dial", (one) => nth(one, "dialled", connections - 1)],
        [
          "the app's connection: welcome",
          (one) => nth(one, "answered hello", connections - 1),
        ],
        ["first answers: live", (one) => nth(one, "live")],
        [
          "agent and limits on the page",
          (one) =>
            Math.max(nth(one, "sees the agent"), nth(one, "sees the limits")),
        ],
        [
          "last answer",
          (one) => Math.max(...answered(one).map(({ at }) => at)),
        ],
      ];
      const print = (name: string, values: number[], step?: number[]) =>
        console.log(
          `${head} | ${name}: at ${median(values).toFixed(0)}${step ? `, step ${median(step).toFixed(0)}` : ""} | ${values.map((value) => value.toFixed(0)).join(" ")}`,
        );
      let before: ((one: Load) => number) | undefined;
      for (const [name, at] of steps) {
        const since = before;
        print(
          name,
          all.map(at),
          all.map((one) => at(one) - (since?.(one) ?? 0)),
        );
        before = at;
      }
      for (const what of [
        "app files asked",
        "app files here",
        "sees the waiting page",
        "sees the app's frame",
        "sees the project",
        "sees the agent",
        "sees the limits",
      ])
        print(
          what,
          all.map((one) => nth(one, what)),
        );
      const short = (name: string) =>
        name.replace(`/ui/${encodeURIComponent(fixture.build)}/`, "/ui/…/");
      const asked = new Map<string, number>();
      for (const [name, status] of all.flatMap((one) => one.served)) {
        const key = `${short(encodeURI(name).replaceAll("+", "%2B"))} ${String(status)}`;
        asked.set(key, (asked.get(key) ?? 0) + 1);
      }
      console.log(
        `${head} | asked of the site in ${String(all.length)} loads: ${[...asked].map(([key, times]) => `${key} x${String(times)}`).join(", ")}`,
      );
      for (const { name, from, to, bytes } of all[2]?.assets ?? [])
        console.log(
          `${head} | file ${short(name)}: ${from.toFixed(0)} to ${to.toFixed(0)}, ${String(bytes)} bytes`,
        );
      console.log(
        `${head} | marks of the third load: ${(all[2]?.marks ?? []).map(({ at, what }) => `${at.toFixed(0)} ${what}`).join(" ; ")}`,
      );
    };

    try {
      const kept = await browser();
      await settle();
      const offer = await request.post("/_phone-e2e/offer");
      expect(offer.ok()).toBe(true);
      const link = new URL(((await offer.json()) as { link: string }).link);
      const fields = new URLSearchParams(link.hash.slice(1));
      fields.set("r", new URL(relay).origin);
      const pairing = new URL("/", site);
      pairing.hash = fields.toString();
      const page = await kept.newPage();
      await page.goto(pairing.href);
      await page
        .locator("#projects .project-item")
        .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
        .click({ timeout: 45_000 });
      await expect(
        page.locator(".single-agent-card .single-agent-row").first(),
      ).toBeVisible({ timeout: 20_000 });
      const address = page.url();
      expect(new URL(address).searchParams.has("project")).toBe(true);
      const saved = await page.evaluate(() =>
        Object.fromEntries(Object.entries(localStorage)),
      );
      await page.close();

      // Twice first: the files get into the cache, then the compiled code.
      await load(kept, address);
      await load(kept, address);
      const cached: Load[] = [];
      for (let time = 0; time < loads; time += 1)
        cached.push(await load(kept, address));
      report("with cache", cached);

      if (roundTrip === 300 && browserName === "chromium") {
        // Not measured: what a person sees before the core has answered.
        await settle();
        const tab = await kept.newPage();
        await tab.goto(address, { waitUntil: "commit" });
        await tab.locator(".phone-pairing [role='status']").waitFor();
        await tab.screenshot({ path: info.outputPath("1-waiting.png") });
        await tab.locator("#main.shell").waitFor();
        await tab.screenshot({ path: info.outputPath("2-app-frame.png") });
        await tab.close();
      }
      await kept.close();

      const empty: Load[] = [];
      for (let time = 0; time < loads; time += 1) {
        const context = await browser(saved);
        empty.push(await load(context, address));
        await context.close();
      }
      report("without cache", empty);
      for (const one of [...cached, ...empty])
        expect(
          one.marks.filter(({ what }) => what === "answered hello"),
        ).toHaveLength(connections);
    } finally {
      for (const profile of profiles)
        await rm(profile, { recursive: true, force: true });
    }
  });
