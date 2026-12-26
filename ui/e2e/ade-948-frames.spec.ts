import { expect, test } from "@playwright/test";
import type { Common_AdapterRole } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentRole,
  leadRole,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
} from "./support/control-core";
import { addSteps, changeSteps } from "./support/strictness-core";
import { nothingWaits } from "./support/waiting-core";

const copies = {
  ru: {
    title: "Строгость",
    usual: "Обычно",
    lead: "Руководитель проекта",
    worker: "Разработчик",
    solo: "Агент",
    reviewer: "Ревьюер",
    singleTurn: "сейчас работает по прежней строгости. Новая начнёт действовать после текущего хода.",
    turn: "сейчас работают по прежней строгости. Новая начнёт действовать после текущего хода.",
    wait: "узнает о новой строгости, когда снова начнёт работу.",
    restart: "работает по прежней строгости. Перезапустите агента или напишите ему о новой.",
  },
  en: {
    title: "Strictness",
    usual: "Usual",
    lead: "Project Lead",
    worker: "Developer",
    solo: "Agent",
    reviewer: "Reviewer",
    singleTurn: "is working by the previous strictness. The new one applies after the current turn.",
    turn: "are working by the previous strictness. The new one applies after the current turn.",
    wait: "will learn about the new strictness when it starts working again.",
    restart: "still works by the previous strictness. Restart the agent or tell it about the new one.",
  },
};

const reviewerRole = "01900000-0000-7000-8000-000000000948";

const step = {
  branch: null,
  strictness: {
    step: "usual",
    by: { kind: "core" },
    at: "2026-12-24T15:48:00.000Z",
  },
  one_maker: false,
} as const;

for (const language of ["ru", "en"] as const) {
  for (const width of [390, 800]) {
    test(`strictness frames ${language} ${width}`, async ({ page }, info) => {
      const text = copies[language];
      await page.setViewportSize({ width, height: width === 390 ? 844 : 600 });
      await page.addInitScript(
        (locale) => localStorage.setItem("ade.ui.language.v1", locale),
        language,
      );
      const reading = {
        places: [step],
        makers: ["anthropic", "openai"] as const,
      };
      const read = { ...reading, makers: [...reading.makers] };
      const teamRead = { ...read, unread: [leadRole, workerRole, reviewerRole] };
      const soloRead = { ...read, unread: [agentRole] };
      const ofRoles = roles.flatMap((role): Common_AdapterRole[] => {
        if (role.id === leadRole)
          return [
            { ...role, title: text.lead, state: "running" },
            { ...role, id: reviewerRole, key: "reviewer", title: text.reviewer, client: "codex", state: "waiting_input" },
          ];
        if (role.id === workerRole)
          return [{ ...role, title: text.worker, state: "running" }];
        if (role.id === agentRole)
          return [{ ...role, title: text.solo, client: "antigravity", state: "waiting_input" }];
        return [role];
      });
      const ofTerminals = terminals.map((tab) => {
        if (tab.agent?.role_id === workerRole)
          return { ...tab, agent: { ...tab.agent, state: "running" as const } };
        if (tab.agent?.role_id === agentRole)
          return {
            ...tab,
            agent: {
              ...tab.agent,
              client: "antigravity" as const,
              session: { ...tab.agent.session, client: "antigravity" as const },
              state: "waiting_input" as const,
            },
          };
        return tab;
      });
      await addSteps(page, read, ["main"], { [singleId]: soloRead });
      const { waiting, approvals } = nothingWaits();
      await addControlCore(page, {
        available: true,
        waiting: { ...waiting, terminals: ofTerminals },
        approvals,
        roles: ofRoles,
        sessions: [],
        consents: [],
        ci: { state: "connect_github" },
      });
      const card = page.getByRole("region", { name: text.title, exact: true });
      const toggle = card.getByRole("button", { name: text.title, exact: true });
      const choices = card.getByRole("combobox", { name: text.title, exact: true });
      const capture = async (name: string) => {
        await card.scrollIntoViewIfNeeded();
        await page.evaluate(() => document.fonts.ready);
        expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
        await shot(page, { animations: "disabled", path: info.outputPath(`${language}-${width}-${name}.png`) });
      };
      await page.goto(`/?project=${teamId}`);
      await expect(choices).toHaveText(text.usual);
      await changeSteps(page, teamId, teamRead);
      await expect(card.locator(".ov-row-summary")).not.toContainText(/не зна|know yet/i);
      await toggle.click({ position: { x: 24, y: 24 } });
      await expect(card.getByText(`${text.lead}, ${text.worker} ${text.turn} ${text.reviewer} ${text.wait}`, { exact: true })).toBeVisible();
      await toggle.click({ position: { x: 24, y: 24 } });
      await capture("closed");
      await toggle.click({ position: { x: 24, y: 24 } });
      await capture("combined");

      await changeSteps(page, teamId, { ...read, unread: [leadRole] });
      await expect(card.getByText(`${text.lead} ${text.singleTurn}`, { exact: true })).toBeVisible();
      await capture("working");

      await changeSteps(page, teamId, { ...read, unread: [reviewerRole] });
      await expect(card.getByText(`${text.reviewer} ${text.wait}`, { exact: true })).toBeVisible();
      await capture("idle");

      // Switch to an idle Antigravity single agent, with its own delivery wording.
      await page.goto(`/?project=${singleId}`);
      await expect(choices).toHaveText(text.usual);
      await toggle.click({ position: { x: 24, y: 24 } });
      await expect(card.getByText(`${text.solo} ${text.restart}`, { exact: true })).toBeVisible();
      await capture("single");
    });
  }
}
