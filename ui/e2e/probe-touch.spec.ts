// ADE-770, step 1: a measurement, never merged. A finger is held on a button while the page does
// something, and every event of the browser is written down with its target. Nothing is asserted
// beyond the setup: the answers are the PROBE lines of the job log.
import { appendFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";

test.use({
  viewport: { width: 390, height: 844 },
  hasTouch: true,
  isMobile: true,
});

type Probe = Window & { log: string[]; zero: number };

interface Fingers {
  down(id: number, x: number, y: number): Promise<void>;
  move(id: number, x: number, y: number): Promise<void>;
  up(id: number): Promise<void>;
}

/** The server side of a page of this process: the public client cannot hold a finger in WebKit. */
type Internal = {
  _connection: {
    toImpl(owner: unknown): {
      delegate: {
        _pageProxySession: {
          send(method: string, params: object): Promise<unknown>;
        };
      };
    };
  };
};

async function fingers(page: Page, engine: string): Promise<Fingers> {
  const held = new Map<number, { id: number; x: number; y: number }>();
  const at = (id: number, x: number, y: number) => ({
    id,
    x: Math.round(x),
    y: Math.round(y),
  });
  if (engine === "chromium") {
    const session = await page.context().newCDPSession(page);
    const send = async (type: "touchStart" | "touchMove" | "touchEnd") => {
      await session.send("Input.dispatchTouchEvent", {
        type,
        touchPoints: type === "touchEnd" ? [] : [...held.values()],
      });
    };
    return {
      async down(id, x, y) {
        const first = held.size === 0;
        held.set(id, at(id, x, y));
        await send(first ? "touchStart" : "touchMove");
      },
      async move(id, x, y) {
        held.set(id, at(id, x, y));
        await send("touchMove");
      },
      async up(id) {
        held.delete(id);
        await send(held.size ? "touchMove" : "touchEnd");
      },
    };
  }
  // Playwright's own WebKit has this command; its client only ever calls the tap.
  const own = (page as unknown as Internal)._connection.toImpl(page);
  const send = async (type: string, point: object) => {
    await own.delegate._pageProxySession.send("Input.dispatchTouchEvent", {
      type,
      touchPoints: [point],
    });
  };
  return {
    async down(id, x, y) {
      held.set(id, at(id, x, y));
      await send("touchStart", at(id, x, y));
    },
    async move(id, x, y) {
      held.set(id, at(id, x, y));
      await send("touchMove", at(id, x, y));
    },
    async up(id) {
      const point = held.get(id)!;
      held.delete(id);
      await send("touchEnd", point);
    },
  };
}

const style =
  "<style>#stand button { display: block; inline-size: 240px; block-size: 48px; margin: 0 0 32px }" +
  " #box { overflow: auto; block-size: 320px }</style>";
const go = '<button id="go" type="button">Запустить</button>';
const stop = '<button id="other" type="button">Остановить</button>';
const remove = '<button id="other" type="button">Убрать</button>';
const tail = '<div style="block-size: 900px"></div>';

async function stand(page: Page, html: string) {
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeAttached();
  await page.evaluate((html) => {
    const own = window as unknown as Probe;
    own.log = [];
    own.zero = performance.now();
    const sheet = document.createElement("section");
    sheet.id = "stand";
    sheet.style.cssText =
      "position: fixed; inset: 0; z-index: 9999; padding: 100px 40px; background: white; color: black";
    sheet.innerHTML = html;
    document.body.append(sheet);
    const say = (words: string) =>
      own.log.push(`${words} +${Math.round(performance.now() - own.zero)}`);
    const named = (target: EventTarget | null) =>
      target instanceof Element
        ? (target.closest("[id]")?.id ?? target.tagName)
        : "window";
    for (const type of [
      "touchstart",
      "touchend",
      "touchcancel",
      "pointerdown",
      "pointerup",
      "pointercancel",
      "mousedown",
      "mouseup",
      "click",
      "contextmenu",
      "scroll",
    ])
      window.addEventListener(
        type,
        (event) => {
          const of =
            event instanceof PointerEvent && event.pointerType
              ? `/${event.pointerType}#${event.pointerId}${event.isPrimary ? "" : " second"}`
              : "";
          const where =
            type === "click" && event instanceof MouseEvent
              ? ` (${Math.round(event.clientX)},${Math.round(event.clientY)} detail ${event.detail})`
              : "";
          say(`${type}:${named(event.target)}${of}${where}`);
          // Whether a task of the page runs between the release and the click.
          if (type === "pointerup") setTimeout(() => say("next task"));
        },
        true,
      );
  }, html);
}

/** The page's own movement: 80 px of room above everything. */
const grow = (page: Page) =>
  page.evaluate(async () => {
    document.getElementById("room")!.style.blockSize = "80px";
    for (let frame = 0; frame < 2; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });

const scroll = (page: Page) =>
  page.evaluate(async () => {
    document.getElementById("box")!.scrollTop += 80;
    for (let frame = 0; frame < 2; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });

const replace = (page: Page, html: string) =>
  page.evaluate(async (html) => {
    document.getElementById("go")!.outerHTML = html;
    for (let frame = 0; frame < 2; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  }, html);

interface Scene {
  name: string;
  html: string;
  /** Run while the finger rests on `#go`. */
  meanwhile?: (
    page: Page,
    finger: Fingers,
    from: { x: number; y: number },
  ) => Promise<unknown>;
  /** How long the finger rests after that. */
  rest?: number;
}

const plain = `${style}<div id="room"></div>${go}`;
const under = (other: string) => `${style}<div id="room"></div>${other}${go}`;
const box = (inside: string) => `${style}<div id="box">${inside}${tail}</div>`;

const scenes: Scene[] = [
  { name: "still page", html: plain },
  { name: "moved, nothing under the finger", html: plain, meanwhile: grow },
  { name: "moved, Stop under the finger", html: under(stop), meanwhile: grow },
  {
    name: "moved, Remove under the finger",
    html: under(remove),
    meanwhile: grow,
  },
  { name: "scrolled, nothing under", html: box(go), meanwhile: scroll },
  {
    name: "scrolled, Remove under",
    html: box(go + remove),
    meanwhile: scroll,
  },
  {
    name: "replaced by the same button",
    html: plain,
    meanwhile: (page) =>
      replace(page, '<button id="new" type="button">Запустить</button>'),
  },
  {
    name: "replaced by Stop",
    html: plain,
    meanwhile: (page) => replace(page, stop),
  },
  { name: "long press", html: plain, rest: 900 },
  {
    name: "finger drifts 10 px, still page",
    html: plain,
    meanwhile: (_page, finger, { x, y }) => finger.move(1, x + 10, y),
  },
  {
    name: "finger scrolls",
    html: box(go),
    meanwhile: async (page, finger, { x, y }) => {
      for (let step = 1; step <= 6; step++) {
        await finger.move(1, x, y - step * 15);
        await page.waitForTimeout(16);
      }
    },
  },
  {
    name: "second finger on nothing",
    html: plain,
    meanwhile: async (page, finger) => {
      await finger.down(2, 300, 600);
      await page.waitForTimeout(60);
      await finger.up(2);
    },
  },
  {
    name: "second finger on Remove",
    html: `${style}<div id="room"></div>${go}${remove}`,
    meanwhile: async (page, finger, { x, y }) => {
      await finger.down(2, x, y + 80);
      await page.waitForTimeout(60);
      await finger.up(2);
    },
  },
];

const out = fileURLToPath(new URL("../../artifacts/", import.meta.url));

function tell(engine: string, name: string, result: object) {
  const line = JSON.stringify({ engine, name, ...result });
  console.log(`PROBE ${line}`);
  mkdirSync(out, { recursive: true });
  appendFileSync(`${out}probe-ade-770-${engine}.jsonl`, `${line}\n`);
}

for (const { name, html, meanwhile, rest } of scenes)
  test(`probe: ${name}`, async ({ page, browserName }) => {
    await stand(page, html);
    const bounds = (await page.locator("#go").boundingBox())!;
    const from = {
      x: bounds.x + bounds.width / 2,
      y: bounds.y + bounds.height / 2,
    };
    const finger = await fingers(page, browserName);
    await page.evaluate(
      () => ((window as unknown as Probe).zero = performance.now()),
    );
    await finger.down(1, from.x, from.y);
    await page.waitForTimeout(80);
    await meanwhile?.(page, finger, from);
    await page.waitForTimeout(rest ?? 40);
    const there = await page.evaluate(
      ({ x, y }) => document.elementFromPoint(x, y)?.closest("[id]")?.id,
      from,
    );
    await finger.up(1);
    await page.waitForTimeout(700);
    tell(browserName, name, {
      underFingerAtRelease: there,
      events: await page.evaluate(() => (window as unknown as Probe).log),
    });
  });

// What Playwright's own tap sends, to set beside the held finger.
test("probe: Playwright's tap on a still page", async ({
  page,
  browserName,
}) => {
  await stand(page, plain);
  await page.locator("#go").tap();
  await page.waitForTimeout(700);
  tell(browserName, "Playwright tap", {
    events: await page.evaluate(() => (window as unknown as Probe).log),
  });
});
