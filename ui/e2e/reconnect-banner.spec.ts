// ADE-1238: after a restart of the core the window went on saying «Ядро adehq
// остановлено» while the new core answered everybody else. What the window
// says about its connection waits for no read of the page: here the new core
// leaves `account.project.get`, which the header of a role's tab asks, without
// an answer, and the banner goes all the same. Only the order of events is
// checked, no time. The core is the bridge of `control-core.ts`: no real core,
// client or account.
//
// The second case is the other fault behind the same banner: a project with a
// thousand folders kept the page busy for seconds after each restart, in rows
// of «Worktree» that nobody saw. The rows are built when the tab is first
// shown, and once built they stay, with what a person left open in them.
//
// The third case is a guard for what the same header shows of that read, the
// project's share of the role's account, around a restart. The share goes with
// its core: while the new core's read waits none is shown, neither the last
// one nor one from an answer of the old connection that comes late; the new
// answer then shows; a failed read leaves none. Each is a check of its own.
import { expect, test, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  epoch,
  mainAccount,
  teamId,
  updateAccount,
  workerTerminal,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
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
  folders: "Worktree",
  remove: /^Удалить worktree /,
  question: (path: string) => `Удалить папку ${path}?`,
  share: (limit: number) => `Предел проекта ${limit} % исчерпан`,
} as const;

/** The core's answer to the read: the project's share of the role's account, reached. */
const share = (limit: number): Result<"account.project.get"> => ({
  settings: {
    project_id: teamId,
    auto_move: false,
    allowed: [],
    limit_share_percent: limit,
  },
  shares: [
    {
      account_id: mainAccount,
      state: "at",
      percent: limit + 5,
      window: "five_hour",
      resets_at: null,
    },
  ],
});

/** The folders the second case gives the project beside its main one. */
const folders = {
  project: teamId,
  paths: [1, 2, 3].map((n) => `/projects/.worktrees/payments/task-${n}`),
};

/** A read the page asked: which request of which core, and how it was answered. */
type Asked = { id: number; core: string; ok?: boolean };

/**
 * A kept answer given to its connection after that connection's end: to which
 * request, and what the connection threw at it, if anything.
 */
type Given = { id: number; refused: string | null };

type Restart = {
  /** The core says that it stops, and no other answers yet. */
  stop: () => void;
  /** Another core takes the window's next connection. */
  start: () => void;
  /** From now to its end this connection's answers to `read` are kept back. */
  keep: () => void;
  /** How many answers are kept back. */
  kept: () => number;
  /**
   * The kept answers come, each on the connection that was asked, and what
   * became of each is said. For after that connection's end.
   */
  late: () => Given[];
  /** Every `read` the page asked, in order, with its answer once it has one. */
  reads: () => Asked[];
};

/**
 * Around the fake core's bridge: a restart of the core as the window sees it.
 * The core says goodbye as one that stops, the window's next `core_open` waits
 * until `start()`, and the core that answers then has another `instance_id`.
 * The fake core knows one name only, so the text frames carry the new name to
 * the page and the first one back. Goes after the fake core's own bridge.
 *
 * With `folders`, every list of worktrees the core sends has these folders of
 * the project beside its main one: the fake core knows main folders only.
 *
 * With `read`, every request of that operation is noted with its answer, and
 * its answers can be kept back on a connection and given to it after its end.
 */
