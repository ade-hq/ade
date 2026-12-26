
for (const frame of [
  { width: 390, height: 844, source: "account_settings", name: "account" },
  { width: 800, height: 600, source: "project_settings", name: "project" },
] as const) {
  test(`@webkit ADE-927 ${frame.name} source sentence in the closed role form`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: frame.width, height: frame.height });
    const { form, modelField, words } = await openForm(page, "ru", {
      ...options,
      default_model_source: frame.source,
    });
    const account = accounts.find((entry) => entry.id === mainAccount)!;
    const sentence =
      frame.source === "account_settings"
        ? words.modelPicker.defaultAccountSentence(modelLabel, account.label)
        : words.modelPicker.defaultProjectSentence(modelLabel);
    const hint = form.getByText(sentence, { exact: true });
    const status = form.locator(".model-catalog-status > [role=status]").first();

    await status.scrollIntoViewIfNeeded();
    await expect(modelField).toHaveAttribute("aria-expanded", "false");
    await expect(hint).toBeInViewport({ ratio: 1 });
    const modelBox = await box(modelField);
    const hintBox = await box(hint);
    expect(modelBox.y + modelBox.height).toBeLessThanOrEqual(hintBox.y + 0.5);
    expect(hintBox.y + hintBox.height).toBeLessThanOrEqual((await box(status)).y + 0.5);
    const hintId = (await hint.getAttribute("id"))!;
    expect((await modelField.getAttribute("aria-describedby"))?.split(/\s+/)).toContain(hintId);
    await shot(page, {
      path: info.outputPath(`ade-927-ru-${frame.width}-${frame.name}-source-sentence.png`),
      animations: "disabled",
    });

    await modelField.click();
    await expect(modelField).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(`[id="${hintId}"]`)).toHaveCount(1);
  });
}
