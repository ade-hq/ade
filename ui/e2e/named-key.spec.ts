// ADE-1034: what the tab says while the program of an agent names a key in the place of the subscription,
// and of an agent that adehq did not start for one. When a start is held is in the core's cases.
import { expect, test, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type {
  Common_Account,
  Common_RoleRecovery,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  changeAccount,
  mainAccount,
  publishTerminal,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const catalogs = { ru, en };
type Language = keyof typeof catalogs;

const source = terminals.find((item) => item.id === workerTerminal)!;
const works: Common_Terminal = {
  ...source,
  agent: { ...source.agent!, state: "running", state_since: ago(5) },
};
const NAMED = ago(10);
const EARLIER = ago(20);
const held: Common_Terminal = {
  ...source,
  state: "exited",
  exit: {
    status: { kind: "unix_code", code: 0 },
    reason: "closed",
    forced: false,
    at: ago(10),
  },
  agent: {
    ...source.agent!,
    state: "ended",
    state_since: ago(10),
    last_error: "payer_key",
    key_named_at: NAMED,
    key_account_id: mainAccount,
    session: {
      ...source.agent!.session,
      verification: "verified",
      resumable: true,
    },
  },
};

/** The recovery after a reset that met the key. */
const gaveUp: Common_RoleRecovery = {
  on_reboot: true,
  on_reset: true,
  on_crash: true,
  pm_role_id: null,
  authority: "ade",
  revision: 1,
  duty_role_id: null,
  state: "idle",
  cause: null,
  attempts: 1,
  waiting: null,
  next_check_at: null,
  deadline_at: null,
  last: {
    outcome: "failed",
    cause: "reset",
    reason: "billing_route",
    at: ago(5),
  },
};

const own = accounts.find((item) => item.id === mainAccount)!;
const other = accounts.find(
  (item) => item.id !== mainAccount && item.client === own.client,
)!;
const account = (
  method: string,
  checked_at: string,
  kind: Common_Account["kind"] = "subscription",
  of = own,
): Common_Account => ({
  ...of,
  kind,
  overage: "none",
  sign_in: { ...of.sign_in, state: "signed_in", method, checked_at },
});

async function opensTheTab(
  page: Page,
  view: { width: number; height: number; language: Language },
  terminal: Common_Terminal,
  shown: Common_Account,
  recovery?: Common_RoleRecovery,
) {
  await page.setViewportSize({ width: view.width, height: view.height });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    view.language,
  );
  const setup = nothingWaits();
  setup.waiting.terminals = [terminal];
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    accounts: accounts.map((item) => (item.id === shown.id ? shown : item)),
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: terminal.agent!.state,
            control: { ...role.control!, launch: null },
          }
        : role,
    ),
    ...(recovery ? { recovery: { [workerRole]: recovery } } : {}),
    ...setup,
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  return page.locator(".project-panel-terminals");
}

/** The words stand in the tab once, whole and in sight. A short window has them in the line of its warnings. */
async function stands(tab: ReturnType<Page["locator"]>, words: string) {
  const line = tab
    .locator("[data-named-key], .role-warning > span")
    .filter({ visible: true });
  await expect(line).toHaveText([words]);
  await expect(line).toBeInViewport({ ratio: 1 });
  expect(
    await line.evaluate(
      (element) =>
        element.scrollWidth <= element.clientWidth &&
        element.scrollHeight <= element.clientHeight,
    ),
    "the words are cut",
  ).toBe(true);
}

