import { expect, test } from "@playwright/test";
import {
  accounts,
  addControlCore,
  ago,
  singleId,
} from "./support/control-core";

const programs = [
  { client: "claude_code", program: "claude", name: "Claude Code" },
  { client: "codex", program: "codex", name: "Codex" },
  { client: "qwen_code", program: "qwen", name: "Qwen Code" },
  { client: "antigravity", program: "agy", name: "Antigravity" },
  { client: "open_code2", program: "opencode2", name: "OpenCode 2" },
] as const;

test("@webkit the five agent launch rows fit on a phone", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "en"),
  );
  await addControlCore(page, {
    terminalAgentLaunch: true,
    available: false,
    approvals: [],
    consents: [],
    sessions: [],
    roles: [],
    terminals: [],
    accounts: programs.map(({ client, name }, index) => ({
      ...accounts[0]!,
      id: `01a254bc-f780-7004-8004-5eed0000100${index}`,
      client,
      label: `${name} test account`,
      is_default: true,
      overage: "none",
    })),
    clients: programs.map(({ client, program }) => ({
      client,
      installed: true,
      program: `/fixture/bin/${program}`,
      version: null,
      home_variable: null,
      default_home: `/fixture/${program}`,
      multi_account: client !== "antigravity",
      checked_at: ago(0),
    })),
  });
  await page.goto(`/?project=${singleId}&tab=terminals`);
  await page.getByRole("button", { name: "Terminal with an agent" }).click();
  const menu = page.getByRole("group", { name: "Terminal with an agent" });
  await expect(
    menu.getByRole("button", { name: "Start OpenCode 2 as a separate agent" }),
  ).toBeVisible();
  for (const { name } of programs) {
    await expect(
      menu.getByRole("button", {
        name: `Start ${name} as a separate agent`,
        exact: true,
      }),
    ).toBeInViewport({ ratio: 1 });
  }
  await expect(
    menu.getByRole("button", { name: "Build a team", exact: true }),
  ).toBeInViewport({ ratio: 1 });
});
