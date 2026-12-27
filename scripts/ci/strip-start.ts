for (const lang of ["ru", "en"] as const)
  for (const kind of ["plain", "own", "lights"] as const)
    for (const state of ["closing", "connecting", "failed"] as const)
      test(`PROBE ${state} ${lang} ${kind}`, async ({ page }, info) => {
        await page.addInitScript(
          ([locale, frame]) => {
            if (frame !== "plain")
              Reflect.set(window, "__ADE_DESKTOP__", {
                locale,
                ownFrame: true,
                trafficLights: frame === "lights",
                editorSupported: false,
              });
          },
          [lang, kind] as const,
        );
        await page.setViewportSize({ width: 1200, height: 900 });
        await open(page, {
          lang,
          mode: state === "connecting" ? "hold" : "refuse",
          failure: state === "closing" ? previousCore : noAnswer,
        });
        await expect(page.locator(`[data-core="${state}"]`)).toBeVisible();
        for (const width of probeWidths) {
          await page.setViewportSize({ width, height: width === 800 ? 600 : 900 });
          await page.evaluate(() => document.fonts.ready);
          await expect(page.locator(`[data-core="${state}"]`)).toBeVisible();
          await probeBar(page, `${state} ${lang} ${kind} ${width}`);
          if (state === "closing" && lang === "ru" && kind !== "lights")
            await page.screenshot({
              path: info.outputPath(`strip-${lang}-${kind}-${width}.png`),
              animations: "disabled",
            });
        }
      });
