import { test } from "@playwright/test";

declare global {
  interface Window {
    openingSamples?: string[];
  }
}

// Buffer the samples until the verdict. The opening scroll must run before
// any background sampling forces a layout of the provisional card.
function observeOpening() {
  const name = (element: Element) =>
    element.localName +
    [...element.classList].map((part) => "." + part).join("");
  const box = (element: Element | null) => {
    if (!element) return null;
    const { x, y, width, height } = element.getBoundingClientRect();
    return [x, y, width, height];
  };
  const above = (card: Element) => {
    const blocks = [];
    for (let child = card; child.parentElement; child = child.parentElement) {
      for (const sibling of child.parentElement.children) {
        if (sibling === child) break;
        if (!sibling.getClientRects().length) continue;
        blocks.push([
          name(sibling),
          box(sibling),
          sibling.textContent?.trim().slice(0, 60),
        ]);
        for (const row of sibling.querySelectorAll(
          ".role-tab-header, .role-tab-header > *, .role-tab-who, .role-tab-metadata, .role-tab-facts, .role-tab-facts > *, .role-tab-notice, .account-plan-status, .account-plan-status > *, .role-views, .terminals-bar",
        )) {
          if (!row.getClientRects().length) continue;
          blocks.push([
            name(row),
            box(row),
            row.textContent?.trim().slice(0, 60),
          ]);
        }
      }
    }
    return blocks;
  };

  const samples: string[] = [];
  window.openingSamples = samples;
  let previous = "";
  function sample(event: string, target?: Element, options?: unknown) {
    const ms = performance.now();
    const card = document.querySelector(".stopped-role");
    if (!card) return;
    const body = document.querySelector(".pane .project-body");
    const pane = body?.closest(".pane");
    const scroller =
      [body, pane].find(
        (element) => element && getComputedStyle(element).overflowY === "auto",
      ) ?? document.scrollingElement;
    const start = card.querySelector(".role-tab-action > button");
    const line = card.querySelector("[data-launch-account]");
    const view = window.visualViewport;
    const state = JSON.stringify({
      viewport: [innerWidth, innerHeight, scrollX, scrollY],
      visual: view && [
        view.offsetLeft,
        view.offsetTop,
        view.width,
        view.height,
      ],
      scroller: scroller && {
        name: name(scroller),
        box: box(scroller),
        scrollTop: scroller.scrollTop,
        scrollHeight: scroller.scrollHeight,
        clientHeight: scroller.clientHeight,
        padding: getComputedStyle(scroller).scrollPaddingBlock,
      },
      card: box(card),
      margin: getComputedStyle(card).scrollMarginBlockEnd,
      start: box(start),
      startMargin: start && getComputedStyle(start).scrollMarginBlockEnd,
      notes: box(card.querySelector(".stopped-role-notes")),
      cost: box(card.querySelector(".role-launch-cost")),
      account: box(line),
      accountState: line?.getAttribute("data-launch-account"),
      above: above(card),
    });
    if (state === previous && !target && event !== "scroll") return;
    previous = state;
    samples.push(
      JSON.stringify({
        ms,
        event,
        target: target && name(target),
        options,
        state: JSON.parse(state),
      }),
    );
  }

  let observing = false;
  const frame = () => {
    sample("frame");
    requestAnimationFrame(frame);
  };
  const original = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function (options) {
    if (!observing && !this.closest(".stopped-role")) {
      return original.call(this, options);
    }
    sample("before", this, options);
    original.call(this, options);
    sample("after", this, options);
    if (!observing) {
      observing = true;
      window.addEventListener("scroll", () => sample("scroll"), true);
      requestAnimationFrame(frame);
    }
  };
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript(observeOpening);
});

test.afterEach(async ({ page }, info) => {
  const label = `${info.repeatEachIndex} ${info.parallelIndex} ${info.title.slice(-6)}`;
  const samples = await page.evaluate(() => window.openingSamples ?? []);
  for (const sample of samples) console.log(`ADE1253 ${label} ${sample}`);
  console.log(
    `ADE1253 verdict ${label} ${info.status} ${samples.length} samples`,
  );
});
