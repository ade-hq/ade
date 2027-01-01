import { test } from "@playwright/test";

// Loaded only by the disposable workflow. Keep the real scroll and the test's
// timing. Sample painted frames and capture the synchronous scroll boundary.
function observeOpening() {
  const name = (element: Element) =>
    element.localName +
    [...element.classList].map((part) => "." + part).join("");
  const box = (element: Element | null) => {
    if (!element) return null;
    const { x, y, width, height } = element.getBoundingClientRect();
    return [x, y, width, height];
  };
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
      header: box(document.querySelector(".role-tab-header")),
      fact: box(document.querySelector(".role-tab-account")),
      fonts: document.fonts.status,
      rows: Array.from(
        document.querySelectorAll(
          ".role-tab-who, .role-tab-title, .role-tab-facts, .role-tab-facts > div, .role-tab-metadata > *, .role-tab-who > *",
        ),
        (row) => [name(row), box(row), row.textContent],
      ),
    });
    if (state === previous && !target && event !== "scroll") return;
    previous = state;
    console.log(
      "opening " +
        JSON.stringify({
          ms,
          event,
          target: target && name(target),
          options,
          state: JSON.parse(state),
        }),
    );
  }

  const original = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function (options) {
    sample("before", this, options);
    original.call(this, options);
    sample("after", this, options);
  };
  window.addEventListener("scroll", () => sample("scroll"), true);
  const frame = () => {
    sample("frame");
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
}

test.beforeEach(async ({ page }, info) => {
  const label = `${info.repeatEachIndex} ${info.parallelIndex} ${info.title.slice(-6)}`;
  let releaseFont!: () => void;
  const opening = new Promise<void>((resolve) => (releaseFont = resolve));
  await page.route("**/fonts/inter-*.woff2", async (route) => {
    await opening;
    await route.continue();
  });
  page.on("console", (message) => {
    if (message.text().includes('"event":"after","target":"div.stopped-role"'))
      releaseFont();
    if (message.type() === "log" && message.text().startsWith("opening ")) {
      console.log(`ADE1253 ${label} ${message.text().slice(8)}`);
    }
  });
  await page.addInitScript(observeOpening);
});
