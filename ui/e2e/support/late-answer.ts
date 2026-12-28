// An answer of the fake core that comes while a button is down (ADE-567).
import { expect, type Locator, type Page } from "@playwright/test";
import type { Args } from "../../src/ipc/wire";

type ResolutionRequest = Pick<
  Args<"account.resolve">,
  "client" | "account_id" | "project_id" | "role_id"
>;

type LateAnswers = {
  hold: (op: string) => void;
  waiting: () => number;
  answer: () => void;
  answerNext: () => void;
  sent: string[];
  received: string[];
  resolutions: ResolutionRequest[];
  resumePreviews: string[];
  results: Record<string, object>;
  /** Operations that the core refuses; without it, none. */
  refused?: string[];
  publish: (frame: object) => void;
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
      transformCallback: (
        callback: (message: unknown) => void,
        once?: boolean,
      ) => number;
    };
    const encoder = new TextEncoder();
    const decoder = new TextDecoder();
    const sent: string[] = [];
    const received: string[] = [];
    const asked = new Map<number, string>();
    const results: Record<string, object> = {};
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
      answerNext: () => {
        const send = waiting.shift();
        if (!send) throw new Error("No request is held");
        send();
      },
      sent,
      received,
      resolutions: [],
      resumePreviews: [],
      results,
      publish: () => {
        throw new Error("The core has not answered yet");
      },
    };
    Object.assign(window, { ADE_LATE_ANSWERS: late });
    // The page counts the core's messages, so one more takes its place in line.
    const relay = (callback: (message: unknown) => void) => {
      let index = 0;
      const write = (frame: object) => {
        const body = encoder.encode(JSON.stringify(frame));
        const message = new Uint8Array(body.length + 1);
        message.set(body, 1);
        callback({ index: index++, message });
      };
      return (raw: unknown) => {
        const message = (raw as { message?: unknown } | null)?.message;
        if (!(message instanceof Uint8Array)) {
          callback(raw);
          return;
        }
        late.publish = write;
        const frame =
          message[0] === 0
            ? (JSON.parse(decoder.decode(message.subarray(1))) as {
                t: string;
                id: number;
              })
            : undefined;
        const op = frame?.t === "res" ? asked.get(frame.id) : undefined;
        if (op) received.push(op);
        if (frame && op && late.refused?.includes(op))
          write({
            ...frame,
            ok: false,
            result: undefined,
            error: {
              code: "internal",
              message: "the read failed",
              retryable: false,
              admitted: false,
              details: {},
            },
          });
        else if (frame && op && results[op])
          write({ ...frame, ok: true, result: results[op] });
        else callback({ index: index++, message });
      };
    };
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      enumerable: true,
      get: () => internals,
      set: (bridge: Internals) => {
        const invoke = bridge.invoke.bind(bridge);
        internals = {
          ...bridge,
          transformCallback: (callback, once) =>
            bridge.transformCallback(relay(callback), once),
          invoke(command, args) {
            if (command !== "core_send") return invoke(command, args);
            const {
              op,
              id,
              args: request,
            } = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              op?: string;
              id: number;
              args?: ResolutionRequest & { session?: string };
            };
            if (
              op === "account.plan.preview" &&
              request?.session === "resume" &&
              request.role_id
            )
              late.resumePreviews.push(request.role_id);
            if (op === "account.resolve" && request)
              late.resolutions.push({
                client: request.client,
                account_id: request.account_id,
                project_id: request.project_id,
                role_id: request.role_id,
              });
            if (op) {
              sent.push(op);
              asked.set(id, op);
            }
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

/** What the core says to `op` from now on, in place of the fixture's own words. */
export const answerWith = (page: Page, op: string, result: object) =>
  page.evaluate(
    ({ op, result }) => {
      (window as unknown as LateWindow).ADE_LATE_ANSWERS.results[op] = result;
    },
    { op, result },
  );

/** The core refuses `ops` from the page's load. Call it after `addLateAnswers`. */
export const refuseFromLoad = (page: Page, ops: string[]) =>
  page.addInitScript((names) => {
    (window as unknown as LateWindow).ADE_LATE_ANSWERS.refused = names;
  }, ops);

/** The core answers `op` again. */
export const refuseNoMore = (page: Page, op: string) =>
  page.evaluate((name) => {
    const late = (window as unknown as LateWindow).ADE_LATE_ANSWERS;
    late.refused = late.refused?.filter((refused) => refused !== name);
  }, op);

/** An event of the core; `ev` is higher than any before it. */
export const publishEvent = (
  page: Page,
  name: string,
  ev: number,
  data: object,
) =>
  page.evaluate(
    (frame) =>
      (window as unknown as LateWindow).ADE_LATE_ANSWERS.publish(frame),
    { t: "evt", sub: 1, ev, name, data },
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

/** The held answers come, and later ones are not held. */
export const releaseAnswers = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as LateWindow).ADE_LATE_ANSWERS.answer(),
  );

/** Answers the oldest held request and keeps the others held. */
export const releaseNextAnswer = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as LateWindow).ADE_LATE_ANSWERS.answerNext(),
  );

export const receivedTimes = (page: Page, op: string) =>
  page.evaluate(
    (name) =>
      (window as unknown as LateWindow).ADE_LATE_ANSWERS.received.filter(
        (each) => each === name,
      ).length,
    op,
  );

export const resolutionRequests = (page: Page) =>
  page.evaluate(
    () => (window as unknown as LateWindow).ADE_LATE_ANSWERS.resolutions,
  );

export const resumePreviewTimes = (page: Page, roleId: string) =>
  page.evaluate(
    (id) =>
      (window as unknown as LateWindow).ADE_LATE_ANSWERS.resumePreviews.filter(
        (role) => role === id,
      ).length,
    roleId,
  );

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
 * and says how far the button went meanwhile. The button stands at the bottom
 * of the window: a line that comes above the window moves nothing in it.
 */
export async function pressThroughAnswer(
  page: Page,
  button: Locator,
  whilePressed: () => Promise<void>,
) {
  // A pressed button is drawn smaller around the same middle.
  const middle = async () => {
    const box = await button.boundingBox();
    if (!box) throw new Error("Nothing to press");
    return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  };
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await button.evaluate((element) =>
    element.scrollIntoView({ block: "end", behavior: "instant" }),
  );
  await expect(button).toBeEnabled();
  const before = await middle();
  await page.mouse.move(before.x, before.y);
  await page.mouse.down();
  await page.evaluate(async () => {
    (window as unknown as LateWindow).ADE_LATE_ANSWERS.answer();
    // Whatever the answer draws is on the screen after these frames.
    for (let frame = 0; frame < 10; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });
  const after = await middle();
  await whilePressed();
  await page.mouse.up();
  return Math.hypot(after.x - before.x, after.y - before.y);
}
