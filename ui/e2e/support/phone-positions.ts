import type { Page } from "@playwright/test";

type Trace = Window & { dumpPhone: () => unknown[] };
export async function tracePhone(page: Page) {
  await page.evaluate(() => {
    const entries: unknown[] = [];
    const sample = (why: string, source?: string, caller?: string) => {
      const boxes = Array.from(
        document.querySelectorAll(
          ".terminal-head,.terminal-tabs-row,.role-tab-header,.role-tab-row,.role-tab-facts,.role-tab-notice,.role-tab-actions,.local-warning,.terminal-toolbar,.terminal-panel,.terminal-display,.terminal-screen,.terminal-keys,.terminal-answer,.terminal-answer-line,.terminal-status,.terminal-warning,.terminal-tools",
        ),
      ).map((element) => {
        const { top, height } = element.getBoundingClientRect();
        return [element.className, top, height];
      });
      const vv = window.visualViewport;
      entries.push({
        at: performance.now(),
        why,
        source,
        caller,
        y: window.scrollY,
        page: document.documentElement.scrollHeight,
        inner: window.innerHeight,
        visual: vv && [vv.offsetTop, vv.pageTop, vv.height, vv.width, vv.scale],
        boxes,
      });
    };
    for (const [target, name] of [
      [window, "scrollTo"],
      [window, "scrollBy"],
      [Element.prototype, "scrollIntoView"],
      [Element.prototype, "scrollTo"],
      [Element.prototype, "scrollBy"],
      [HTMLElement.prototype, "focus"],
    ] as const) {
      const original: unknown = Reflect.get(target, name);
      if (typeof original !== "function") continue;
      Reflect.set(
        target,
        name,
        new Proxy(original, {
          apply(fn, receiver, args) {
            const from =
              receiver instanceof Element
                ? receiver.tagName + "." + receiver.className
                : "window";
            sample(name, from, new Error().stack);
            return Reflect.apply(fn, receiver, args);
          },
        }),
      );
    }
    let id = 0;
    const frame = () => {
      sample("frame");
      id = requestAnimationFrame(frame);
    };
    frame();
    (window as unknown as Trace).dumpPhone = () => {
      cancelAnimationFrame(id);
      sample("after");
      return entries;
    };
  });
}
export async function dumpPhone(page: Page, label: string) {
  const frames = await page.evaluate(() =>
    (window as unknown as Trace).dumpPhone(),
  );
  for (const entry of frames)
    console.log("ADE-1186-" + label, JSON.stringify(entry));
}