function restartable(names: {
  first: string;
  later: string[];
  folders?: { project: string; paths: string[] };
  read?: string;
}) {
  type Message = { index: number; message: unknown };
  type Row = { project_id?: string; location?: string };
  type Listed = {
    result?: { worktrees?: Row[]; snapshot?: { worktrees?: Row[] } };
  };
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
  let keeping = false;
  /** The requests of this connection whose answers are kept back. */
  const awaited = new Set<number>();
  const kept: (() => Given)[] = [];
  const reads: Asked[] = [];
  /**
   * The request of `read` that this text frame answers, if it answers one:
   * the answer is noted, and whether it is one to keep back is said.
   */
  const answered = (body: Uint8Array) => {
    if (!names.read || body[0] !== 0) return undefined;
    const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
      t?: string;
      id?: number;
      ok?: boolean;
    };
    const { id } = frame;
    if (frame.t !== "res" || id === undefined) return undefined;
    // The latest such request of this core: each core counts from one.
    const read = reads
      .filter(
        (each) => each.id === id && each.core === name && each.ok === undefined,
      )
      .pop();
    if (!read) return undefined;
    read.ok = frame.ok === true;
    return { id, keep: awaited.delete(id) };
  };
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
  /** A text frame of the core with the project's other folders in its lists. */
  const listed = (body: Uint8Array) => {
    const more = names.folders;
    if (!more || body[0] !== 0) return body;
    const said = decoder.decode(body.subarray(1));
    if (!said.includes('"worktrees":[')) return body;
    const answer = JSON.parse(said) as Listed;
    const rows = answer.result?.snapshot?.worktrees ?? answer.result?.worktrees;
    const main = rows?.find(
      (row) => row.project_id === more.project && row.location === "main",
    );
    if (!rows || !main) return body;
    more.paths.forEach((path, n) =>
      rows.push({
        ...main,
        id: `01a254bc-f780-7852-8852-${String(n + 1).padStart(12, "0")}`,
        path,
        canonical_path: path,
        location: "sibling",
        origin: "ade",
        branch: `task/${n + 1}`,
      } as Row),
    );
    const frame = encoder.encode(JSON.stringify(answer));
    const message = new Uint8Array(frame.length + 1);
    message.set(frame, 1);
    return message;
  };
  bridge.transformCallback = (callback) => {
    // The page counts the core's frames: a kept one leaves no gap in them.
    let next = 0;
    let gap = 0;
    const id = transformCallback((raw) => {
      const { index, message } = raw as Message;
      if (!(message instanceof Uint8Array)) {
        next = index + 1;
        callback(raw);
        return;
      }
      const body = renamed(listed(message), names.first, name);
      const answer = answered(message);
      if (answer?.keep) {
        gap++;
        kept.push(() => {
          try {
            callback({ index: next++, message: body });
            return { id: answer.id, refused: null };
          } catch (error) {
            return {
              id: answer.id,
              refused: error instanceof Error ? error.message : String(error),
            };
          }
        });
        return;
      }
      next = index - gap + 1;
      callback({ index: index - gap, message: body });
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
      callback({ index: next++, message: new Uint8Array([0, ...said]) });
    });
    return id;
  };
  bridge.invoke = async (command, args) => {
    if (command === "core_open") {
      await started;
      goodbye = goodbyes.get((args as { channel: { id: number } }).channel.id);
    }
    if (names.read && command === "core_send" && args instanceof Uint8Array) {
      const asked = JSON.parse(decoder.decode(args.subarray(1))) as {
        op?: string;
        id?: number;
      };
      if (asked.op === names.read && asked.id !== undefined) {
        reads.push({ id: asked.id, core: name });
        if (keeping) awaited.add(asked.id);
      }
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
      // The next connection counts its requests anew.
      keeping = false;
      awaited.clear();
      goodbye?.();
    },
    start: () => start(),
    keep: () => {
      keeping = true;
    },
    kept: () => kept.length,
    late: () => kept.splice(0).map((give) => give()),
    reads: () => reads,
  };
  Object.assign(window, { ADE_RESTART: restart });
}

const core = <Step extends keyof Restart>(page: Page, step: Step) =>
  page.evaluate(
    (name) =>
      (window as unknown as { ADE_RESTART: Restart }).ADE_RESTART[
        name as keyof Restart
      ](),
    step as keyof Restart,
  ) as Promise<ReturnType<Restart[Step]>>;

/** The page has drawn whatever it was given. */
const drawn = (page: Page) =>
  page.evaluate(async () => {
    for (let frame = 0; frame < 10; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });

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

test(
  "the rows of «Worktree» are built when the tab is first shown and stay through a hiding and a restart of the core",
  {
    annotation: {
      type: "why-engines",
      description:
        "The task asks for both engines. The page stood still in the desktop window, which is WebKit on Linux and macOS and Chromium on Windows, and what rows that nobody sees cost differs between the two.",
    },
  },
  async ({ page }) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
    });
    await page.addInitScript(restartable, { first: epoch, later, folders });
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
    // Every row of the list, shown or not.
    const rows = page.locator(".core-worktree-list .wt-item");
    const all = folders.paths.length + 1;
    const [path] = folders.paths;
    if (!path) throw new Error("The case has no folder");
    const row = page.locator(
      `.core-worktree-list .wt-item[data-path="${path}"]`,
    );
    const question = row.locator(".core-confirm");

    // The scene: «Терминалы» with the tab of a role, and the core is there.
    await expect(
      page.locator(".project-terminals .role-tab-header"),
    ).toBeVisible();
    await expect(tab(text.terminals)).toHaveAttribute("aria-selected", "true");
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);
    // Soft: the rest says whether rows once built are kept.
    await expect
      .soft(rows, "no row is built before «Worktree» is first shown")
      .toHaveCount(0);

    // The first showing builds all of them.
    await tab(text.folders).click();
    await expect(rows).toHaveCount(all);
    await expect(row).toBeVisible();

    // A person opens a row and asks to remove its folder: the row asks back.
    await row.locator(".wt-row").click();
    await row.getByRole("button", { name: text.remove }).click();
    await expect(question).toContainText(text.question(path));

    // The tab is hidden: the rows stay as they are, with the question.
    await tab(text.terminals).click();
    await expect(question).toBeHidden();
    await expect(rows).toHaveCount(all);
    await expect(question).toHaveCount(1);

    // The core restarts behind the hidden tab, and another one answers.
    await core(page, "stop");
    await expect(stopped).toHaveAttribute("data-cause", "stopped");
    await expect(stopped).toHaveAttribute("data-trying", "");
    await expect(state).toHaveText(text.away);
    await core(page, "start");
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);
    await expect(rows).toHaveCount(all);

    // Back on the tab the row still asks what it asked.
    await tab(text.folders).click();
    await expect(rows).toHaveCount(all);
    await expect(question).toBeVisible();
    await expect(question).toContainText(text.question(path));
  },
);

