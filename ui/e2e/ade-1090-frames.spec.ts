import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  mainAccount,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  releaseAnswers,
} from "./support/late-answer";

const unreadable = "handover_transcript_unavailable";
const longTitle = "Разработчик платёжного шлюза и сопровождения переводов";
const newStart = "Запустить с новой сессией";
const account = {
  ...accounts.find(({ id }) => id === mainAccount)!,
  overage: "none" as const,
};

async function openStoppedRole(
  page: Page,
  resumable: boolean,
  reason: typeof unreadable | "sign_in",
  options: {
    roster?: boolean;
    managed?: boolean;
    width?: number;
    language?: "ru" | "en";
  } = {},
) {
  await page.setViewportSize({ width: options.width ?? 1200, height: 1100 });
  await page.addInitScript(
    (language) => localStorage.setItem("ade.ui.language.v1", language),
    options.language ?? "ru",
  );
  const source = {
    ...terminals[0]!,
    ...(options.roster && { title: longTitle, title_user: longTitle }),
  };
  const stateSince = ago(2);
  const agent = {
    ...source.agent!,
    state: "ended" as const,
    state_since: stateSince,
    notes: options.managed
      ? ["managed_dialogue" as const]
      : source.agent!.notes,
    session: {
      ...source.agent!.session,
      verification: "verified" as const,
      resumable,
    },
  };
  if (!options.roster) await addLateAnswers(page, "account.resolve");
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    launches: options.managed
      ? ["package_unavailable", "started"]
      : ["started"],
    terminals: [
      {
        ...source,
        agent,
        state: "exited",
        exit: {
          reason: "core_stop",
          status: { kind: "unix_code", code: 0 },
          forced: false,
          at: stateSince,
        },
      },
    ],
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            title: source.title,
            state: agent.state,
            session: agent.session,
            control: {
              ...role.control!,
              started_by: { kind: "owner" },
              launch: {
                state: "exited",
                generation: source.generation,
                spawned_at: ago(10),
                at: stateSince,
              },
            },
          }
        : role,
    ),
    dialogueTurn: null,
    dialogueItems: [],
    recovery: {
      [workerRole]: {
        on_reboot: true,
        on_reset: false,
        on_crash: false,
        pm_role_id: null,
        authority: "ade",
        revision: 1,
        duty_role_id: null,
        state: "idle",
        cause: null,
        attempts: 0,
        waiting: null,
        next_check_at: null,
        deadline_at: null,
        last: { outcome: "failed", cause: "reboot", reason, at: ago(1) },
      },
    },
  });
  await page.goto(
    options.roster
      ? `/?project=${teamId}&tab=agents`
      : `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  if (options.roster) return;
  await answerIsLate(page);
  await answerWith(page, "account.resolve", {
    binding: source.accounts![0],
    account,
  });
  await releaseAnswers(page);
}

for (const [view, language, width] of [
  ["managed", "ru", 390],
  ["dialogue", "ru", 390],
  ["managed", "en", 390],
  ["dialogue", "en", 390],
  ["managed", "ru", 1200],
] as const) {
  test(
    "ADE-1090 header frame " + view + " " + language + " " + width + " @webkit",
    async ({ page }, info) => {
      await openStoppedRole(page, true, unreadable, {
        width,
        managed: view === "managed",
        language,
      });
      const head = page.locator(".project-terminals > .terminal-head");
      if (view === "dialogue") await head.locator(".role-tab-dialog").click();
      await expect(page.locator("html")).toHaveAttribute("lang", language);
      await expect(page.locator(".role-view-dialogue")).toBeVisible();
      await expect(
        head.locator(".role-tab-lead").getByRole("button", {
          name: language === "ru" ? newStart : "Start with a new session",
          exact: true,
        }),
      ).toBeEnabled();
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(head, {
        path: info.outputPath(
          ["ade-1090-header", view, language, width].join("-") + ".png",
        ),
        animations: "disabled",
      });
    },
  );
}
