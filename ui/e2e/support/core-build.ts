// ADE-93: the build a fake desktop bridge reports. The window's own build
// (`desktop_build`) and the build the fake core names in its welcome
// (`core.build`) come from this one value, so the «Ядро adehq осталось от
// другой сборки» banner stays out of every screenshot. `core-build.spec.ts`
// builds its own mismatched pair: testing the banner is its job.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";

/** The one build both sides of a fixture report. */
export const FIXTURE_BUILD = "0.1.0";

/**
 * What a fake bridge needs, plain data so it crosses into the page with the
 * rest of the setup: `desktop` is the answer to `desktop_build`, `build` is
 * the welcome's `core.build`.
 */
export type FixtureBuild = {
  build: string;
  desktop: { own: string; development: boolean; sibling: string | null };
};

/** The fixture's pair; its two sides always agree. */
export function fixtureBuild(): FixtureBuild {
  return {
    build: FIXTURE_BUILD,
    desktop: { own: FIXTURE_BUILD, development: false, sibling: null },
  };
}

const heldPress =
  "89b a question opened during a press checks charges before confirming";
export async function printHeldPress(page: Page, info: TestInfo) {
  if (info.title !== heldPress || info.status === "passed") return;
  const history = await page.evaluate(
    () => (window as Window & { ade1148?: unknown[] }).ade1148,
  );
  const body = JSON.stringify(history ?? []);
  console.log("ADE1148 " + body);
  await info.attach("press-history", { body, contentType: "application/json" });
}

/**
 * Installs a fake desktop bridge in the page before the app loads. The
 * bridge function receives the setup with the fixture's build added; it
 * answers `desktop_build` with `setup.desktop` and puts `setup.build` in the
 * welcome's `core`.
 */
export async function addCoreBridge<Setup extends FixtureBuild>(
  page: Page,
  bridge: (setup: Setup) => void,
  setup: Omit<Setup, keyof FixtureBuild>,
) {
  if (test.info().title === heldPress)
    await page.addInitScript(() => {
      const trace: unknown[] = [];
      (window as Window & { ade1148?: unknown[] }).ade1148 = trace;
      const keys = new WeakMap<Element, number>();
      let counter = 0;
      const mark = (el: Element | null) => {
        if (!el) return null;
        if (!keys.has(el)) keys.set(el, ++counter);
        return [keys.get(el), el.tagName, el.className];
      };
      for (const type of [
        "pointerdown",
        "pointerup",
        "pointercancel",
        "click",
        "focusin",
      ]) {
        window.addEventListener(
          type,
          (event) => {
            const e = event as MouseEvent;
            const target = e.target instanceof Element ? e.target : null;
            const yes = document.querySelector<HTMLButtonElement>(
              ".core-confirm button.danger",
            );
            const box = yes?.getBoundingClientRect();
            trace.push({
              at: performance.now(),
              type,
              trusted: e.isTrusted,
              target: mark(target),
              button: mark(target?.closest("button") ?? null),
              yes: mark(yes),
              disabled: yes?.disabled,
              question: document.querySelector(".core-confirm")?.textContent,
              x: e.clientX,
              y: e.clientY,
              box: box && [box.x, box.y, box.width, box.height],
            });
          },
          true,
        );
      }
    });
  // The page receives the setup as plain data, so the bridge takes it as
  // an object; the fixture's build is added to it here.
  const complete: object = { ...setup, ...fixtureBuild() };
  await page.addInitScript<object>(bridge as (setup: object) => void, complete);
}

const banner = '[data-core="other-build"]';

async function noBuildBanner(page: Page) {
  await expect(
    page.locator(banner),
    "the build banner must stay out of a screenshot",
  ).toHaveCount(0);
}

type ElementShot = Parameters<Locator["screenshot"]>[0];
type PageShot = Parameters<Page["screenshot"]>[0];

/**
 * A screenshot with the check that no build banner is on the page, before and
 * after the capture. Every spec takes its screenshots through this, apart from
 * `core-build.spec.ts`.
 */
export async function shot(target: Page, options?: PageShot): Promise<Buffer>;
export async function shot(
  target: Locator,
  options?: ElementShot,
): Promise<Buffer>;
export async function shot(
  target: Page | Locator,
  options?: PageShot & ElementShot,
): Promise<Buffer>;
export async function shot(
  target: Page | Locator,
  options?: PageShot & ElementShot,
): Promise<Buffer> {
  const page = "page" in target ? target.page() : target;
  await noBuildBanner(page);
  const image = await target.screenshot(options);
  await noBuildBanner(page);
  return image;
}
