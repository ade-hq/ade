// ADE-448: a person's own skills and rules in the accounts adehq created: the
// first look and the yes, what is left out and why, a changed folder, the way
// back, switching off, a folder that is gone, accounts that wait, and Windows.
// The core here is a bridge in the page: no folder is read and nothing is
// copied. Every skill and rule is invented.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AccountHomeCandidate,
  Common_OwnSkillsAccount,
  Common_OwnSkillsItem,
  Common_OwnSkillsVersion,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Language = "ru" | "en";
type State = Result<"account.own_skills.get">;
type Review = Result<"account.own_skills.preview">;

const catalogs = { en, ru };
const at = "2026-12-23T04:00:00.000Z";
const epoch = "01a254bc-f780-7000-8000-448000000000";
const claudeId = "01a254bc-f780-7004-8004-448000000001";
const codexId = "01a254bc-f780-7004-8004-448000000002";
const meadowId = "01a254bc-f780-7004-8004-448000000003";
const cellarId = "01a254bc-f780-7004-8004-448000000004";
const clientFolder = "/home/user/.claude";
const folder = "/home/user/orchard-skills";
const hash = "a".repeat(64);

const account = (
  id: string,
  client: Common_Account["client"],
  label: string,
): Common_Account => ({
  id,
  client,
  label,
  kind: "subscription",
  overage: "none",
  home: {
    path: `/home/user/.local/share/ade/accounts/${client}/${id}`,
    canonical_path: `/home/user/.local/share/ade/accounts/${client}/${id}`,
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: null,
    identity: null,
    plan: null,
    expires_at: null,
    checked_at: at,
  },
  limits: null,
  projection: "ade",
  created_at: at,
  updated_at: at,
});

const accounts = [
  account(claudeId, "claude_code", "Orchard"),
  account(codexId, "codex", "Greenhouse"),
];

const ok: Common_OwnSkillsAccount["projection"] = {
  state: "ok",
  reason: null,
  paths: [],
};
const own = (
  over: Partial<Common_OwnSkillsAccount> = {},
  second: Partial<Common_OwnSkillsAccount> = over,
): Common_OwnSkillsAccount[] => [
  {
    account_id: claudeId,
    label: "Orchard",
    client: "claude_code",
    state: "current",
    agents: [],
    outside: false,
    projection: ok,
    ...over,
  },
  {
    account_id: codexId,
    label: "Greenhouse",
    client: "codex",
    state: "current",
    agents: [],
    outside: false,
    projection: ok,
    ...second,
  },
];

/** An account whose copied files someone changed. */
const paused = (
  pauseId: string,
  paths: string[],
  refused: string[] = [],
): Partial<Common_OwnSkillsAccount> => ({
  state: "paused",
  projection: {
    state: "paused",
    reason: "foreign_write",
    paths,
    pause: {
      pause_id: pauseId,
      targets: paths.map((path) => ({
        path,
        hash,
        refused,
        take_changes: false,
      })),
    },
  },
});
const failed: Partial<Common_OwnSkillsAccount> = {
  state: "failed",
  projection: { state: "failed", reason: "rulesync", paths: [] },
};
const pauses = {
  first: "01a254bc-f780-7009-8009-448000000001",
  again: "01a254bc-f780-7009-8009-448000000002",
  meadow: "01a254bc-f780-7009-8009-448000000003",
};
const changedRule = "/home/user/orchard-home/rules/fruit.md";
const changedSkill = "/home/user/orchard-home/skills/marker";
/** Two accounts with changed files and two that could not be written. */
const troubled = (
  orchard: Partial<Common_OwnSkillsAccount>,
  meadow: Partial<Common_OwnSkillsAccount> = paused(pauses.meadow, [
    "/home/user/meadow-home/AGENTS.md",
  ]),
  greenhouse: Partial<Common_OwnSkillsAccount> = failed,
): Common_OwnSkillsAccount[] => {
  const [first, second] = own({}, {});
  return [
    { ...first!, ...orchard },
    { ...second!, account_id: meadowId, label: "Meadow", ...meadow },
    { ...second!, ...greenhouse },
    { ...first!, account_id: cellarId, label: "Cellar", ...failed },
  ];
};

const before: Common_OwnSkillsVersion = {
  skills: 1,
  rules: 2,
  approved_at: "2026-11-05T09:30:00.000Z",
};
const later: Common_OwnSkillsVersion = {
  skills: 2,
  rules: 2,
  approved_at: "2026-12-22T16:05:00.000Z",
};