for (const [width, height] of [
  [390, 844],
  [1440, 900],
  // A short window, whose header keeps to one line.
  [800, 640],
] as const)
  for (const language of ["ru", "en"] as const) {
    const view = { width, height, language };
    const size = `${String(width)}x${String(height)}`;
    const text = catalogs[language].terminal.role;
    const frame = (page: Page, path: string) =>
      shot(page, { path, animations: "disabled" });

    test(
      `the line of a working agent comes with the key and goes with the plan, ${language}, ${size}`,
      { tag: "@webkit" },
      async ({ page }, info) => {
        const words = text.keyReported("Claude Code");
        const tab = await opensTheTab(
          page,
          view,
          works,
          account("claude.ai", ago(30)),
        );
        const stop = tab.getByRole("button", { name: text.stop, exact: true });
        await expect(stop).toBeInViewport({ ratio: 1 });
        await expect(tab.getByText(words)).toHaveCount(0);

        await changeAccount(page, account("api_key", ago(1)));
        await stands(tab, words);
        await expect(stop).toBeEnabled();
        await expect(stop).toBeInViewport({ ratio: 1 });
        await frame(
          page,
          info.outputPath(`ade-1034-reported-${language}-${size}.png`),
        );

        await changeAccount(page, account("claude.ai", ago(0)));
        await expect(tab.getByText(words)).toHaveCount(0);
      },
    );

    test(
      `a held agent says when the key was named, and that the plan is back only after a newer check, ${language}, ${size}`,
      { tag: "@webkit" },
      async ({ page }, info) => {
        const then = text.heldByKey(NAMED);
        const tab = await opensTheTab(
          page,
          view,
          held,
          account("api_key", NAMED),
        );
        await stands(tab, `${then} ${text.startByKey}`);
        await frame(
          page,
          info.outputPath(`ade-1034-held-${language}-${size}.png`),
        );

        // The account shows no key, and no newer check has said so. The tab's own event comes after the
        // account's, so its time in the words says that the page has heard of both.
        await changeAccount(page, account("claude.ai", ago(30)));
        await publishTerminal(page, {
          ...held,
          agent: { ...held.agent!, key_named_at: EARLIER },
        });
        const first = text.heldByKey(EARLIER);
        expect(first).not.toBe(then);
        await stands(tab, `${first} ${text.startByKey}`);

        await changeAccount(page, account("claude.ai", ago(1)));
        await stands(tab, `${first} ${text.planAgain}`);
        await frame(
          page,
          info.outputPath(`ade-1034-again-${language}-${size}.png`),
        );
      },
    );
  }

// The recovery's own reason asks for a press, which the key would pay for. So the key is the one reason.
for (const [width, height] of [
  [390, 844],
  [800, 640],
] as const)
  for (const language of ["ru", "en"] as const) {
    const size = `${String(width)}x${String(height)}`;
    test(
      `an agent whose recovery ended by the key has one reason, ${language}, ${size}`,
      { tag: "@webkit" },
      async ({ page }, info) => {
        const text = catalogs[language].terminal.role;
        const then = text.heldByKey(NAMED);
        const tab = await opensTheTab(
          page,
          { width, height, language },
          held,
          account("api_key", NAMED),
          gaveUp,
        );
        const reasons = tab
          .locator(
            "[data-comes-back-note], [data-named-key], .restore-tab-note, .role-warning > *",
          )
          .filter({ visible: true });
        const one = async (line: string) => {
          await stands(tab, line);
          // A short window counts the reasons that it has no room for in a second element.
          await expect(reasons, "one reason and no other").toHaveCount(1);
        };
        await one(`${then} ${text.startByKey}`);
        await shot(page, {
          path: info.outputPath(`ade-1034-recovery-${language}-${size}.png`),
          animations: "disabled",
        });

        await changeAccount(page, account("claude.ai", ago(1)));
        await one(`${then} ${text.planAgain}`);
        await shot(page, {
          path: info.outputPath(
            `ade-1034-recovery-again-${language}-${size}.png`,
          ),
          animations: "disabled",
        });
      },
    );
  }

test(
  "an account that the person registered with a key gets no line",
  { tag: "@chromium" },
  async ({ page }) => {
    const text = ru.terminal.role;
    const tab = await opensTheTab(
      page,
      { width: 390, height: 844, language: "ru" },
      works,
      account("api_key", ago(1), "api_key"),
    );
    await expect(
      tab.getByRole("button", { name: text.stop, exact: true }),
    ).toBeVisible();
    await expect(tab.getByText(text.keyReported("Claude Code"))).toHaveCount(0);
    // The page does hear of the account: as a subscription it has the line.
    await changeAccount(page, account("api_key", ago(1)));
    await stands(tab, text.keyReported("Claude Code"));
  },
);

test(
  "a held start on another account takes no word of the agent's own one",
  { tag: "@chromium" },
  async ({ page }) => {
    const text = ru.terminal.role;
    const then = text.heldByKey(NAMED);
    const tab = await opensTheTab(
      page,
      { width: 390, height: 844, language: "ru" },
      { ...held, agent: { ...held.agent!, key_account_id: other.id } },
      account("api_key", NAMED, "subscription", other),
    );
    await stands(tab, `${then} ${text.startByKey}`);
    // The agent's own account names the subscription at a newer check. The tab's own event comes
    // after it, so its time in the words says that the page has heard of both.
    await changeAccount(page, account("claude.ai", ago(1)));
    await publishTerminal(page, {
      ...held,
      agent: {
        ...held.agent!,
        key_named_at: EARLIER,
        key_account_id: other.id,
      },
    });
    await stands(tab, `${text.heldByKey(EARLIER)} ${text.startByKey}`);

    await changeAccount(
      page,
      account("claude.ai", ago(1), "subscription", other),
    );
    await stands(tab, `${text.heldByKey(EARLIER)} ${text.planAgain}`);
  },
);
