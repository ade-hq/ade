// An answer of the fake core that comes while a button is down (ADE-567).
import { expect, type Locator, type Page } from "@playwright/test";

type LateAnswers = {
  hold: (op: string) => void;
  waiting: () => number;
  answer: () => void;
  sent: string[];
};

/**
 * Lets a case keep the requests of one operation from the fake core of
 * `addCoreBridge`. Call it before the bridge is added: it takes the bridge as
 * the page gets it. `first` is held from the page's load.
 */
export async function addLateAnswers(page: Page, first?: string) {
  await page.addInitScript<string | undefined>((name) => {
    type Internals = {
      invoke: (command: string, args: unknown) => Promise<unknown>;
    };
    const decoder = new TextDecoder();
    const sent: string[] = [];
    let held: string | undefined = name;
    let waiting: (() => void)[] = [];
    let internals: Internals | undefined;
    const late: LateAnswers = {
      hold: (op) => {
        held = op;
      },
      waiting: () => waiting.length,
      answer: () => {
        held = undefined;
        const requests = waiting;
        waiting = [];
        for (const send of requests) send();
      },
      sent,
    };
    Object.assign(window, { ADE_LATE_ANSWERS: late });
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      enumerable: true,
      get: () => internals,
      set: (bridge: Internals) => {
        const invoke = bridge.invoke.bind(bridge);
        internals = {
          ...bridge,
          invoke(command, args) {
            if (command !== "core_send") return invoke(command, args);
            const { op } = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as { op?: string };
            if (op) sent.push(op);
            if (!op || op !== held) return invoke(command, args);
            waiting.push(() => void invoke(command, args));
            return Promise.resolve(null);
          },
        };
      },
    });
  }, first);
}

type LateWindow = { ADE_LATE_ANSWERS: LateAnswers };

export const holdAnswers = (page: Page, op: string) =>
  page.evaluate(
    (name) => (window as unknown as LateWindow).ADE_LATE_ANSWERS.hold(name),
    op,
  );

/** The form has asked, and its answer is on the way. */
export const answerIsLate = (page: Page) =>
  expect
    .poll(() =>
      page.evaluate(() =>
        (window as unknown as LateWindow).ADE_LATE_ANSWERS.waiting(),
      ),
    )
    .toBeGreaterThan(0);

export const sentTimes = (page: Page, op: string) =>
  page.evaluate(
    (name) =>
      (window as unknown as LateWindow).ADE_LATE_ANSWERS.sent.filter(
        (each) => each === name,
      ).length,
    op,
  );

/**
 * Presses the button with the mouse, lets the answer come before the release
 * and says where the button stood before it and after it.
 */
export async function pressThroughAnswer(
  page: Page,
  button: Locator,
  whilePressed?: () => Promise<void>,
) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await button.scrollIntoViewIfNeeded();
  await expect(button).toBeEnabled();
  const before = await button.boundingBox();
  if (!before) throw new Error("Nothing to press");
  await page.mouse.move(
    before.x + before.width / 2,
    before.y + before.height / 2,
  );
  await page.mouse.down();
  await page.evaluate(async () => {
    (window as unknown as LateWindow).ADE_LATE_ANSWERS.answer();
    // Whatever the answer draws is on the screen after these frames.
    for (let frame = 0; frame < 10; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });
  const after = await button.boundingBox();
  await whilePressed?.();
  await page.mouse.up();
  return { before, after };
}
