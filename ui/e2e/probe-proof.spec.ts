// ADE-770, step 2: a measurement, never merged. Why three cases were red, and what the clicks that
// are not a finger's look like. The answers are the PROOF lines of the job log.
import { expect, test, type Page } from "@playwright/test";

test.use({ hasTouch: true, isMobile: true });

type Probe = Window & { log: string[] };

async function stand(page: Page, html: string) {
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeAttached();
  await page.evaluate((html) => {
    const own = window as unknown as Probe;
    own.log = [];
    const sheet = document.createElement("section");
    sheet.id = "stand";
    sheet.style.cssText =
      "position: fixed; inset: 0; z-index: 9999; padding: 100px; background: white; color: black";
    sheet.innerHTML = html;
    document.body.append(sheet);
    for (const type of ["keydown", "pointerdown", "pointerup", "click"])
      window.addEventListener(
        type,
        (event) => {
          const id = (event.target as Element).closest("[id]")?.id;
          if (event instanceof KeyboardEvent)
            own.log.push(`keydown ${event.key} alt=${event.altKey}`);
          else {
            const { isTrusted, detail, clientX, clientY } =
              event as PointerEvent;
            const { pointerType, pointerId } = event as PointerEvent;
            own.log.push(
              `${type}:${id} trusted=${isTrusted} detail=${detail} at=${clientX},${clientY} pointerType=${JSON.stringify(pointerType)} pointerId=${pointerId}`,
            );
          }
        },
        true,
      );
  }, html);
}

const said = (page: Page) =>
  page.evaluate(() => (window as unknown as Probe).log.splice(0));

const tell = (name: string, result: unknown) =>
  console.log(`PROOF ${name} ${JSON.stringify(result)}`);

const style =
  "<style>#stand button { display: block; inline-size: 240px; block-size: 48px; margin: 0 0 32px } #box { overflow: auto; block-size: 300px }</style>";
const go = '<button id="go" type="button">Start</button>';

for (const [name, above] of [
  ["first in the box", ""],
  ["with room above", '<div style="block-size: 100px"></div>'],
] as const)
  test(`proof: scrolled 80 px, ${name}`, async ({ page }) => {
    await stand(
      page,
      `${style}<div id="box">${above}${go}<button id="other" type="button">Remove</button><div style="block-size: 900px"></div></div>`,
    );
    tell(
      name,
      await page.evaluate(() => {
        const box = document.getElementById("box")!;
        const go = document.getElementById("go")!;
        const before = go.getBoundingClientRect();
        box.scrollTop += 80;
        const after = go.getBoundingClientRect();
        const middle = before.left + before.width / 2;
        const at = (y: number) =>
          document.elementFromPoint(middle, y)?.closest("[id]")?.id;
        return {
          boxTop: box.getBoundingClientRect().top,
          goBefore: [before.top, before.bottom],
          goAfter: [after.top, after.bottom],
          atGoNow: at(after.top + before.height / 2),
          underFinger: at(before.top + before.height / 2),
        };
      }),
    );
  });

test("proof: the clicks no finger makes", async ({ page }) => {
  await stand(
    page,
    `${style}<button id="other" type="button" accesskey="g">Stop</button>`,
  );
  await page.keyboard.press("Alt+g");
  tell("Playwright Alt+g", await said(page));
  const session = await page.context().newCDPSession(page);
  const key = { modifiers: 1, key: "g", code: "KeyG" };
  await session.send("Input.dispatchKeyEvent", {
    ...key,
    type: "keyDown",
    unmodifiedText: "g",
  });
  await session.send("Input.dispatchKeyEvent", { ...key, type: "keyUp" });
  tell("access key by the protocol", await said(page));
  await page.locator("#other").press("Enter");
  tell("Enter", await said(page));
  await page.locator("#other").click();
  tell("mouse", await said(page));
  await page.locator("#other").tap();
  await page.waitForTimeout(300);
  tell("tap", await said(page));
});