test(
  "a project's share around a restart of the core: none while the new core's read waits or from a late answer of the old connection, then the new answer, and none after a failed read",
  {
    annotation: {
      type: "why-engines",
      description:
        "The task asks for both engines. It guards the repair of the banner, which moved this read out of what an engine holds a frame for, and the order in which late answers reach the page is the engine's own.",
    },
  },
  async ({ page }) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    // The read is held from the page's load by the script that makes the store
    // of late answers, so its first answer is the one this case gives it.
    await addLateAnswers(page, read);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
    });
    await page.addInitScript(restartable, { first: epoch, later, read });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    await expect(page.locator("[data-ui-ready]")).toBeVisible();

    const stopped = page.locator('[data-core="failed"]');
    const banner = page.locator(
      '[data-core="failed"], [data-core="connecting"]',
    );
    const state = page.locator(".system-state:visible");
    // The header's line of why a ceiling or a share holds the role.
    const line = page.locator(".project-terminals .role-tab-gate");
    const asked = () => sentTimes(page, read);
    const answered = () => receivedTimes(page, read);
    const account = accounts.find((each) => each.id === mainAccount);
    if (!account) throw new Error("The role's account is not in the fixture");
    /** The core publishes the account anew, and the header reads again. */
    const readAgain = async () => {
      const before = await asked();
      await updateAccount(page, {
        ...account,
        updated_at: new Date().toISOString(),
      });
      await expect.poll(asked).toBeGreaterThan(before);
    };

    // The scene: the tab of a role, whose header shows the share it has read.
    await expect(
      page.locator(".project-terminals .role-tab-header"),
    ).toBeVisible();
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);
    await answerIsLate(page);
    await answerWith(page, read, share(40));
    await releaseAnswers(page);
    await expect(line).toHaveText(text.share(40));

    // A read of the old connection whose answer does not come before its end.
    await answerWith(page, read, share(55));
    await core(page, "keep");
    await readAgain();
    await expect.poll(() => core(page, "kept")).toBeGreaterThan(0);

    // The core restarts, and the new one leaves the read without an answer.
    await core(page, "stop");
    await expect(stopped).toHaveAttribute("data-cause", "stopped");
    await expect(stopped).toHaveAttribute("data-trying", "");
    await expect(state).toHaveText(text.away);
    await holdAnswers(page, read);
    await answerWith(page, read, share(60));
    const [askedNow, answeredNow] = [await asked(), await answered()];
    await core(page, "start");
    await expect.poll(asked).toBeGreaterThan(askedNow);
    await answerIsLate(page);
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);
    await drawn(page);
    // Soft, here and below: one run says which of them does not hold.
    await expect
      .soft(line, "no share is shown while the new core's read waits")
      .toHaveCount(0);

    // The old connection's answers come now, long after its end: every one
    // that was kept, and the ended connection lets each go without a word
    // (`carriers.ts`: a closed bridge returns before it reads a frame).
    const keptBack = await core(page, "kept");
    const given = await core(page, "late");
    expect(given.length).toBeGreaterThan(0);
    expect(given).toHaveLength(keptBack);
    expect(given.map(({ refused }) => refused)).toEqual(given.map(() => null));
    await drawn(page);
    await expect
      .soft(line, "a late answer of the old connection shows no share")
      .toHaveCount(0);
    // All of that was with the new core's read still waiting.
    expect(await answered()).toBe(answeredNow);

    // The new core answers.
    await releaseAnswers(page);
    await expect.poll(answered).toBeGreaterThan(answeredNow);
    await expect
      .soft(line, "the new core's answer is shown")
      .toHaveText(text.share(60));

    // The core refuses the next read: every request of it that the page now
    // sends is answered, and answered by an error.
    await page.evaluate((op) => {
      (
        window as unknown as { ADE_LATE_ANSWERS: { refused?: string[] } }
      ).ADE_LATE_ANSWERS.refused = [op];
    }, read);
    const readBefore = (await core(page, "reads")).length;
    await readAgain();
    await expect(async () => {
      const refused = (await core(page, "reads")).slice(readBefore);
      expect(refused.length).toBeGreaterThan(0);
      expect(refused.map(({ id, ok }) => ({ id, ok }))).toEqual(
        refused.map(({ id }) => ({ id, ok: false })),
      );
    }).toPass({ timeout: 15_000 });
    await drawn(page);
    await expect.soft(line, "a failed read leaves no share").toHaveCount(0);
    await expect(banner).toHaveCount(0);
    await expect(state).toHaveText(text.live);
  },
);
