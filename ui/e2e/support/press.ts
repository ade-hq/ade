// A press on what stands under a field that goes with its focus (ADE-726).
import type { Locator, Page } from "@playwright/test";

/**
 * A real press: the mouse goes down on the control, the page draws what the
 * lost focus changes, and the mouse comes up where it went down. Says how far
 * the control went in between.
 */
export async function pressInPlace(page: Page, control: Locator) {
  // A pressed button is drawn smaller around the same middle.
  const middle = async () => {
    const box = await control.boundingBox();
    if (!box) throw new Error("Nothing to press");
    return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  };
  await control.scrollIntoViewIfNeeded();
  const before = await middle();
  await page.mouse.move(before.x, before.y);
  await page.mouse.down();
  await page.evaluate(async () => {
    for (let frame = 0; frame < 3; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });
  const after = await middle();
  await page.mouse.up();
  return Math.hypot(after.x - before.x, after.y - before.y);
}