const never: State = {
  available: true,
  on: false,
  folder: null,
  folder_state: null,
  previous: null,
  skills: 0,
  rules: 0,
  accounts: own(),
};
const copied: State = {
  ...never,
  on: true,
  folder,
  folder_state: "same",
  skills: 2,
  rules: 2,
};
const states = {
  first: never,
  copied,
  changed: { ...copied, folder_state: "changed", previous: before },
  // The folder still holds the later version, so it differs from the copy now.
  back: {
    ...copied,
    folder_state: "changed",
    skills: 1,
    previous: later,
  },
  off: { ...never, folder, previous: before },
  gone: { ...copied, folder_state: "gone", previous: before },
  waiting: {
    ...copied,
    previous: before,
    accounts: own(
      {
        state: "waiting",
        agents: [
          { name: "Apple counter", project: "orchard" },
          { name: "Basket weaver", project: "market-stall" },
          { name: null, project: "orchard" },
        ],
        projection: { state: "waiting", reason: "client_running", paths: [] },
      },
      {
        state: "waiting",
        outside: true,
        projection: { state: "waiting", reason: "client_running", paths: [] },
      },
    ),
  },
  stopped: {
    ...copied,
    accounts: troubled(paused(pauses.first, [changedRule])),
  },
  stoppedAgain: {
    ...copied,
    accounts: troubled(paused(pauses.again, [changedRule, changedSkill])),
  },
  restored: { ...copied, accounts: troubled({}) },
  retried: {
    ...copied,
    accounts: troubled({}, undefined, { state: "applying" }),
  },
  blocked: {
    ...copied,
    accounts: troubled(
      {},
      paused(pauses.meadow, ["/home/user/meadow-home/skills/marker"], [".env"]),
    ),
  },
  windows: { ...never, available: false, accounts: [] },
} satisfies Record<string, State>;

const item = (
  name: string,
  over: Partial<Common_OwnSkillsItem> = {},
): Common_OwnSkillsItem => ({
  kind: "skill",
  name,
  change: "added",
  files: [],
  everywhere: null,
  dropped: [],
  only: null,
  ...over,
});
const rule = (name: string, over: Partial<Common_OwnSkillsItem> = {}) =>
  item(name, { kind: "rule", ...over });

const first: Review = {
  folder,
  hash,
  items: [
    item("marker"),
    item("fruit-basket", { dropped: ["model", "allowed-tools"] }),
    rule("fruit.md"),
    rule("leaf.md", { everywhere: "all" }),
  ],
  left_out: [
    { item: "hooks.jsonc", why: "hooks", detail: null },
    { item: "mcp.jsonc", why: "mcp", detail: null },
    { item: "skills/bell", why: "hooks", detail: null },
    { item: "skills/crate", why: "no_description", detail: null },
    { item: "skills/marker-draft", why: "same_name", detail: "marker" },
    { item: "skills/press", why: "credential", detail: "keys/id_press" },
  ],
  needs_download: true,
};
const difference: Review = {
  folder,
  hash,
  items: [
    item("marker", {
      change: "changed",
      files: [
        { path: "SKILL.md", change: "changed" },
        { path: "scripts/mark.sh", change: "added" },
      ],
    }),
    item("juice"),
    rule("leaf.md", { change: "removed" }),
    rule("fruit.md", { change: "same" }),
  ],
  left_out: [],
  needs_download: false,
};
const long =
  "count-every-apple-pear-plum-and-cherry-in-the-orchard-before-the-first-frost-of-the-year";
/** Twenty-four plain names, and one with a remark, in the core's order. */
const many: Review = {
  ...first,
  items: [
    item(long),
    ...Array.from({ length: 22 }, (_, index) => `fruit-number-${index + 1}`)
      .sort()
      .map((name) => item(name)),
    item("marker"),
    item("zest", { dropped: ["model"] }),
    rule("fruit.md"),
  ],
};

