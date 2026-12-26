
for (const locale of ["en", "ru"] as const) {
  test(`ADE-927 keyboard frame ${locale}`, async ({ page }, info) => {
    let releaseCatalogue: (() => void) | undefined;
    const catalogueGate = new Promise<void>((resolve) => {
      releaseCatalogue = resolve;
    });
    const backend = await fixture(page, { catalogueGate });
    const { form } = await open(page, locale, 390);
    const text = labels[locale];
    await form.getByRole("radio", { name: text.fresh }).check();
    const noteField = form.getByRole("textbox", { name: text.note });
    await noteField.click();
    await expect.poll(backend.catalogueReads).toBeGreaterThan(0);
    await page.evaluate(() => {
      const viewport = window.visualViewport!;
      Object.defineProperty(viewport, "height", { configurable: true, get: () => 508 });
      viewport.dispatchEvent(new Event("resize"));
    });
    await expectClearOfFooter(noteField);
    releaseCatalogue!();
    await expect(form.locator(".model-catalog-footer")).toBeVisible();
    await expect(form.locator(".legacy-account-hint")).toBeVisible();
    await expect(
      form.getByRole("button", { name: text.replace, exact: true }),
    ).toBeEnabled();
    await page.evaluate(
      () => new Promise<void>((settled) => requestAnimationFrame(() => requestAnimationFrame(() => settled()))),
    );
    console.log(locale, await noteField.evaluate((note) => {
      const fields = note.closest(".handover-columns")!;
      return {
        focused: document.activeElement === note,
        note: [note.getBoundingClientRect().top, note.getBoundingClientRect().bottom],
        scrollport: [fields.getBoundingClientRect().top, fields.getBoundingClientRect().bottom],
        scrollTop: fields.scrollTop,
      };
    }));
    await shot(page, {
      path: info.outputPath(`ade-927-keyboard-${locale}-390.png`),
      animations: "disabled",
    });
    await expectClearOfFooter(noteField);

    const noteBox = (await noteField.boundingBox())!;
    await page.mouse.move(noteBox.x + noteBox.width / 2, noteBox.y + noteBox.height / 2);
    await page.mouse.wheel(0, -2400);
    await expect(noteField).not.toBeInViewport();
    await noteField.evaluate((note) => {
      const scrollIntoView = note.scrollIntoView.bind(note);
      note.scrollIntoView = (options) => {
        note.setAttribute("data-probe-scroll-called", "");
        scrollIntoView(options);
      };
    });
    const scroll = () => noteField.evaluate((note) => ({
      page: window.scrollY,
      sheet: note.closest(".handover-columns")!.scrollTop,
      called: note.hasAttribute("data-probe-scroll-called"),
    }));
    const beforeTyping = await scroll();
    await page.keyboard.type("Keep");
    await expect(noteField).toHaveValue("Keep");
    await page.evaluate(
      () => new Promise<void>((settled) => requestAnimationFrame(() => requestAnimationFrame(() => settled()))),
    );
    const afterTyping = await scroll();
    console.log(locale, "typing scroll", { beforeTyping, afterTyping });
    expect(afterTyping.page).toBe(beforeTyping.page);
    expect(afterTyping.called).toBe(false);
  });
}
