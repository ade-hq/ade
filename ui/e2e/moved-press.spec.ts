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

test("a control that moved gets its click once", both, async ({ page }) => {
  await stand(page, button);
  await page.evaluate(() =>
    document.getElementById("go")!.addEventListener("click", (event) => {
      const { detail, button } = event;
      (window as unknown as Stand).seen.push({ detail, button });
    }),
  );
  await press(page, "#go");
  expect(await clicks(page)).toEqual(["go"]);
  expect(await page.evaluate(() => (window as unknown as Stand).seen)).toEqual([
    { detail: 1, button: 0 },
  ]);
  // The next click of the keyboard and of the page's own code are their own.
  await page.keyboard.press("Enter");
  await page.evaluate(() => document.getElementById("stand")!.click());
  expect(await clicks(page)).toEqual(["go", "stand"]);
});

test("two quick presses give two clicks", both, async ({ page }) => {
  await stand(page, button);
  await press(page, "#go");
  await press(page, "#go");
  expect(await clicks(page)).toEqual(["go", "go"]);
});

const start = (change: (go: HTMLElement) => void) => ({ html: button, change });
const without: {
  name: string;
  html: string;
  change: (go: HTMLElement) => void;
  /** The engine has a part in the answer; the others ask only our own comparison. */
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
    `no click for a control that ${name}`,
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

test("no click for a pointer that left", both, async ({ page }) => {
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

test("a form is sent with its own checks", both, async ({ page }) => {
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
});

test(
  "a link gets the held keys, and the page can cancel it",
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
  "a sheet that closes on its own click stays open",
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
    await expect(page.locator("#stand dialog")).toHaveJSProperty("open", true);
  },
);

test("a moved press may still copy", both, async ({ page }) => {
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
  expect(await page.evaluate(() => (window as unknown as Stand).seen)).toEqual([
    true,
    true,
  ]);
});

// ADE-770: the same for a finger, whose click the browser gives to whatever stands under it by
// then. Chromium alone: Playwright's WebKit can hold a finger down but gives it no click, not even
// on a page that stands still, so no case there could be red without the mend.
test.describe("a finger", { tag: "@chromium" }, () => {
  test.use({ hasTouch: true, isMobile: true });

  type Spot = { x: number; y: number; id: number };
  type Touch = (
    type: "touchStart" | "touchMove" | "touchEnd" | "touchCancel",
    ...touchPoints: (Spot & { radiusX?: number; radiusY?: number })[]
  ) => Promise<void>;

  /** One below the other, 80 px apart: what `room` adds brings the upper one to the lower one. */
  const rows =
    "<style>#stand :is(button, label, p, textarea) { display: block; inline-size: 240px; block-size: 48px; margin: 0 0 32px } #box { overflow: auto; block-size: 300px }</style>";
  const stop = '<button id="other" type="button" accesskey="g">Stop</button>';
  const remove = '<button id="other" type="button">Remove</button>';
  const box = (inside: string) =>
    `${rows}<div id="box">${inside}<div style="block-size: 900px"></div></div>`;
  /** Room above, so that a control is still in sight after the box scrolls 80 px. */
  const above = '<div style="block-size: 100px"></div>';

  async function fingers(page: Page): Promise<Touch> {
    const session = await page.context().newCDPSession(page);
    return async (type, ...touchPoints) => {
      await session.send("Input.dispatchTouchEvent", { type, touchPoints });
    };
  }

  async function middle(page: Page, selector: string): Promise<Spot> {
    const found = await page.locator(selector).boundingBox();
    if (!found) throw new Error("Nothing to press");
    return {
      x: Math.round(found.x + found.width / 2),
      y: Math.round(found.y + found.height / 2),
      id: 1,
    };
  }

  /** A tap's click comes after the lift, and nothing says when none is coming. */
  const settle = (page: Page) => page.waitForTimeout(300);

  /** Puts a finger on `selector`, lets the page move 80 px or does `meanwhile`, and lifts it. */
  async function tap(
    page: Page,
    selector: string,
    meanwhile: (touch: Touch, spot: Spot) => Promise<unknown> = () =>
      room(page, 80),
  ) {
    await room(page, 0);
    const spot = await middle(page, selector);
    const touch = await fingers(page);
    await touch("touchStart", spot);
    await meanwhile(touch, spot);
    await touch("touchEnd");
    await settle(page);
  }

  const still = () => Promise.resolve();

  const scrolled = (page: Page) =>
    page.evaluate(async () => {
      document.getElementById("box")!.scrollTop += 80;
      for (let frame = 0; frame < 2; frame++)
        await new Promise((done) => requestAnimationFrame(done));
    });

  const redraw = (page: Page, id: string, html: string) =>
    page.evaluate(
      ({ id, html }) => {
        document.getElementById(id)!.outerHTML = html;
      },
      { id, html },
    );

  test("Stop that slides under it is not pressed", async ({ page }) => {
    await stand(page, `${rows}${stop}${button}`);
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go"]);
  });

  test("Remove that a scroll of the page brings under it is not pressed", async ({
    page,
  }) => {
    await stand(page, box(`${above}${button}${remove}`));
    await tap(page, "#go", () => scrolled(page));
    expect(await clicks(page)).toEqual(["go"]);
  });

  test("a finger that drifted a little still presses what it came down on", async ({
    page,
  }) => {
    await stand(page, `${rows}${stop}${button}`);
    await tap(page, "#go", async (touch, spot) => {
      await touch("touchMove", { ...spot, x: spot.x + 10 });
      await room(page, 80);
    });
    expect(await clicks(page)).toEqual(["go"]);
  });

  const gone: {
    name: string;
    html: string;
    meanwhile: (page: Page) => Promise<unknown>;
  }[] = [
    {
      name: "was drawn anew, the same",
      html: button,
      meanwhile: (page) =>
        redraw(page, "go", '<button id="new" type="button">Start</button>'),
    },
    {
      name: "gave its place to Stop",
      html: button,
      meanwhile: (page) => redraw(page, "go", stop),
    },
    {
      name: "is locked, with Stop under the finger",
      html: `${rows}${stop}${button}`,
      meanwhile: async (page) => {
        await page
          .locator("#go")
          .evaluate((go) => go.setAttribute("disabled", ""));
        await room(page, 80);
      },
    },
    {
      name: "was scrolled out of sight, with Remove under the finger",
      html: box(`${button}${remove}`),
      meanwhile: scrolled,
    },
    {
      name: "is under a dialog with a button",
      html: button,
      meanwhile: (page) =>
        page.evaluate(() => {
          const dialog = document.createElement("dialog");
          dialog.style.cssText =
            "margin: 0; padding: 0; max-inline-size: none; max-block-size: none";
          dialog.innerHTML =
            '<button id="other" type="button" style="inline-size: 100vw; block-size: 100vh">Stop</button>';
          document.getElementById("stand")!.append(dialog);
          dialog.showModal();
        }),
    },
  ];

  for (const { name, html, meanwhile } of gone)
    test(`no press at all when the control ${name}`, async ({ page }) => {
      await stand(page, html);
      // The measure: this finger does press.
      await tap(page, "#go", still);
      expect(await clicks(page)).toEqual(["go"]);
      await tap(page, "#go", () => meanwhile(page));
      expect(await clicks(page)).toEqual([]);
    });

  test("no press for a control that came under a finger on nothing", async ({
    page,
  }) => {
    await stand(page, `${rows}${stop}<p id="text">Nothing to press</p>`);
    await tap(page, "#text", still);
    expect(await clicks(page)).toEqual(["text"]);
    await tap(page, "#text");
    expect(await clicks(page)).toEqual([]);
  });

  test("a label presses its box once", async ({ page }) => {
    await stand(
      page,
      `${rows}${stop}<label id="go"><input type="checkbox" /> Keep</label>`,
    );
    const kept = page.locator("#stand input");
    // The label's click, and the one it gives its box.
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go", "go"]);
    await expect(kept).toBeChecked();
    await tap(page, "#go", still);
    expect(await clicks(page)).toEqual(["go", "go"]);
    await expect(kept).not.toBeChecked();
  });

  test("the keyboard, a screen reader and the page's code press what they name", async ({
    page,
  }) => {
    await stand(page, `${rows}${stop}${button}`);
    // Playwright empties a key's letter while a modifier is held, and Chromium looks an access
    // key up by it: the protocol is asked directly.
    const session = await page.context().newCDPSession(page);
    const accessKey = async () => {
      const key = { modifiers: 1, key: "g", code: "KeyG" };
      await session.send("Input.dispatchKeyEvent", {
        ...key,
        type: "keyDown",
        unmodifiedText: "g",
      });
      await session.send("Input.dispatchKeyEvent", { ...key, type: "keyUp" });
    };
    // The measure, before any finger: the key does press.
    await accessKey();
    expect(await clicks(page)).toEqual(["other"]);
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go"]);
    // A finger whose tap gives no click leaves its record behind.
    await page
      .locator("#go")
      .evaluate((go: HTMLElement) =>
        go.addEventListener("touchend", (event) => event.preventDefault()),
      );
    await tap(page, "#go");
    expect(await clicks(page)).toEqual([]);
    await page.locator("#other").press("Enter");
    expect(await clicks(page)).toEqual(["other"]);
    await accessKey();
    expect(await clicks(page)).toEqual(["other"]);
    await page
      .locator("#other")
      .evaluate((other: HTMLElement) => other.click());
    expect(await clicks(page)).toEqual(["other"]);
  });

  // A screen reader's activation reaches the page as a mouse's press and click too.
  test("after a tap without a click, a pen and a mouse at the same place press", async ({
    page,
  }) => {
    await stand(page, `${rows}${stop}${button}`);
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go"]);
    await page
      .locator("#go")
      .evaluate((go: HTMLElement) =>
        go.addEventListener("touchend", (event) => event.preventDefault()),
      );
    await tap(page, "#go");
    expect(await clicks(page)).toEqual([]);
    // Stop now stands where the finger was lifted.
    const at = await middle(page, "#other");
    const session = await page.context().newCDPSession(page);
    for (const type of ["mousePressed", "mouseReleased"] as const)
      await session.send("Input.dispatchMouseEvent", {
        type,
        x: at.x,
        y: at.y,
        button: "left",
        clickCount: 1,
        pointerType: "pen",
      });
    expect(await clicks(page)).toEqual(["other"]);
    // The finger's record has ended.
    await page.waitForTimeout(1000);
    await page.mouse.click(at.x, at.y);
    expect(await clicks(page)).toEqual(["other"]);
  });

  // Chromium clicks where a finger came down. WebKitGTK clicks where it was lifted, as a mouse
  // does (by its source): here `touchend` takes Chromium's click away and the mouse makes that one.
  test("a finger that drifted onto the button beside does not press it", async ({
    page,
  }) => {
    await stand(
      page,
      `<style>#stand button { display: block; inline-size: 240px; block-size: 48px; margin: 0 }</style>${stop}${button}`,
    );
    const drift = async () => {
      await room(page, 0);
      const top = (await page.locator("#go").boundingBox())!.y;
      const spot = {
        ...(await middle(page, "#go")),
        y: Math.round(top) + 14,
      };
      const touch = await fingers(page);
      await touch("touchStart", spot);
      // Where it came down is still on Start, and where it is lifted is on Stop.
      await room(page, 10);
      await touch("touchMove", { ...spot, y: spot.y - 10 });
      await touch("touchEnd");
      await settle(page);
      return { x: spot.x, y: spot.y - 10 };
    };
    await drift();
    expect(await clicks(page)).toEqual(["go"]);
    await page
      .locator("#go")
      .evaluate((go: HTMLElement) =>
        go.addEventListener("touchend", (event) => event.preventDefault()),
      );
    const lifted = await drift();
    await page.mouse.click(lifted.x, lifted.y);
    expect(await clicks(page)).toEqual(["go"]);
  });

  test("a tap on a redrawn row, or beside every control, stays the browser's", async ({
    page,
  }) => {
    const row = (id: string) => `<textarea id="${id}">adehq</textarea>`;
    await stand(page, `${rows}${button}${row("row")}`);
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go"]);
    await tap(page, "#row", () => redraw(page, "row", row("new")));
    expect(await clicks(page)).toEqual(["new"]);
    await expect(page.locator("#new")).toBeFocused();
    await tap(page, "#go", () =>
      page.locator("#go").evaluate((go) => go.remove()),
    );
    // The text field has moved up into its place.
    expect(await clicks(page)).toEqual(["new"]);
  });

  test("the browser's help for a near miss stays on a still page", async ({
    page,
  }) => {
    await stand(page, `${rows}${stop}${button}`);
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go"]);
    await room(page, 0);
    const spot = await middle(page, "#go");
    const left = (await page.locator("#go").boundingBox())!.x;
    const touch = await fingers(page);
    // Just beside the button, with the width of a finger's end.
    await touch("touchStart", {
      ...spot,
      x: Math.round(left) - 4,
      radiusX: 20,
      radiusY: 20,
    });
    await touch("touchEnd");
    await settle(page);
    expect(await clicks(page)).toEqual(["go"]);
  });

  test("a finger that scrolls presses nothing", async ({ page }) => {
    await stand(page, box(`${above}${button}${remove}`));
    await tap(page, "#go", () => scrolled(page));
    expect(await clicks(page)).toEqual(["go"]);
    await page.locator("#box").evaluate((list) => (list.scrollTop = 0));
    await tap(page, "#go", async (touch, spot) => {
      for (let step = 1; step <= 6; step++)
        await touch("touchMove", { ...spot, y: spot.y - step * 15 });
    });
    expect(await clicks(page)).toEqual([]);
  });

  // Headless Linux Chromium clicks after a long press and Android does not; there a browser takes
  // the finger for itself, which `touchCancel` does here.
  test("a finger that the browser takes for itself presses nothing", async ({
    page,
  }) => {
    await stand(page, `${rows}${stop}${button}`);
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go"]);
    await room(page, 0);
    const touch = await fingers(page);
    await touch("touchStart", await middle(page, "#go"));
    await room(page, 80);
    await touch("touchCancel");
    await settle(page);
    expect(await clicks(page)).toEqual([]);
  });

  test("two fingers press nothing", async ({ page }) => {
    await stand(page, `${rows}${stop}${button}`);
    await tap(page, "#go");
    expect(await clicks(page)).toEqual(["go"]);
    await tap(page, "#go", async (touch, spot) => {
      const second = { ...(await middle(page, "#other")), id: 2 };
      await touch("touchMove", spot, second);
      await room(page, 80);
    });
    expect(await clicks(page)).toEqual([]);
  });
});
