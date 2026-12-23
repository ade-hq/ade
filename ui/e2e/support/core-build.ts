// ADE-93: the build a fake desktop bridge reports. The window's own build
// (`desktop_build`) and the build the fake core names in its welcome
// (`core.build`) come from this one value, so the «Ядро adehq осталось от
// другой сборки» banner stays out of every screenshot. `core-build.spec.ts`
// builds its own mismatched pair: testing the banner is its job.
import { writeFile } from "node:fs/promises";
import { expect, type Locator, type Page } from "@playwright/test";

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
  if (options?.path) await measureBoxes(page, options.path);
  return image;
}

/** Probe only: the size and the place of every native box and radio on the page. */
async function measureBoxes(page: Page, path: string) {
  const boxes = await page.evaluate(() => {
    const round = (value: number) => Math.round(value * 10) / 10;
    return [
      ...document.querySelectorAll<HTMLInputElement>(
        'input[type="checkbox"]:not([role="switch"]), input[type="radio"]:not([role="switch"])',
      ),
    ]
      .filter((input) => input.getClientRects().length > 0)
      .map((input) => {
        const box = input.getBoundingClientRect();
        const label = input.closest("label") ?? input.parentElement!;
        const around = label.getBoundingClientRect();
        const walker = document.createTreeWalker(label, NodeFilter.SHOW_TEXT);
        let line: DOMRect | undefined;
        while (!line && walker.nextNode()) {
          if (!walker.currentNode.textContent?.trim()) continue;
          const range = document.createRange();
          range.selectNodeContents(walker.currentNode);
          line = [...range.getClientRects()].find((rect) => rect.width > 0);
        }
        const chain: string[] = [];
        for (
          let node: Element | null = input.parentElement;
          node && chain.length < 6;
          node = node.parentElement
        )
          chain.push(
            `${node.localName}${[...node.classList].map((name) => `.${name}`).join("")}`,
          );
        return {
          type: input.type,
          text: label.textContent?.trim().slice(0, 60) ?? "",
          chain,
          checked: input.checked,
          disabled: input.matches(":disabled"),
          size: [round(box.width), round(box.height)],
          label: [round(around.width), round(around.height)],
          left: round(box.left - around.left),
          top: round(box.top - around.top),
          gap: line ? round(line.left - box.right) : null,
          middle: line
            ? round(box.top + box.height / 2 - line.top - line.height / 2)
            : null,
        };
      });
  });
  if (boxes.length)
    await writeFile(`${path}.boxes.json`, JSON.stringify(boxes));
}
