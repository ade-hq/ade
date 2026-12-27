// ADE-1004: what the person sees of an agent that waits, after adehq was opened again, until its
// client has said who pays. Which line stands when is in the core's cases. The core is the bridge of
// `control-core.ts`.
import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type {
  Common_Terminal,
  Session_RestoreEntry,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const catalogs = { ru, en };
const views = [{ width: 390, language: "ru" as "ru" | "en" }];

const source = terminals.find((item) => item.id === workerTerminal)!;
const stopped: Common_Terminal = {
  ...source,
  state: "exited",
  survivors: "none",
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
    session: {
      ...source.agent!.session,
      verification: "verified",
      resumable: true,
    },
    notes: [],
  },
};

const line = (
  state: "checking_payer" | "payer_silent" | "unavailable",
): Session_RestoreEntry => ({
  role_id: workerRole,
  project_id: teamId,
  terminal_id: workerTerminal,
  generation: stopped.generation,
  title: stopped.title,
  client: stopped.agent!.client,
  account_label: null,
  state,
  ...(state === "unavailable" ? { reason: "key" as const } : {}),
});

/**
 * The session of the third one is gone, so its button starts a new one and says no more than that. The
 * last one waits for nobody: a key pays on its account.
 */
const agents = [
  { state: "checking_payer", resumable: true },
  { state: "payer_silent", resumable: true },
  { state: "payer_silent", resumable: false },
  { state: "unavailable", resumable: true },
] as const;

for (const { width, language } of views)
  for (const { state, resumable } of agents)
    test(
      `the row of an agent that waits leads to its button, ${state}${resumable ? "" : ", no session"}`,
      { tag: "@webkit" },
      async ({ page }, info) => {
        const { windowClose: words, actions, terminal } = catalogs[language];
        const says =
          state === "checking_payer"
            ? words.checkingPayer
            : state === "payer_silent"
              ? words.payerSilent("Claude Code")
              : words.keyPays;
        const frame = (place: string) =>
          shot(page, {
            path: info.outputPath(
              `ade-1004-${state}${resumable ? "" : "-new"}-${place}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
          });
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await page.addInitScript(
          (value) => localStorage.setItem("ade.ui.language.v1", value),
          language,
        );
        const setup = nothingWaits();
        setup.waiting.terminals = [
          resumable
            ? stopped
            : {
                ...stopped,
                agent: {
                  ...stopped.agent!,
                  session: {
                    ...stopped.agent!.session,
                    verification: "unverified",
                    resumable: false,
                  },
                },
              },
        ];
        await addControlCore(page, {
          available: true,
          sessions: [],
          consents: [],
          roles: roles.map((role) =>
            role.id === workerRole
              ? {
                  ...role,
                  state: "ended" as const,
                  control: { ...role.control!, launch: null },
                }
              : role,
          ),
          restoreSummary: [line(state)],
          ...setup,
        });
        await page.goto("/?section=overview");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));

        const row = page
          .locator(".section-page .restore-summary")
          .getByRole("link")
          .filter({ hasText: says });
        await expect(row).toBeVisible();
        await frame("row");

        await row.click();
        const tab = page.locator(".project-panel-terminals");
        await expect(
          tab.locator(".restore-tab-note").getByText(says, { exact: true }),
        ).toBeVisible();
        const button = tab.getByRole("button", {
          name:
            resumable && state !== "unavailable"
              ? actions.labels.roleResume
              : terminal.role.start,
          exact: true,
        });
        await expect(button).toBeEnabled();
        await expect(button).toBeInViewport({ ratio: 1 });
        await frame("tab");
      },
    );
