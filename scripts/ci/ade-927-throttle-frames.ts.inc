
for (const language of ["ru", "en"] as const) {
  test(`@webkit ADE-927 project default before and after throttle ${language}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 800, height: 600 });
    const projectOptions = {
      ...options,
      default_model_source: "project_settings",
    } as const;
    const { form, modelField, words } = await openForm(
      page,
      language,
      projectOptions,
    );
    const refresh = form.getByRole("button", {
      name: words.modelPicker.refresh,
      exact: true,
    });
    const status = form.locator(".model-catalog-status > [role=status]").first();
    const oldTime = (await status.textContent())!;
    const origin = form.getByText(words.modelPicker.defaultFromProject, {
      exact: true,
    });
    const notice = form
      .getByText(words.modelPicker.tryLater, { exact: true })
      .and(form.locator(".model-catalog-footer div[id]"));
    const check = async () => {
      await expect(modelField).toHaveAttribute("aria-expanded", "false");
      await expect(modelField).toHaveText(
        words.modelPicker.namedDefault(modelLabel),
      );
      await expect(origin).toBeInViewport();
      await expect(status).toHaveText(oldTime);
    };

    await refresh.scrollIntoViewIfNeeded();
    await check();
    await expect(notice).toHaveCount(0);
    await shot(page, {
      path: info.outputPath(`${language}-800-project-default-before-throttle.png`),
      animations: "disabled",
    });

    await answerWith(page, "account.model_options_refresh", {
      ...options,
      default_model: "claude-opus-5-6",
      default_model_source: "account_settings",
      catalog: { ...options.catalog!, fetched_at: ago(1) },
      refresh_throttled: true,
    });
    await refresh.click();
    await expect(notice).toBeInViewport();
    await check();
    await shot(page, {
      path: info.outputPath(`${language}-800-project-default-after-throttle.png`),
      animations: "disabled",
    });
  });
}
