// ADE-765: the page moves between a press and its release. The app runs for its listener alone
// (ui/src/shell/moved-press.ts); the controls stand on a sheet of their own above it, so a case says
// exactly what moves and what changes. Every case starts with a press that has to count.
import { expect, test, type Page } from "@playwright/test";

const both = {
  annotation: {
    type: "why-engines",
    description: "each engine chooses the target of a click itself",
  },
};

type Stand = Window & { clicks: string[]; seen: unknown[] };

/** Draws `html` on a sheet above the app, under a room that `move` makes higher. */
async function stand(page: Page, html: string) {
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.addInitScript((mode) => {
    Object.assign(window, { ADE_BREAK: mode });
  }, test.info().title.split(": ")[0]);
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeAttached();
  await page.evaluate((html) => {
    const own = window as unknown as Stand;
    own.clicks = [];
    own.seen = [];
    const sheet = document.createElement("section");
    sheet.id = "stand";
    sheet.style.cssText =
      "position: fixed; inset: 0; z-index: 9999; padding: 100px; background: white; color: black";
    sheet.innerHTML = `<div id="room"></div>${html}`;
    // What got the click: the nearest element with an ID.
    sheet.addEventListener("click", ({ target }) =>
      own.clicks.push((target as Element).closest("[id]")!.id),
    );
    document.body.append(sheet);
  }, html);
}

/** The IDs that got a click since the last call. */
const clicks = (page: Page) =>
  page.evaluate(() => (window as unknown as Stand).clicks.splice(0));

