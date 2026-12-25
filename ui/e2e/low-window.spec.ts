import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";

async function openDialogue(page: Page, width: number, height: number) {
  const source = terminals.find((item) => item.id === workerTerminal);
  if (!source?.agent) throw new Error("Missing role fixture");
  await page.setViewportSize({ width, height });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [
      {
        ...source,
        agent: {
          ...source.agent,
          state: "waiting_input",
          notes: ["managed_dialogue"],
          session: {
            ...source.agent.session,
            verification: "verified",
            resumable: true,
          },
        },
      },
    ],
    dialogueTurn: null,
    dialogueItems: Array.from({ length: 10 }, (_, index) => ({
      kind: "message",
      role: index % 2 ? "assistant" : "user",
      text:
        index % 2
          ? `Проверка ${index + 1} завершена.`
          : "Проверь следующий раздел.",
      offset: index * 100,
      n: 0,
      at: ago(10 - index),
      truncated: false,
    })),
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  await expect(page.getByText("Проверка 10 завершена.")).toBeVisible();
  await expect(
    page.getByRole("textbox", { name: "Сообщение агенту" }),
  ).toBeVisible();
}

// why-widths: PM before frames at the phone, rail, section and wide layouts.
for (const [width, height] of [
  [390, 844],
  [800, 600],
  [1024, 768],
  [1200, 800],
  [1440, 900],
] as const) {
  test(`ADE-800 Russian managed Dialogue at ${width} @webkit`, async ({
    page,
  }, info) => {
    await openDialogue(page, width, height);
    await shot(page, {
      path: info.outputPath(`ade-800-ru-managed-${width}.png`),
      animations: "disabled",
    });
  });
}
