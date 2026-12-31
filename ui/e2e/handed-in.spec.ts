// ADE-1208: a worker or a reviewer that handed in its work and was stopped says
// so in place of «Остановлен», and «Запустить» is quiet there
// (docs/contracts/tasks.md 2.8). The words of each outcome and of each language
// are in handed-in.test.ts.
import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import type {
  Common_HandedIn,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

const title = "Ревью сдано: нужны правки";
const quiet = "Если появится ещё работа, adehq запустит агента снова.";
const tabUrl = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;

const handed: Common_HandedIn = {
  purpose: "review",
  verdict: "changes",
  round: 2,
  at: ago(30),
};

/** The worker's tab, stopped by adehq unless `fields` say otherwise. */
function stopped(
  fields: Partial<Common_Terminal> = {},
  notes: NonNullable<Common_Terminal["agent"]>["notes"] = [],
): Common_Terminal {
  const source = terminals.find((item) => item.id === workerTerminal)!;
  return {
    ...source,
    state: "exited",
    exit: {
      reason: "closed",
      status: { kind: "unix_code", code: 0 },
      forced: false,
      at: ago(29),
    },
    agent: {
      ...source.agent!,
      state: "ended",
      state_since: ago(29),
      notes,
      session: { ...source.agent!.session, verification: "verified" },
    },
    ...fields,
  };
}

async function open(
  page: Page,
  tab: Common_Terminal,
  url = tabUrl,
  locale = "ru",
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    launches: ["started"],
    sessions: [],
    consents: [],
    dialogueTurn: null,
    terminals: [tab],
    // Started by the person, so its row stands by itself and has a start.
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: "ended",
            control: {
              ...role.control!,
              started_by: { kind: "owner" },
              launch: {
                state: "exited",
                generation: tab.generation,
                spawned_at: ago(40),
                at: ago(29),
              },
            },
          }
        : role,
    ),
  });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    locale,
  );
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

const card = (page: Page) => page.locator(".stopped-role");
const chip = (page: Page) => page.locator(".role-tab-header .role-tab-state");

test("@chromium the card, the header and both rosters name the hand-in", async ({
  page,
}) => {
  await open(page, stopped({ handed_in: handed }));
  await expect(card(page).locator("p[role=status]")).toHaveText(title);
  await expect(card(page).locator(".stopped-role-round")).toContainText(
    "Круг 2 · ",
  );
  await expect(card(page).locator(".stopped-role-note")).toHaveText(quiet);
  await expect(chip(page)).toHaveText(title);

  await page.goto(`/?project=${teamId}&tab=agents`);
  const row = page.locator(`[data-opener="roster:${workerTerminal}"]`);
  await expect(row.locator(".agent-state")).toHaveText(title);
  await expect(row.locator(".agent-row-round")).toContainText("Круг 2 · ");

  await page.goto("/?section=agents");
  const global = page.locator(
    `.global-roster .agent-row[data-role="${workerRole}"]`,
  );
  await expect(global.locator(".agent-state")).toHaveText(title);
  await expect(global.locator(".agent-row-round")).toContainText("Круг 2 · ");
});

test("@chromium a queued dispatch leaves the quiet line out", async ({
  page,
}) => {
  await open(
    page,
    stopped({ handed_in: { ...handed, dispatch_queued: true } }),
  );
  await expect(card(page).locator("p[role=status]")).toHaveText(title);
  await expect(card(page)).not.toContainText(quiet);
});

test("@chromium the input of a stopped dialogue asks for a start", async ({
  page,
}) => {
  await open(page, stopped({ handed_in: handed }, ["managed_dialogue"]));
  await expect(page.locator(".managed-composer .managed-status")).toContainText(
    "Чтобы написать агенту, запустите его.",
  );
  await expect(chip(page)).toHaveText(title);
});

