
test("ADE-927 phone replacement stays above the keyboard after a late catalogue", async ({
  page,
}, info) => {
  let releaseCatalogue: (() => void) | undefined;
  const catalogueGate = new Promise<void>((resolve) => {
    releaseCatalogue = resolve;
  });
  const backend = await fixture(page, { catalogueGate });
  const { form } = await open(page, "en", 390);
  await form.getByRole("radio", { name: labels.en.fresh }).check();
  const noteField = form.getByRole("textbox", { name: labels.en.note });
  await noteField.click();
  await expect.poll(backend.catalogueReads).toBeGreaterThan(0);

  const measure = () =>
    noteField.evaluate((field) => {
      const scroller = field.closest(".handover-columns")!;
      const form = field.closest("form")!;
      const footer = form.querySelector(".handover-actions")!;
      const box = (node: Element) => node.getBoundingClientRect().toJSON();
      return {
        focused: document.activeElement === field,
        note: box(field),
        scroller: box(scroller),
        footer: box(footer),
        scrollTop: scroller.scrollTop,
        scrollHeight: scroller.scrollHeight,
        catalogues: Array.from(form.querySelectorAll(".model-catalog-footer"), (row) => ({
          text: row.textContent,
          box: box(row),
        })),
      };
    });
  await page.evaluate(() => {
    const viewport = window.visualViewport!;
    Object.defineProperty(viewport, "height", { configurable: true, get: () => 508 });
    Object.defineProperty(viewport, "offsetTop", { configurable: true, get: () => 0 });
    viewport.dispatchEvent(new Event("resize"));
  });
  await expectClearOfFooter(noteField);
  console.log("before catalogue", JSON.stringify(await measure()));
  await shot(page, { path: info.outputPath("before-late-catalogue.png") });
  releaseCatalogue!();
  await expect(form.locator(".model-catalog-footer")).toBeVisible();
  console.log("after catalogue", JSON.stringify(await measure()));
  await shot(page, { path: info.outputPath("after-late-catalogue.png") });
  await expect(noteField).toBeFocused();
  await expectClearOfFooter(noteField);
});
