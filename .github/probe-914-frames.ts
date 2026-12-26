
for (const width of [390, 800, 1440]) {
  test(
    `ADE-914 Russian frames for the default checkbox at ${width}`,
    { tag: "@webkit" },
    async ({ page }, info) => {
      const height = width === 390 ? 844 : width === 800 ? 600 : 900;
      await page.setViewportSize({ width, height });
      await addCoreBridge<Setup>(page, coreBridge, {
        scenario: { installed: true, account: false, paidDefault: longPaidDefault },
      });
      await page.goto("/?section=settings&settings=accounts");
      const accounts = page.getByRole("region", { name: "Claude Code", exact: true });
      await accounts.getByRole("button", { name: "Добавить аккаунт Claude Code", exact: true }).click();
      await accounts.getByRole("button", { name: "Новый аккаунт", exact: true }).click();
      const form = accounts.locator("form.accounts-form");
      const label = "Подписка команды для общих проектов";
      await form.getByLabel("Название", { exact: true }).fill(label);
      const makeDefault = form.getByRole("checkbox", { name: "Сделать аккаунтом по умолчанию" });
      const reason = form.getByText(
        `Сейчас по умолчанию «${longPaidDefault}», этот аккаунт платный.`,
        { exact: true },
      );
      await expect(makeDefault).toBeChecked();
      await reason.scrollIntoViewIfNeeded();
      await expect(reason).toBeInViewport({ ratio: 1 });
      await shot(page, { path: info.outputPath(`ade-914-ru-${width}-suggestion.png`) });

      await form.getByRole("button", { name: "Создать", exact: true }).click();
      const card = accounts.locator(".account").filter({ hasText: label });
      const badge = card.getByText("По умолчанию", { exact: true });
      await expect(badge).toBeVisible();
      await badge.scrollIntoViewIfNeeded();
      await shot(page, { path: info.outputPath(`ade-914-ru-${width}-saved.png`) });
    },
  );
}

test(
  "ADE-914 Russian frame for a subscription taken in one press",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const box = await openPlan(page, 390, {
      installed: true,
      account: false,
      paidDefault: longPaidDefault,
      found: "claude.ai",
    });
    await box.locator(".wizard-problems").getByRole("button", { name: "Войти", exact: true }).click();
    const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
    await accounts.getByRole("button", { name: "Добавить папку /home/owner/.claude" }).click();
    const offer = accounts.getByRole("button", { name: "Сделать по умолчанию: Claude Code 2", exact: true });
    const reason = accounts.getByText(
      `Сейчас по умолчанию «${longPaidDefault}», этот аккаунт платный.`,
      { exact: true },
    );
    await offer.scrollIntoViewIfNeeded();
    await expect(reason).toBeInViewport({ ratio: 1 });
    await shot(page, { path: info.outputPath("ade-914-ru-390-offer.png") });

    await offer.click();
    const ready = box.getByText("Готово, план проверен заново.", { exact: true });
    await ready.scrollIntoViewIfNeeded();
    await shot(page, { path: info.outputPath("ade-914-ru-390-offer-accepted.png") });
  },
);
