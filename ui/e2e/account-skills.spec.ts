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
  Common_OwnSkillsAccount,
  Common_OwnSkillsItem,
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

const never: State = {
  available: true,
  on: false,
  folder: null,
  folder_state: null,
  can_go_back: false,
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
  changed: { ...copied, folder_state: "changed", can_go_back: true },
  back: { ...copied, can_go_back: true, rules: 1 },
  off: { ...never, folder, can_go_back: true },
  gone: { ...copied, folder_state: "gone", can_go_back: true },
  waiting: {
    ...copied,
    can_go_back: true,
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
    accounts: own(
      {
        state: "paused",
        projection: {
          state: "paused",
          reason: "foreign_write",
          paths: ["/home/user/orchard-home/rules/fruit.md"],
          pause: {
            pause_id: "01a254bc-f780-7009-8009-448000000009",
            targets: [
              {
                path: "/home/user/orchard-home/rules/fruit.md",
                hash,
                refused: [],
                take_changes: false,
              },
            ],
          },
        },
      },
      {
        state: "failed",
        projection: { state: "failed", reason: "rulesync", paths: [] },
      },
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
const many: Review = {
  ...first,
  items: [
    item(long),
    ...Array.from({ length: 23 }, (_, index) =>
      item(`fruit-number-${index + 1}`),
    ),
    rule("fruit.md"),
  ],
};

type Setup = FixtureBuild & {
  accounts: Common_Account[];
  language: Language;
  epoch: string;
  at: string;
  folder: string;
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
    quiet?: boolean;
  }): void;
};

function coreBridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  let { state, review, reading } = setup;
  let refusal: object | null = null;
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
    "account.detect": () => ({ clients, candidates: [], scan_partial: false }),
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
      if (!next.state) return;
      state = next.state;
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
            return setup.folder;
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
            const answer = answers[frame.op];
            if (refusal && frame.op === "account.own_skills.preview")
              refuse(frame.id, "conflict", refusal);
            else if (reading !== "ok" && frame.op === "account.own_skills.get")
              refuse(frame.id, reading, {});
            else if (answer)
              send({
                t: "res",
                id: frame.id,
                ev,
                ok: true,
                result: answer(),
              });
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

async function open(
  page: Page,
  language: Language,
  width: number,
  reading: Reading,
) {
  await page.setViewportSize({ width, height: 960 });
  await addCoreBridge(page, coreBridge, {
    accounts,
    language,
    epoch,
    at,
    folder,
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

/** Words drawn on more than one line, which a reader sees as broken. */
const brokenWords = (block: Locator) =>
  block.evaluate((element) => {
    const broken: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode())
      for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
        const range = document.createRange();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const lines = new Set(
          Array.from(range.getClientRects(), ({ top }) => Math.round(top)),
        );
        if (lines.size > 1) broken.push(word[0]);
      }
    return broken;
  });

for (const language of ["ru", "en"] as const) {
  const text = catalogs[language].accounts.own;
  const cancel = catalogs[language].accounts.cancel;
  for (const width of [390, 1024, 1200, 1440]) {
    test(`Own skills and rules, ${language} ${width}`, async ({
      page,
    }, info) => {
      // One page through every state, with up to sixteen pictures.
      test.setTimeout(120_000);
      const block = await open(page, language, width, "internal");
      const button = (name: string) =>
        block.getByRole("button", { name, exact: true });
      /** The whole block in one picture: the window is made as tall as it needs. */
      const capture = async (name: string) => {
        await page.evaluate(() => document.fonts.ready);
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
        expect(await brokenWords(block)).toEqual([]);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBe(width);
        await shot(page, {
          path: info.outputPath(`ade-448-${name}-${language}-${width}.png`),
          animations: "disabled",
        });
      };

      // The state cannot be read: the screen says so and tries again on request.
      await expect(block.getByRole("alert")).toBeVisible();
      await expect(block.getByRole("button")).toHaveText([text.retry]);
      await capture("settings-unread");
      await show(page, { reading: "ok" });
      await button(text.retry).click();
      await expect(block.getByRole("alert")).toHaveCount(0);

      // The first yes: one folder, what is copied, what is not and why.
      await expect(block.getByText(text.lead)).toBeVisible();
      await capture("settings-first");
      await button(text.choose).click();
      const review = block.getByRole("group", { name: text.reviewTitle });
      const leftOut = review.locator('[data-list="left-out"] > li');
      await expect(leftOut).toHaveCount(first.left_out.length);
      const press = leftOut.filter({ hasText: "press" });
      await expect(press).toContainText(text.why.credential);
      await expect(press).toContainText("keys/id_press");
      await expect(leftOut.filter({ hasText: "bell" })).toContainText(
        text.why.hooks,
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
      await capture("review-first");
      await show(page, { state: states.copied, quiet: true });
      await button(text.copy).click();
      await expect(block.locator('[data-folder="same"]')).toBeVisible();
      await expect(review).toHaveCount(0);
      expect(await asked(page, "account.own_skills.set")).toEqual([
        { action: "apply", folder, hash },
      ]);
      await capture("settings-copied");

      // A changed folder: seen, looked at, and applied only then.
      await show(page, { state: states.changed, review: difference });
      await expect(block.locator('[data-folder="changed"]')).toBeVisible();
      await capture("settings-changed");
      await button(text.review).click();
      for (const line of [
        text.change.added(1),
        text.change.changed(1),
        text.change.removed(1),
        text.same(1),
      ])
        await expect(review.getByText(line, { exact: true })).toBeVisible();
      await capture("review-changed");
      // Agents are open: the change waits, and the screen names them.
      await show(page, { state: states.waiting, quiet: true });
      await button(text.apply).click();
      const rows = block.locator(".own-skills-accounts > li");
      await expect(rows.first()).toContainText("Apple counter");
      await expect(rows.first()).toContainText("Basket weaver");
      await expect(rows.first()).toContainText(text.unnamed);
      await expect(rows.last()).toContainText(text.outside("Codex"));
      await capture("settings-waiting");

      // Back to the version before, after a question.
      await button(text.back).click();
      const question = block.locator(".core-confirm");
      await expect(question).toContainText(text.askBack);
      await capture("settings-ask-back");
      await show(page, { state: states.back, quiet: true });
      await question.getByRole("button", { name: text.back }).click();
      await expect(question).toHaveCount(0);
      await expect(rows.first()).toContainText(text.state.current);
      await capture("settings-back");

      // Switching off, and the folder that is still remembered.
      await button(text.turnOff).click();
      await expect(question).toContainText(text.askOff);
      await question.getByRole("button", { name: cancel }).click();
      await button(text.turnOff).click();
      await capture("settings-ask-off");
      await show(page, { state: states.off, quiet: true });
      await question.getByRole("button", { name: text.turnOff }).click();
      await expect(button(text.again)).toBeVisible();
      await expect(rows).toHaveCount(0);
      await capture("settings-off");
      expect(
        (await asked(page, "account.own_skills.set")).map(
          ({ action }) => action,
        ),
      ).toEqual(["apply", "apply", "back", "off"]);

      // The folder is gone: the accounts keep the copy, nothing to look at.
      await show(page, { state: states.gone });
      await expect(block.locator('[data-folder="gone"]')).toBeVisible();
      await expect(button(text.review)).toHaveCount(0);
      await capture("settings-gone");

      // A copied file someone changed, and an account that could not be written.
      await show(page, { state: states.stopped });
      await expect(button(text.restore)).toBeVisible();
      await expect(button(text.retry)).toBeVisible();
      await capture("settings-stopped");

      // A folder that cannot be used says why.
      await show(page, {
        state: states.gone,
        refuse: { state: "own_skills_refused", reason: "client_home" },
      });
      await button(text.chooseOther).click();
      await expect(block.getByText(text.refused.client_home)).toBeVisible();
      await capture("settings-refused");

      // Windows: said plainly, with nothing to press.
      await show(page, { state: states.windows });
      await expect(block.getByText(text.unavailable)).toBeVisible();
      await expect(block.getByRole("button")).toHaveCount(0);
      await capture("settings-windows");

      if (width === 390 || width === 1440) {
        await show(page, { state: states.first, review: many, refuse: null });
        await button(text.choose).click();
        await expect(
          review.getByRole("heading", { name: text.copied(25), exact: true }),
        ).toBeVisible();
        await expect(review.getByText("fruit-number-23")).toBeVisible();
        await capture("review-many");
      }
    });
  }
}

test("An older core without these calls shows no block", async ({ page }) => {
  const block = await open(page, "en", 1440, "unknown_op");
  await expect
    .poll(async () => (await asked(page, "account.own_skills.get")).length)
    .toBeGreaterThan(0);
  // The refusal is in the page already; it is drawn by the next frame.
  await page.evaluate(
    () =>
      new Promise((done) =>
        requestAnimationFrame(() => requestAnimationFrame(done)),
      ),
  );
  await expect(block).toHaveCount(0);
  // The same page shows it once the core knows the call.
  await show(page, { state: states.first, reading: "ok" });
  await expect(block).toBeVisible();
});