type Setup = FixtureBuild & {
  accounts: Common_Account[];
  language: Language;
  epoch: string;
  at: string;
  folder: string;
  /** Folders the core found for a client, without an account. */
  candidates?: Common_AccountHomeCandidate[];
  state: State;
  review: Review;
  /** How the core answers the first question about the state. */
  reading: Reading;
};
type Reading = "ok" | "internal" | "unknown_op";
type Fixture = {
  calls: { op: string; args: Record<string, unknown> }[];
  /** What the core answers from now on. `state` also tells the screen to look again, unless `quiet`. */
  show(next: {
    state?: State;
    review?: Review;
    refuse?: object | null;
    reading?: Reading;
    /** What the folder dialog returns. */
    pick?: string;
    /** How the core answers the yes to a copy that goes back. */
    outcome?: "resolved" | "refused";
    /** Keeps the answers to a yes until it is false again. */
    hold?: boolean;
    /** Keeps the answers about the state, as it is when asked. They come in the
        reverse order once it is false again. */
    late?: boolean;
    quiet?: boolean;
  }): void;
};

function coreBridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  let { state, review, reading } = setup;
  let refusal: object | null = null;
  let { folder: pick } = setup;
  let outcome = "resolved";
  let hold = false;
  const held: (() => void)[] = [];
  let late = false;
  const reads: (() => void)[] = [];
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const callbacks = new Map<number, (message: unknown) => void>();
  const calls: Fixture["calls"] = [];
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const core = {
    version: "0.1.0",
    build: setup.build,
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 4,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: setup.at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const clients = ["claude_code", "codex", "qwen_code", "antigravity"].map(
    (client) => ({
      client,
      installed: true,
      program: `/usr/bin/${client}`,
      version: "1.0.0",
      home_variable: null,
      default_home: `/home/user/.${client}`,
      multi_account: client !== "antigravity",
      checked_at: setup.at,
    }),
  );
  const refuse = (id: number, code: string, details: object) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: code,
        retryable: false,
        admitted: false,
        details,
      },
    });
  const answers: Record<string, () => object> = {
    "core.status": () => ({ ...status, limits }),
    "events.subscribe": () => ({
      sub: 1,
      cursor: { epoch: setup.epoch, ev },
      snapshot: {
        core: status,
        projects: [],
        terminals: [],
        operations: [],
        worktrees: [],
        accounts: setup.accounts,
      },
    }),
    "terminal.list": () => ({ terminals: [] }),
    "worktree.list": () => ({ worktrees: [] }),
    "account.list": () => ({ accounts: setup.accounts }),
    "account.detect": () => ({
      clients,
      candidates: setup.candidates ?? [],
      scan_partial: false,
    }),
    "account.client_icons": () => ({ icons: [] }),
    "account.own_skills.get": () => state,
    "account.own_skills.preview": () => review,
    "account.own_skills.set": () => state,
  };
  const fixture: Fixture = {
    calls,
    show(next) {
      if (next.review) review = next.review;
      if (next.refuse !== undefined) refusal = next.refuse;
      if (next.reading) reading = next.reading;
      if (next.pick) pick = next.pick;
      if (next.outcome) outcome = next.outcome;
      if (next.hold !== undefined) hold = next.hold;
      if (next.state) state = next.state;
      if (!hold) for (const answer of held.splice(0)) answer();
      if (next.late !== undefined) late = next.late;
      if (!late) for (const answer of reads.splice(0).reverse()) answer();
      if (!next.state) return;
      if (next.quiet) return;
      send({
        t: "evt",
        sub: 1,
        ev: ++ev,
        name: "account.projection.updated",
        data: {
          account_id: setup.accounts[0]?.id,
          projection: { state: "ok", reason: null, paths: [] },
        },
      });
    },
  };
  Object.assign(window, {
    isTauri: true,
    __ADE_DESKTOP__: { locale: setup.language, ownFrame: false },
    ADE_OWN_SKILLS: fixture,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "plugin:dialog|open":
            return pick;
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: Record<string, unknown>;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            calls.push({ op: frame.op, args: frame.args });
            const reply = (result: object) =>
              send({ t: "res", id: frame.id, ev, ok: true, result });
            if (frame.op === "account.projection.resolve") {
              const resolved = () =>
                reply({
                  account_id: frame.args.account_id,
                  projection: { state: "ok", reason: null, paths: [] },
                  outcome,
                });
              if (hold) held.push(resolved);
              else resolved();
              return null;
            }
            const answer = answers[frame.op];
            if (
              refusal &&
              (frame.op === "account.own_skills.preview" ||
                frame.op === "account.own_skills.set")
            )
              refuse(frame.id, "conflict", refusal);
            else if (reading !== "ok" && frame.op === "account.own_skills.get")
              refuse(frame.id, reading, {});
            else if (late && frame.op === "account.own_skills.get") {
              const asked = state;
              reads.push(() => reply(asked));
            } else if (hold && frame.op === "account.own_skills.set")
              held.push(() => reply(state));
            else if (answer) reply(answer());
            else refuse(frame.id, "unsupported", { what: frame.op });
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

const show = (page: Page, next: Parameters<Fixture["show"]>[0]) =>
  page.evaluate(
    (value) =>
      (window as unknown as { ADE_OWN_SKILLS: Fixture }).ADE_OWN_SKILLS.show(
        value,
      ),
    next,
  );

const asked = (page: Page, op: string) =>
  page.evaluate(
    (name) =>
      (
        window as unknown as { ADE_OWN_SKILLS: Fixture }
      ).ADE_OWN_SKILLS.calls.flatMap((call) =>
        call.op === name ? [call.args] : [],
      ),
    op,
  );

/** What the page has been told by now is on the screen. */
const drawn = (page: Page) =>
  page.evaluate(
    () =>
      new Promise((done) =>
        requestAnimationFrame(() => requestAnimationFrame(done)),
      ),
  );

async function open(
  page: Page,
  language: Language,
  width: number,
  reading: Reading,
  candidates: Common_AccountHomeCandidate[] = [],
) {
  await page.setViewportSize({ width, height: 960 });
  await addCoreBridge(page, coreBridge, {
    accounts,
    language,
    epoch,
    at,
    folder,
    candidates,
    state: states.first,
    review: first,
    reading,
  });
  await page.goto("/?section=settings&settings=accounts");
  // The desktop rail open, as people run adehq.
  if (width === 1024)
    await page.addStyleTag({
      content: `
      .workspace { grid-template-columns: var(--sections-width) minmax(0, 1fr); }
      .sections { grid-row: 2; grid-column: 1; display: flex; }
      .shell { grid-row: 2; grid-column: 2; }
      .topbar-menu { display: none; }
    `,
    });
  if (width > 390) await expect(page.locator(".sections")).toBeVisible();
  return page.getByRole("region", {
    name: catalogs[language].accounts.own.title,
    exact: true,
  });
}

/** Words drawn on more than one line, and paths cut right after the slash they
    start with: a reader sees both as broken. */
const brokenWords = (block: Locator) =>
  block.evaluate((element) => {
    const broken: string[] = [];
    const lines = (range: Range) =>
      new Set(Array.from(range.getClientRects(), ({ top }) => Math.round(top)))
        .size;
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const content = node.textContent ?? "";
      for (const word of content.matchAll(/^\/\p{L}|\p{L}+/gu)) {
        const range = document.createRange();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        if (lines(range) > 1) broken.push(word[0]);
      }
    }
    return broken;
  });

for (const language of ["ru", "en"] as const) {
  const text = catalogs[language].accounts.own;
  const cancel = catalogs[language].accounts.cancel;
  const list = catalogs[language].team.tasks;
  for (const width of [390, 1024, 1200, 1440]) {
    test(`Own skills and rules, ${language} ${width}`, async ({
      page,
    }, info) => {
      // One page through every state.
      test.setTimeout(120_000);
      const block = await open(page, language, width, "internal");
      const button = (name: string) =>
        block.getByRole("button", { name, exact: true });
      const settle = async () => {
        await page.evaluate(() => document.fonts.ready);
        expect(await brokenWords(block)).toEqual([]);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBe(width);
      };
      /** The whole block in one picture: the window is made as tall as it needs. */
      const capture = async (name: string) => {
        await settle();
        if (width !== 390 && width !== 1440) return;
        const tall = await block.evaluate((element) =>
          Math.ceil(element.getBoundingClientRect().height),
        );
        await page.setViewportSize({
          width,
          height: Math.max(960, tall + 240),
        });
        await block.evaluate((element) =>
          element.scrollIntoView({ block: "center" }),
        );
        await shot(page, {
          path: info.outputPath(`ade-448-${name}-${language}-${width}.png`),
          animations: "disabled",
        });
      };

      // The state cannot be read: the screen says what, and tries again on request.
      await expect(block.getByRole("alert")).toContainText(text.unread);
      await expect(block.getByRole("button")).toHaveText([text.retry]);
      await settle();
      await show(page, { reading: "ok" });
      await button(text.retry).click();
      await expect(block.getByRole("alert")).toHaveCount(0);

      // The first yes: one folder, what is not copied and why, then what is.
      await expect(block.getByText(text.lead)).toBeVisible();
      await settle();
      await button(text.choose).click();
      const review = block.locator(".own-skills-review");
      await expect(review.getByRole("heading", { level: 5 })).toHaveText([
        text.reviewTitle,
        text.leftOut(first.left_out.length),
        text.copied(4),
      ]);
      await expect(review.getByRole("heading", { level: 6 })).toHaveText([
        text.kinds.skill(2),
        text.kinds.rule(2),
      ]);
      const names = (kind: "skill" | "rule") =>
        review.locator(`[data-kind="${kind}"] li > .own-skills-name`);
      // What the copy loses comes first in its group.
      await expect(names("skill")).toHaveText(["fruit-basket", "marker"]);
      await expect(names("rule")).toHaveText(["leaf.md", "fruit.md"]);
      const leftOut = review.locator('[data-list="left-out"] > li');
      await expect(leftOut).toHaveCount(first.left_out.length);
      const press = leftOut.filter({ hasText: "press" });
      await expect(press).toContainText(text.why.credential);
      await expect(press).toContainText("keys/id_press");
      await expect(leftOut.filter({ hasText: "bell" })).toContainText(
        text.why.hooks,
      );
      await expect(leftOut.filter({ hasText: "marker-draft" })).toContainText(
        `${text.why.same_name}${text.stays} marker`,
      );
      await expect(leftOut.filter({ hasText: "crate" })).toContainText(
        text.why.no_description,
      );
      for (const line of [
        text.never,
        text.checked,
        text.download,
        text.everywhere.all,
        text.waits,
      ])
        await expect(review.getByText(line, { exact: true })).toBeVisible();
      await expect(review).toContainText(
        text.goesTo(["Orchard", "Greenhouse"]),
      );
      expect(await asked(page, "account.own_skills.set")).toEqual([]);
      await settle();
      await show(page, { state: states.copied, quiet: true });
      await button(text.copy).click();
      await expect(block.locator('[data-folder="same"]')).toBeVisible();
      await expect(review).toHaveCount(0);
      expect(await asked(page, "account.own_skills.set")).toEqual([
        { action: "apply", folder, hash },
      ]);
      await settle();

      // A changed folder: seen, looked at, and applied only then.
      await show(page, { state: states.changed, review: difference });
      await expect(block.locator('[data-folder="changed"]')).toBeVisible();
      await settle();
      await button(text.review).click();
      await expect(review.getByRole("heading", { level: 5 })).toHaveText([
        text.changesTitle,
        text.change.added(1),
        text.change.changed(1),
        text.change.removed(1),
      ]);
      await expect(
        review.getByText(text.same(1), { exact: true }),
      ).toBeVisible();
      await expect(
        review.locator("li").filter({ hasText: "marker" }),
      ).toContainText("scripts/mark.sh");
      await capture("review-changed");
      // Agents are open: the change waits, and the screen names them.
      await show(page, { state: states.waiting, quiet: true });
      await button(text.apply).click();
      const rows = block.locator(".own-skills-accounts > li");
      await expect(rows.first()).toContainText("Apple counter");
      await expect(rows.first()).toContainText("Basket weaver");
      await expect(rows.first()).toContainText(text.unnamed);
      await expect(rows.last()).toContainText(text.outside("Codex"));
      await settle();

      // Back to the version before, after a question that says which one it is.
      await button(text.back).click();
      const question = block.locator(".core-confirm");
      await expect(question).toContainText(text.askBack(before));
      await capture("settings-ask-back");
      await show(page, { state: states.back, quiet: true });
      await question.getByRole("button", { name: text.back }).click();
      await expect(question).toHaveCount(0);
      await expect(rows.first()).toContainText(text.state.current);
      await expect(block.locator('[data-folder="changed"]')).toBeVisible();
      await expect(button(text.review)).toBeVisible();
      await capture("settings-back");
      // The way back leads to the later version now, with its own time.
      await button(text.back).click();
      await expect(question).toContainText(text.askBack(later));
      await question.getByRole("button", { name: cancel }).click();

      // Switching off, and the folder that is still remembered.
      await button(text.turnOff).click();
      await expect(question).toContainText(text.askOff);
      await question.getByRole("button", { name: cancel }).click();
      await button(text.turnOff).click();
      await settle();
      await show(page, { state: states.off, quiet: true });
      await question.getByRole("button", { name: text.turnOff }).click();
      await expect(button(text.again)).toBeVisible();
      await expect(rows).toHaveCount(0);
      await button(text.again).click();
      await expect(question).toContainText(text.askAgain(before));
      await settle();
      await question.getByRole("button", { name: cancel }).click();
      expect(
        (await asked(page, "account.own_skills.set")).map(
          ({ action }) => action,
        ),
      ).toEqual(["apply", "apply", "back", "off"]);

      // Two accounts with changed files and two that could not be written: each
      // has its own button.
      await show(page, { state: states.stopped });
      const row = (label: string) => rows.filter({ hasText: label });
      const inRow = (label: string, name: string) =>
        row(label).getByRole("button", { name: `${name}: ${label}` });
      await expect(inRow("Orchard", text.restore)).toBeVisible();
      await expect(inRow("Meadow", text.restore)).toBeVisible();
      await expect(inRow("Greenhouse", text.retry)).toBeVisible();
      await expect(inRow("Cellar", text.retry)).toBeVisible();
      await capture("settings-stopped");
      // A question first: the account, the files, and that the edits are lost.
      const resolved = () => asked(page, "account.projection.resolve");
      await inRow("Orchard", text.restore).click();
      await expect(question).toBeFocused();
      await expect(question).toContainText(text.askRestore("Orchard"));
      await expect(question).toContainText(changedRule);
      await expect(row("Meadow").locator(".core-confirm")).toHaveCount(0);
      await capture("settings-restore");
      await question.getByRole("button", { name: cancel }).click();
      await expect(inRow("Orchard", text.restore)).toBeFocused();
      expect(await resolved()).toEqual([]);
      // The files changed again before the yes: asked again with what is there now.
      await inRow("Orchard", text.restore).click();
      await show(page, {
        state: states.stoppedAgain,
        outcome: "refused",
        quiet: true,
      });
      const yes = question.getByRole("button", {
        name: text.restore,
        exact: true,
      });
      await yes.click();
      await expect(question).toContainText(text.askRestoreAgain);
      await expect(question).toContainText(changedSkill);
      const answered = (pause: string) => ({
        account_id: claudeId,
        pause_id: pause,
        choice: "restore",
      });
      expect(await resolved()).toEqual([answered(pauses.first)]);
      await settle();
      // While one runs, a second press does nothing.
      await show(page, {
        state: states.restored,
        outcome: "resolved",
        hold: true,
        quiet: true,
      });
      await yes.click();
      await expect(yes).toBeDisabled();
      await yes.dispatchEvent("click");
      await show(page, { hold: false });
      await expect(row("Orchard")).toContainText(text.state.current);
      await expect(row("Orchard")).toBeFocused();
      await expect(question).toHaveCount(0);
      // The other account was never asked about and never written.
      await expect(inRow("Meadow", text.restore)).toBeVisible();
      expect(await resolved()).toEqual([
        answered(pauses.first),
        answered(pauses.again),
      ]);
      // One failed account runs again; the other keeps its own button.
      await show(page, { state: states.retried, quiet: true });
      await inRow("Greenhouse", text.retry).click();
      await expect(row("Greenhouse")).toContainText(text.state.applying);
      await expect(row("Greenhouse")).toBeFocused();
      await expect(inRow("Cellar", text.retry)).toBeVisible();
      expect((await asked(page, "account.own_skills.set")).at(-1)).toEqual({
        action: "retry",
        account_id: codexId,
      });
      // An entry adehq never opens has to go first: no button for it.
      await show(page, { state: states.blocked });
      await expect(row("Meadow")).toContainText(text.removeFirst);
      await expect(row("Meadow").getByRole("button")).toHaveCount(0);
      await settle();

      // The folder is gone: the accounts keep the copy, nothing to look at.
      await show(page, { state: states.gone });
      await expect(block.locator('[data-folder="gone"]')).toBeVisible();
      await expect(button(text.review)).toHaveCount(0);
      await settle();

      // A folder that cannot be used is named, with the reason.
      await show(page, {
        pick: clientFolder,
        refuse: { state: "own_skills_refused", reason: "client_home" },
      });
      await button(text.chooseOther).click();
      await expect(block.getByRole("alert")).toHaveText(
        `${text.refusedFolder} ${clientFolder} ${text.refusedWhy} ${text.refused.client_home}`,
      );
      await expect(block.locator('[data-folder="gone"]')).toBeVisible();
      await capture("settings-refused");

      // Windows: said plainly, with nothing to press.
      await show(page, { state: states.windows });
      await expect(block.getByText(text.unavailable)).toBeVisible();
      await expect(block.getByRole("button")).toHaveCount(0);
      await settle();

      // A long list: twelve plain names, and the rest on request.
      await show(page, { state: states.first, review: many, refuse: null });
      await button(text.choose).click();
      await expect(review.getByRole("heading", { level: 6 })).toHaveText([
        text.kinds.skill(25),
        text.kinds.rule(1),
      ]);
      await expect(names("skill")).toHaveCount(13);
      await expect(names("skill").first()).toHaveText("zest");
      const all = button(list.showAll(25));
      await expect(all).toHaveAttribute("aria-expanded", "false");
      await capture("review-many-closed");
      await all.click();
      await expect(names("skill")).toHaveCount(25);
      await expect(button(list.showFewer)).toHaveAttribute(
        "aria-expanded",
        "true",
      );
      await capture("review-many-opened");
    });
  }
}

/** One language and one width: these cases are about order, not looks. */
const text = catalogs.en.accounts.own;
const cancel = catalogs.en.accounts.cancel;

test("An older read does not undo a decision, and the question waits for its answer", async ({
  page,
}) => {
  const block = await open(page, "en", 1200, "ok");
  const reads = async () =>
    (await asked(page, "account.own_skills.get")).length;
  const button = (name: string) =>
    block.getByRole("button", { name, exact: true });
  await show(page, { state: states.changed });
  await button(text.turnOff).click();
  const question = block.locator(".core-confirm");
  await show(page, { hold: true, quiet: true });
  await question.getByRole("button", { name: text.turnOff }).click();
  await expect(question.getByRole("button", { name: cancel })).toBeDisabled();
  // An event asks for the state while the decision is under way.
  const before = await reads();
  await show(page, { late: true, state: states.changed });
  await expect.poll(reads).toBeGreaterThan(before);
  const during = await reads();
  await show(page, { hold: false, state: states.off, quiet: true });
  await expect(button(text.again)).toBeVisible();
  // The state is read once more after the reply; the older answer comes last.
  await expect.poll(reads).toBeGreaterThan(during);
  await show(page, { late: false });
  await drawn(page);
  await expect(button(text.again)).toBeVisible();
  await expect(button(text.turnOff)).toHaveCount(0);
});

test("An edit in the person's own folder shows when they come back or look again", async ({
  page,
}) => {
  const block = await open(page, "en", 1200, "ok");
  await show(page, { state: states.copied });
  await expect(block.locator('[data-folder="same"]')).toBeVisible();
  await show(page, { state: states.changed, quiet: true });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(block.locator('[data-folder="changed"]')).toBeVisible();
  await show(page, { state: states.gone, quiet: true });
  await page
    .getByRole("button", { name: catalogs.en.accounts.detect, exact: true })
    .click();
  await expect(block.locator('[data-folder="gone"]')).toBeVisible();
  expect(await asked(page, "account.own_skills.set")).toEqual([]);
});

test("The keyboard follows a question and a review, and comes back", async ({
  page,
}) => {
  const block = await open(page, "en", 1200, "ok");
  await show(page, { state: states.changed, review: difference });
  const button = (name: string) =>
    block.getByRole("button", { name, exact: true });
  const question = block.locator(".core-confirm");
  await button(text.turnOff).press("Enter");
  await expect(question).toBeFocused();
  await expect(question).toHaveAccessibleDescription(
    `${text.askOff} ${text.waits}`,
  );
  await question.getByRole("button", { name: cancel }).press("Enter");
  await expect(question).toHaveCount(0);
  await expect(button(text.turnOff)).toBeFocused();

  const review = block.locator(".own-skills-review");
  await button(text.review).press("Enter");
  await expect(review).toBeFocused();
  await review.getByRole("button", { name: cancel }).press("Enter");
  await expect(button(text.review)).toBeFocused();

  // The button that asked is gone after the yes: the first one in its place.
  await button(text.turnOff).press("Enter");
  await show(page, { state: states.off, quiet: true });
  await question.getByRole("button", { name: text.turnOff }).press("Enter");
  await expect(button(text.again)).toBeFocused();
});

test("The keyboard stays in the section when an account's row goes", async ({
  page,
}) => {
  const block = await open(page, "en", 1200, "ok");
  const rows = block.locator(".own-skills-accounts > li");
  // Switched off, and one account still has changed files.
  await show(page, {
    state: {
      ...states.off,
      accounts: own(paused(pauses.first, [changedRule]), {}),
    },
  });
  await expect(rows).toHaveCount(1);
  await rows.getByRole("button").press("Enter");
  const question = rows.locator(".core-confirm");
  await expect(question).toBeFocused();
  await show(page, { hold: true, quiet: true });
  const yes = question.getByRole("button", { name: text.restore, exact: true });
  await yes.press("Enter");
  await expect(yes).toBeDisabled();
  await drawn(page);
  await show(page, { state: states.off, hold: false, quiet: true });
  await expect(rows).toHaveCount(0);
  await expect(
    block.getByRole("button", { name: text.again, exact: true }),
  ).toBeFocused();

  // With another row left, that one is next.
  await show(page, { state: { ...states.off, accounts: own(failed) } });
  await expect(rows).toHaveCount(2);
  await show(page, {
    state: { ...states.off, accounts: own({}, failed) },
    quiet: true,
  });
  await rows.first().getByRole("button").press("Enter");
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText("Greenhouse");
  await expect(rows).toBeFocused();
});

test("A folder refused at the last moment closes its review", async ({
  page,
}) => {
  const block = await open(page, "en", 1200, "ok");
  const button = (name: string) =>
    block.getByRole("button", { name, exact: true });
  await button(text.choose).click();
  const review = block.locator(".own-skills-review");
  await expect(review).toBeVisible();
  await show(page, {
    refuse: { state: "own_skills_refused", reason: "gone" },
  });
  await button(text.copy).click();
  await expect(review).toHaveCount(0);
  await expect(block.getByRole("alert")).toHaveText(
    `${text.refusedFolder} ${folder} ${text.refusedWhy} ${text.refused.gone}`,
  );
  await expect(button(text.copy)).toHaveCount(0);
  await expect(button(text.choose)).toBeFocused();
});

test("An older core without these calls shows no block", async ({ page }) => {
  const block = await open(page, "en", 1440, "unknown_op");
  await expect
    .poll(async () => (await asked(page, "account.own_skills.get")).length)
    .toBeGreaterThan(0);
  // The refusal is in the page already; it is drawn by the next frame.
  await drawn(page);
  await expect(block).toHaveCount(0);
  // The same page shows it once the core knows the call.
  await show(page, { state: states.first, reading: "ok" });
  await expect(block).toBeVisible();
});

// ADE-483: a check of a found Codex folder starts Codex, which writes there.
// The screen says so before any check, once for the client's folders.
for (const language of ["ru", "en"] as const) {
  const found = catalogs[language].accounts.found;
  for (const width of [390, 1440]) {
    test(`Found folders say what a check writes, ${language} ${width}`, async ({
      page,
    }, info) => {
      const candidate = (
        client: Common_AccountHomeCandidate["client"],
        path: string,
      ): Common_AccountHomeCandidate => ({
        client,
        path,
        found_by: "scan",
        exists: true,
        account_id: null,
        generator: null,
      });
      await open(page, language, width, "ok", [
        candidate("claude_code", "/home/user/.claude-second"),
        candidate("codex", "/home/user/.codex-second"),
        candidate("codex", "/home/user/.codex-third"),
      ]);
      const line = page
        .locator(".accounts-found-note")
        .getByText(found.codexWritesAll, { exact: true });
      await expect(line).toHaveCount(0);
      await page
        .getByRole("button", { name: found.toggle(1), exact: true })
        .click();
      // Claude Code writes nothing there on a check.
      await expect(page.locator(".accounts-found-note")).toHaveCount(0);
      await page
        .getByRole("button", { name: found.toggle(2), exact: true })
        .click();
      await expect(line).toHaveCount(1);
      await line.scrollIntoViewIfNeeded();
      await expect(line).toBeInViewport({ ratio: 1 });
      for (const path of [
        "/home/user/.codex-second",
        "/home/user/.codex-third",
      ])
        await expect(
          page.getByRole("button", {
            name: found.checkLabel(path),
            exact: true,
          }),
        ).toHaveAccessibleDescription(found.codexWritesAll);
      expect(await asked(page, "account.probe_home")).toEqual([]);
      await shot(page, {
        path: info.outputPath(`ade-483-found-folders-${language}-${width}.png`),
        animations: "disabled",
      });
    });
  }
}
