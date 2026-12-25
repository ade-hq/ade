import { shot } from "./support/core-build";
import { expect, test } from "@playwright/test";
import {
  addControlCore,
  roles,
  singleId,
  terminals,
} from "./support/control-core";

for (const [width, english] of [
  [390, false],
  [1024, false],
  [1200, false],
  [1440, false],
  [1440, true],
] as const) {
  test.describe(`@webkit local stopped tab ${width} ${english ? "en" : "ru"}`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 960 },
      locale: english ? "en-US" : "ru-RU",
      hasTouch: width === 390,
      isMobile: width === 390,
    });
    test("server stopped", async ({ page }, info) => {
      const tab = terminals.find((item) => item.project_id === singleId)!;
      const role = roles.find((item) => item.project_id === singleId)!;
      const session = {
        ...tab.agent!.session,
        client: "open_code2" as const,
        id: "ses_fixture",
        verification: "verified" as const,
        resumable: true,
      };
      const agent = {
        ...tab.agent!,
        client: session.client,
        model: "ade-local/work",
        effort: null,
        state: "ended" as const,
        session,
        last_error: "local_server",
      };
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [],
        launches: ["local_server"],
        dialogueTurn: null,
        dialogueRead: {
          state: "available",
          client: session.client,
          generation: tab.generation,
          session_id: session.id,
          start: 0,
          end: 100,
          size: 100,
          older: false,
          more: false,
          items: [
            {
              kind: "message",
              offset: 0,
              n: 1,
              role: "user",
              text: english
                ? "Check the links on the home page."
                : "Проверь ссылки на главной странице.",
              truncated: false,
            },
          ],
        },
        roles: [
          {
            ...role,
            control: { ...role.control!, launch: null },
            client: agent.client,
            model: agent.model,
            effort: null,
            state: agent.state,
            session,
            local: {
              address: "http://nas:11434/v1",
              model: "work",
              context: 24000,
            },
          },
        ],
        terminals: [{ ...tab, state: "exited", agent, accounts: [] }],
      });
      await page.goto(`/?project=${singleId}&tab=terminals&terminal=${tab.id}`);
      const source = page.locator(".terminal-head .role-tab-local");
      await expect(source.getByRole("alert")).toBeVisible();
      await expect(source).toHaveText(/work\s+(Контекст|Context)/, {
        useInnerText: true,
      });
      if (width === 390) {
        const head = await page.locator(".terminal-head").boundingBox();
        const facts = await source.boundingBox();
        expect(facts!.width).toBeGreaterThan(head!.width * 0.9);
      }
      await expect(page.locator("[data-launch=unverified]")).toHaveCount(0);
      if (width === 1440) {
        await expect(
          page.getByText(
            english
              ? "Check the links on the home page."
              : "Проверь ссылки на главной странице.",
          ),
        ).toBeVisible();
      }
      await page.evaluate(() => document.fonts.ready);
      await source.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(
          `local-tab-${width}-${english ? "en" : "ru"}.png`,
        ),
        animations: "disabled",
      });
      if (width === 390) {
        await page.locator(".stopped-role").scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath("local-tab-start-390-ru.png"),
          animations: "disabled",
        });
      }
    });
  });
}