const room = (page: Page, height: number) =>
  page.evaluate(async (height) => {
    document.getElementById("room")!.style.blockSize = `${height}px`;
    for (let frame = 0; frame < 2; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  }, height);

/** Presses the control, moves the page 80 px down, and releases where the pointer is. */
async function press(
  page: Page,
  selector: string,
  meanwhile: () => Promise<void> = () => Promise.resolve(),
) {
  await room(page, 0);
  const box = await page.locator(selector).boundingBox();
  if (!box) throw new Error("Nothing to press");
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await room(page, 80);
  await meanwhile();
  await page.mouse.up();
}

const button = '<button id="go" type="button">Start</button>';

for (const mode of ["whole", "absent", "always"]) {
  test(
    `${mode}: a control that moved gets its click once`,
    both,
    async ({ page }) => {
      await stand(page, button);
      await page.evaluate(() =>
        document.getElementById("go")!.addEventListener("click", (event) => {
          const { detail, button } = event;
          (window as unknown as Stand).seen.push({ detail, button });
        }),
      );
      await press(page, "#go");
      expect(await clicks(page)).toEqual(["go"]);
      expect(
        await page.evaluate(() => (window as unknown as Stand).seen),
      ).toEqual([{ detail: 1, button: 0 }]);
      // The next click of the keyboard and of the page's own code are their own.
      await page.keyboard.press("Enter");
      await page.evaluate(() => document.getElementById("stand")!.click());
      expect(await clicks(page)).toEqual(["go", "stand"]);
    },
  );

  test(`${mode}: two quick presses give two clicks`, both, async ({ page }) => {
    await stand(page, button);
    await press(page, "#go");
    await press(page, "#go");
    expect(await clicks(page)).toEqual(["go", "go"]);
  });

  const start = (change: (go: HTMLElement) => void) => ({
    html: button,
    change,
  });
  const without: {
    name: string;
    html: string;
    change: (go: HTMLElement) => void;
    engines?: true;
  }[] = [
    {
      name: "is drawn anew",
      ...start((go) => go.replaceWith(go.cloneNode(true))),
    },
    { name: "is locked", ...start((go) => go.setAttribute("disabled", "")) },
    {
      name: "says it is locked",
      ...start((go) => go.setAttribute("aria-disabled", "true")),
    },
    {
      name: "is inert",
      engines: true,
      html: `<div>${button}</div>`,
      change: (go) => go.parentElement!.setAttribute("inert", ""),
    },
    {
      name: "is under a dialog",
      engines: true,
      ...start(() => {
        const dialog = document.createElement("dialog");
        dialog.textContent = "Which account?";
        document.body.append(dialog);
        dialog.showModal();
      }),
    },
    { name: "has another text", ...start((go) => (go.textContent = "Stop")) },
    {
      name: "has another name",
      html: '<button id="go" type="button" aria-label="Start">+</button>',
      change: (go) => go.setAttribute("aria-label", "Stop"),
    },
    {
      name: "is on already",
      html: '<button id="go" type="button" aria-pressed="false">Mute</button>',
      change: (go) => go.setAttribute("aria-pressed", "true"),
    },
    {
      name: "is open already",
      html: '<button id="go" type="button" aria-expanded="false">More</button>',
      change: (go) => go.setAttribute("aria-expanded", "true"),
    },
    {
      name: "is checked already",
      engines: true,
      html: '<label id="go"><input type="checkbox" /> Keep</label>',
      change: (go) => (go.querySelector("input")!.checked = true),
    },
  ];

  for (const { name, html, change, engines } of without)
    test(
      `${mode}: no click for a control that ${name}`,
      engines ? both : { tag: "@chromium" },
      async ({ page }) => {
        await stand(page, html);
        await press(page, "#go");
        expect((await clicks(page))[0]).toBe("go");
        await page.evaluate(() => {
          // That press has checked the box: back to where it was.
          const box = document.querySelector<HTMLInputElement>("#go input");
          if (box) box.checked = false;
          const own = window as unknown as Stand;
          // The one that was pressed, wherever it is by then.
          document
            .getElementById("go")!
            .addEventListener("click", () => own.seen.push("pressed"));
        });
        const go = await page.locator("#go").elementHandle();
        await press(page, "#go", () =>
          go!.evaluate(change as (go: Node) => void),
        );
        expect(await clicks(page)).not.toContain("go");
        expect(
          await page.evaluate(() => (window as unknown as Stand).seen),
        ).toEqual([]);
      },
    );

  test(`${mode}: no click for a pointer that left`, both, async ({ page }) => {
    await stand(page, button);
    const nudge = (by: number) => async () => {
      const box = await page.locator("#go").boundingBox();
      // From the middle of where the control was before the page moved.
      await page.mouse.move(
        box!.x + box!.width / 2 + by,
        box!.y + box!.height / 2 - 80,
      );
    };
    await press(page, "#go", nudge(3));
    expect(await clicks(page)).toEqual(["go"]);
    await press(page, "#go", nudge(6));
    expect(await clicks(page)).toEqual(["stand"]);
  });

  test(
    `${mode}: a form is sent with its own checks`,
    both,
    async ({ page }) => {
      await stand(
        page,
        '<form id="form"><input id="name" required /><button id="go">Save</button></form>',
      );
      await page.evaluate(() =>
        document.getElementById("form")!.addEventListener("submit", (event) => {
          event.preventDefault();
          (window as unknown as Stand).seen.push("sent");
        }),
      );
      const sent = () => page.evaluate(() => (window as unknown as Stand).seen);
      await press(page, "#go");
      expect(await clicks(page)).toEqual(["go"]);
      expect(await sent()).toEqual([]);
      await page.locator("#name").fill("adehq");
      await press(page, "#go");
      expect(await sent()).toEqual(["sent"]);
    },
  );

  test(
    `${mode}: a link gets the held keys, and the page can cancel it`,
    both,
    async ({ page }) => {
      await stand(page, '<a id="go" href="#followed">Report</a>');
      await page.evaluate(() =>
        document.getElementById("go")!.addEventListener("click", (event) => {
          const { ctrlKey, shiftKey, metaKey, altKey } = event;
          const own = window as unknown as Stand;
          own.seen.push({ ctrlKey, shiftKey, metaKey, altKey });
          if (own.seen.length === 1) event.preventDefault();
        }),
      );
      const keys = ["Control", "Shift", "Meta", "Alt"];
      for (const key of keys) await page.keyboard.down(key);
      await press(page, "#go");
      for (const key of keys) await page.keyboard.up(key);
      const held = (now: boolean) => ({
        ctrlKey: now,
        shiftKey: now,
        metaKey: now,
        altKey: now,
      });
      expect(await page.evaluate(() => location.hash)).toBe("");
      await press(page, "#go");
      expect(
        await page.evaluate(() => (window as unknown as Stand).seen),
      ).toEqual([held(true), held(false)]);
      await expect
        .poll(() => page.evaluate(() => location.hash))
        .toBe("#followed");
    },
  );

  test(
    `${mode}: a sheet that closes on its own click stays open`,
    both,
    async ({ page }) => {
      await stand(page, "");
      await page.evaluate((button) => {
        const dialog = document.createElement("dialog");
        dialog.innerHTML = `<div id="room"></div>${button}`;
        document.getElementById("stand")!.replaceChildren(dialog);
        // As the sections' drawer and the palette do for a press on their backdrop.
        dialog.addEventListener("click", ({ target, currentTarget }) => {
          if (target === currentTarget) dialog.close();
        });
        dialog.showModal();
      }, button);
      await press(page, "#go");
      expect(await clicks(page)).toEqual(["go"]);
      await expect(page.locator("#stand dialog")).toHaveJSProperty(
        "open",
        true,
      );
    },
  );

  test(`${mode}: a moved press may still copy`, both, async ({ page }) => {
    await stand(page, `<textarea id="text">adehq</textarea>${button}`);
    await page.evaluate(() =>
      document.getElementById("go")!.addEventListener("click", () => {
        document.querySelector<HTMLTextAreaElement>("#text")!.select();
        (window as unknown as Stand).seen.push(document.execCommand("copy"));
      }),
    );
    // A press on a page that stands still is the measure.
    await page.locator("#go").click();
    await press(page, "#go");
    expect(
      await page.evaluate(() => (window as unknown as Stand).seen),
    ).toEqual([true, true]);
  });
}

// The finger: which element gets its click when the page moves, without the mend.
for (const by of [0, 80])
  test(
    `absent: a finger, the page moves ${by} px`,
    { tag: "@chromium" },
    async ({ browser }) => {
      const context = await browser.newContext({ hasTouch: true });
      const page = await context.newPage();
      await stand(page, button);
      await page.evaluate(() => {
        const own = window as unknown as Stand;
        for (const type of [
          "pointerdown",
          "pointerup",
          "pointercancel",
          "click",
        ])
          window.addEventListener(
            type,
            (event) =>
              own.seen.push([
                type,
                (event.target as Element).id,
                (event as PointerEvent).pointerType,
                Math.round(event.timeStamp),
              ]),
            true,
          );
      });
      const box = (await page.locator("#go").boundingBox())!;
      const client = await context.newCDPSession(page);
      const at = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
      await client.send("Input.dispatchTouchEvent", {
        type: "touchStart",
        touchPoints: [at],
      });
      await room(page, by);
      await client.send("Input.dispatchTouchEvent", {
        type: "touchEnd",
        touchPoints: [],
      });
      await page.waitForTimeout(600);
      console.log(
        `TOUCH765 ${by} ${JSON.stringify(
          await page.evaluate(() => (window as unknown as Stand).seen),
        )}`,
      );
      await context.close();
    },
  );