test("@chromium the chip on a phone says the verdict alone", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, stopped({ handed_in: handed }));
  await expect(chip(page)).toHaveText("Нужны правки");
  await expect(chip(page)).toHaveAttribute("title", title);
  await expect(card(page).locator("p[role=status]")).toHaveText(title);
});

test("@webkit «Показать вывод» comes before a quiet «Запустить»", async ({
  page,
}) => {
  await open(page, stopped({ handed_in: handed }));
  const start = card(page).getByRole("button", {
    name: "Запустить",
    exact: true,
  });
  await expect(start).toHaveClass("quiet");
  await expect(card(page).getByRole("button").first()).toHaveText(
    "Показать вывод",
  );
  await page.goto(`/?project=${teamId}&tab=agents`);
  const row = page.locator(".roster-item").filter({
    has: page.locator(`[data-opener="roster:${workerTerminal}"]`),
  });
  await expect(
    row.locator(".roster-start .role-tab-action > button"),
  ).toHaveClass("quiet");
});

for (const [name, reason, code, said] of [
  ["a failure", "exited", 1, "Агент завершился с ошибкой"],
  ["a person's stop", "closed", 0, "Агент остановлен в "],
] as const) {
  test(`@webkit ${name} keeps «Остановлен» and a bright «Запустить»`, async ({
    page,
  }) => {
    await open(
      page,
      stopped({
        exit: {
          reason,
          status: { kind: "unix_code", code },
          forced: false,
          at: ago(29),
        },
      }),
    );
    await expect(card(page).locator("p[role=status]").first()).toContainText(
      said,
    );
    await expect(chip(page)).toHaveText("Остановлен");
    await expect(
      card(page).getByRole("button", { name: "Запустить", exact: true }),
    ).toHaveClass("primary");
  });
}

const views: [string, Common_Terminal][] = [
  ["approve", stopped({ handed_in: { ...handed, verdict: "approve" } })],
  ["changes", stopped({ handed_in: handed })],
  [
    "work",
    stopped({
      handed_in: { purpose: "work", result: "ready", round: 2, at: ago(30) },
    }),
  ],
  ["queued", stopped({ handed_in: { ...handed, dispatch_queued: true } })],
  [
    "failure",
    stopped({
      exit: {
        reason: "exited",
        status: { kind: "unix_code", code: 1 },
        forced: false,
        at: ago(29),
      },
    }),
  ],
  ["person", stopped()],
  ["started", stopped({ handed_in: handed })],
];
for (const locale of ["ru", "en"]) {
  for (const width of [390, 1024, 1200, 1440]) {
    for (const [name, terminal] of views) {
      test(
        `ADE-1208 frames ${name} ${locale} ${width}`,
        { tag: "@webkit" },
        async ({ page }, info) => {
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          await open(page, terminal, tabUrl, locale);
          await expect(card(page)).toBeVisible();
          const frame = async (place: string) => {
            await shot(page, {
              path: info.outputPath(
                `ade-1208-${name}-${place}-${locale}-${width}.png`,
              ),
              animations: "disabled",
              fullPage: true,
            });
          };
          if (name === "started") {
            await card(page)
              .getByRole("button", {
                name: locale === "ru" ? "Запустить" : "Start",
                exact: true,
              })
              .click();
            await expect(card(page)).toHaveCount(0);
            await frame("tab");
            return;
          }
          if (name === "queued")
            await expect(card(page).locator(".stopped-role-note")).toHaveCount(
              0,
            );
          await frame("tab");
          if (!["approve", "changes", "work"].includes(name)) return;
          await page.goto(`/?project=${teamId}&tab=agents`);
          await expect(
            page.locator(
              `[data-opener="roster:${workerTerminal}"] .agent-row-round`,
            ),
          ).toBeVisible();
          await frame("project");
          await page.goto("/?section=agents");
          await expect(
            page.locator(
              `.global-roster .agent-row[data-role="${workerRole}"] .agent-row-round`,
            ),
          ).toBeVisible();
          await frame("global");
        },
      );
    }
  }
}
