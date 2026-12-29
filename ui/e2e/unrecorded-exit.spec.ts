import { expect, test, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import type {
  Common_EndReason,
  Common_RoleRecovery,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  ahead,
  ago,
  controlRequests,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

const advice = {
  ru: "adehq закрылся и не успел записать, чем закончилась работа. Если агент остановился из-за лимита, adehq сам его не вернёт: проверьте лимиты и запустите агента.",
  en: "adehq closed before it could record how the work ended. If the agent had stopped at a limit, adehq will not bring it back: check the limits and start the agent.",
};
const resetAt = ahead(5);

async function openStopped(
  page: Page,
  reason: Common_EndReason,
  state: Common_RoleRecovery["state"] | "sign_in" | "absent",
  language: keyof typeof advice,
) {
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  const source = terminals[0]!;
  const at = ago(1);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    dialogueTurn: null,
    terminals: [
      {
        ...source,
        state: "lost",
        agent: { ...source.agent!, state: "ended", state_since: at },
        exit: { reason, at, forced: false, status: { kind: "unknown" } },
      },
    ],
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: "ended",
            control: {
              ...role.control!,
              launch: {
                state: "exited",
                generation: source.generation,
                spawned_at: ago(2),
                at,
              },
            },
          }
        : role,
    ),
    recovery:
      state === "absent"
        ? {}
        : {
            [workerRole]: {
              authority: "ade",
              revision: 1,
              on_reboot: false,
              on_reset: true,
              on_crash: false,
              pm_role_id: null,
              duty_role_id: null,
              state: state === "sign_in" ? "waiting" : state,
              cause: state === "idle" ? null : "reset",
              attempts: state === "starting" || state === "verifying" ? 1 : 0,
              waiting:
                state === "sign_in"
                  ? "sign_in"
                  : state === "waiting"
                    ? "limit"
                    : null,
              next_check_at: state === "waiting" ? resetAt : null,
              deadline_at: null,
              last: null,
            },
          },
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const card = page.locator(".stopped-role");
  await expect(card).toBeVisible();
  return card;
}

test("ADE-976 explains a lost crash exit only when no return is underway", async ({
  context,
}) => {
  const back = en.control.recovery.comesBack;
  for (const [reason, state, language, status] of [
    ["core_crash", "idle", "ru", null],
    ["core_crash", "idle", "en", null],
    ["core_crash", "waiting", "en", back.next(resetAt)],
    ["core_crash", "sign_in", "en", "Waiting for a sign-in to the account"],
    ["core_crash", "absent", "en", null],
    ["core_crash", "starting", "en", back.starting],
    ["core_crash", "verifying", "en", back.starting],
    ["reboot", "idle", "en", null],
  ] as const) {
    const page = await context.newPage();
    await test.step(`${reason} / ${state} / ${language}`, async () => {
      await page.setViewportSize({ width: 1200, height: 900 });
      const card = await openStopped(page, reason, state, language);
      if (status)
        await expect(
          page
            .locator(".role-tab-header")
            .getByText(status, { exact: true })
            .first(),
        ).toBeVisible();
      if (reason === "core_crash" && state === "idle") {
        await expect(card.getByRole("status")).toHaveText(
          language === "ru"
            ? "Агент завершился с ошибкой"
            : "Agent ended with an error",
        );
        await expect(card.locator(".stopped-role-note")).toHaveText(
          advice[language],
        );
      } else {
        await expect(card.locator(".stopped-role-note")).toHaveCount(0);
      }
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch" || op === "agent.start",
        ),
      ).toHaveLength(0);
    });
    await page.close();
  }
});

test(
  "ADE-976 Russian stopped card frames",
  { tag: "@webkit" },
  async ({ context }, info) => {
    for (const width of [390, 1200]) {
      const page = await context.newPage();
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const card = await openStopped(page, "core_crash", "idle", "ru");
      const note = card.getByText(advice.ru, { exact: true });
      await expect(note).toBeVisible();
      await note.scrollIntoViewIfNeeded();
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({
        path: info.outputPath(`ade-976-stopped-crash-ru-${width}.png`),
        animations: "disabled",
      });
      await page.close();
    }
  },
);
