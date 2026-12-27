import { expect, test } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import { controlRequests, heldRelaunches } from "./support/control-core";
import { openFullLimit } from "./support/full-limit";

test(
  "a full account asks once about resuming and extra charges",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, press, text, show, snapshot } = await openFullLimit(
      page,
      390,
      "ru",
      true,
    );
    const relaunches = async () =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");

    await dialog.getByRole("button", { name: text.cancel }).click();
    await expect(dialog).toHaveCount(0);
    expect(await relaunches()).toHaveLength(1);
    expect((await relaunches())[0]?.args).not.toHaveProperty(
      "confirm_full_limit",
    );

    await show();
    await dialog
      .getByRole("button", { name: text.resume, exact: true })
      .click();
    await expect(dialog).toHaveCount(0);
    await expect.poll(relaunches).toHaveLength(3);
    expect((await relaunches())[2]?.args).toMatchObject({
      session: "resume",
      expect_account_id: snapshot.account,
      confirm_full_limit: {
        read_at: snapshot.readAt,
        confirm_extra_charge: true,
      },
    });
    await expect(press).toHaveCount(0);
  },
);

for (const place of ["agents", "overview"] as const) {
  test(
    `${place} shows launch progress only after the full-limit confirmation`,
    { tag: "@webkit" },
    async ({ page }) => {
      const { dialog, panel, press, text } = await openFullLimit(
        page,
        1200,
        "ru",
        true,
        undefined,
        place,
      );
      await dialog
        .getByRole("button", { name: text.resume, exact: true })
        .click();
      await expect(dialog).toHaveCount(0);
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      await expect(
        panel.getByText(ru.terminal.startingRole, { exact: true }),
      ).toBeVisible();
      expect(await heldRelaunches(page, true)).toBe(1);
      await expect(press).toHaveCount(0);
    },
  );
}
