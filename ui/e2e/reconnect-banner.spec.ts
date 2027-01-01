// ADE-1238: after a restart of the core the window went on saying «Ядро adehq
// остановлено» while the new core answered everybody else. What the window
// says about its connection waits for no read of the page: here the new core
// leaves `account.project.get`, which the header of a role's tab asks, without
// an answer, and the banner goes all the same. Only the order of events is
// checked, no time. The core is the bridge of `control-core.ts`: no real core,
// client or account.
import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  epoch,
  teamId,
  workerTerminal,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  holdAnswers,
  receivedTimes,
  releaseAnswers,
  sentTimes,
} from "./support/late-answer";

/** The read the new core leaves without an answer. */
const read = "account.project.get";

/** The cores that come after the first one: each restart finds the next. */
const later = [
  "01a254bc-f780-7000-8000-5eed000012a1",
  "01a254bc-f780-7000-8000-5eed000012a2",
];

const text = {
  live: "Ядро: работает",
  away: "Ядро: недоступно",
  tabs: "Разделы проекта",
  terminals: "Терминалы",
  other: "Обзор",
} as const;

type Restart = {
  /** The core says that it stops, and no other answers yet. */
  stop: () => void;
  /** Another core takes the window's next connection. */
  start: () => void;
};

/**
 * Around the fake core's bridge: a restart of the core as the window sees it.
 * The core says goodbye as one that stops, the window's next `core_open` waits
 * until `start()`, and the core that answers then has another `instance_id`.
 * The fake core knows one name only, so the text frames carry the new name to
 * the page and the first one back. Goes after the fake core's own bridge.
 */
function restartable(names: { first: string; later: string[] }) {
  type Message = { index: number; message: unknown };
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(callback: (message: unknown) => void): number;
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke, transformCallback } = bridge;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const goodbyes = new Map<number, () => void>();
  let goodbye: (() => void) | undefined;
  let name = names.first;
  let restarts = 0;
  let started: Promise<void> | undefined;
  let start = () => {};
  /** A text frame that names the core `to` where it named `from`. */
  const renamed = (body: Uint8Array, from: string, to: string) => {
    if (from === to || body[0] !== 0) return body;
    const frame = encoder.encode(
      decoder.decode(body.subarray(1)).replaceAll(from, to),
    );
    const message = new Uint8Array(frame.length + 1);
    message.set(frame, 1);
    return message;
  };
  bridge.transformCallback = (callback) => {
    let next = 0;
    const id = transformCallback((raw) => {
      const { index, message } = raw as Message;
      next = index + 1;
      callback(
        message instanceof Uint8Array
          ? { index, message: renamed(message, names.first, name) }
          : raw,
      );
    });
    goodbyes.set(id, () => {
      const said = encoder.encode(
        JSON.stringify({
          t: "bye",
          code: "shutting_down",
          message: "The core is stopping",
          reconnect_after_ms: null,
        }),
      );
      callback({ index: next, message: new Uint8Array([0, ...said]) });
    });
    return id;
  };
  bridge.invoke = async (command, args) => {
    if (command === "core_open") {
      await started;
      goodbye = goodbyes.get((args as { channel: { id: number } }).channel.id);
    }
    return invoke(
      command,
      command === "core_send" && args instanceof Uint8Array
        ? renamed(args, name, names.first)
        : args,
    );
  };
  const restart: Restart = {
    stop: () => {
      const next = names.later[restarts++];
      if (!next) throw new Error("No core is left to start");
      name = next;
      started = new Promise((resolve) => {
        start = resolve;
      });
      goodbye?.();
    },
    start: () => start(),
  };
  Object.assign(window, { ADE_RESTART: restart });
}

const core = (page: Page, step: keyof Restart) =>
  page.evaluate(
    (name) =>
      (window as unknown as { ADE_RESTART: Restart }).ADE_RESTART[name](),
    step,
  );

// The window of the desktop, where it was seen.
test.use({ viewport: { width: 1440, height: 900 } });

test(
  "the banner of a stopped core goes once the new core is live, whatever read waits",
  {
    annotation: {
      type: "why-engines",
      description:
        "The task asks for both engines. The banner stood in the desktop window, which is WebKit on Linux and macOS and Chromium on Windows. Whether a read that waits holds the screen is decided by the order in which an engine runs the page's work.",
    },
  },
  async ({ page }, info) => {
    // Before the repair three checks wait out their whole patience.
    test.slow();
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addLateAnswers(page);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
    });
    await page.addInitScript(restartable, { first: epoch, later });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    await expect(page.locator("[data-ui-ready]")).toBeVisible();

    const stopped = page.locator('[data-core="failed"]');
    const banner = page.locator(
      '[data-core="failed"], [data-core="connecting"]',
    );
    const state = page.locator(".system-state:visible");
    const tab = (name: string) =>
      page
        .getByRole("tablist", { name: text.tabs })
        .getByRole("tab", { name, exact: true });
    const asked = () => sentTimes(page, read);
    const answered = () => receivedTimes(page, read);

    /**
     * The core stops and the window says so. It is at its next try, which waits
     * for a core, so from here to `start` the page can ask nothing.
     */
    const stop = async () => {
      await core(page, "stop");
      await expect(stopped).toHaveAttribute("data-cause", "stopped");
      await expect(stopped).toHaveAttribute("data-trying", "");
      await expect(state).toHaveText(text.away);
    };

    // The scene: the tab of a role, whose header has asked and has its answer.
    await expect(
      page.locator(".project-terminals .role-tab-header"),
    ).toBeVisible();
    await expect(tab(text.terminals)).toHaveAttribute("aria-selected", "true");
    await expect.poll(answered).toBeGreaterThan(0);
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);

    // A restart whose reads are all answered: the window comes back by itself.
    await stop();
    const [askedOld, answeredOld] = [await asked(), await answered()];
    await core(page, "start");
    await expect.poll(asked).toBeGreaterThan(askedOld);
    await expect.poll(answered).toBeGreaterThan(answeredOld);
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);

    // The same restart, and the new core leaves this one read without an answer.
    await stop();
    await holdAnswers(page, read);
    const [askedNow, answeredNow] = [await asked(), await answered()];
    await core(page, "start");
    // The page has asked the new core: the connection is there, the read waits.
    await expect.poll(asked).toBeGreaterThan(askedNow);
    await answerIsLate(page);
    // Soft: a failure says which of the three the waiting read took along.
    await expect
      .soft(banner, "the banner goes while the read waits")
      .toHaveCount(0);
    await expect
      .soft(state, "the page says that the core works while the read waits")
      .toHaveText(text.live);
    await tab(text.other).click();
    await expect
      .soft(
        tab(text.other),
        "a press on another tab is taken while the read waits",
      )
      .toHaveAttribute("aria-selected", "true");
    // All of that was with the read still waiting.
    await answerIsLate(page);
    expect(await answered()).toBe(answeredNow);
    await shot(page, { path: info.outputPath("ade-1238-read-waits.png") });

    // The answer comes, and nothing is left that the window could wait for.
    await releaseAnswers(page);
    await expect.poll(answered).toBeGreaterThan(answeredNow);
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);
    await expect(tab(text.other)).toHaveAttribute("aria-selected", "true");
  },
);
