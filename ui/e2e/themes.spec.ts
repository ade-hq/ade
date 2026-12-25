// ADE-204: the light theme and «Тема» in «Настройки». The device's copy of
// the choice is in force before the app's script runs, so a light start shows
// no dark frame; «Как в системе», the default, follows a change of the
// system's scheme, and a running terminal takes the new colours without a
// restart. Shots at 390 and 1440 of Projects, the project Overview, «Лимиты»
// and «Настройки» with the theme choice open, in light and in dark, plus a
// terminal in light.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { addControlCore } from "./support/control-core";
import { shot } from "./support/core-build";

const sizes = [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
] as const;

/** The device's copy of the choice (shell/themes.ts). */
const themeKey = "ade.ui.theme.v1";

/** `--canvas` of each theme, as the computed style gives it. */
const canvas = {
  dark: "rgb(15, 15, 18)",
  light: "rgb(243, 244, 248)",
} as const;

/** `--terminal-foreground` of each theme. */
const terminalText = {
  dark: "rgb(241, 241, 243)",
  light: "rgb(22, 26, 40)",
} as const;

type Theme = keyof typeof canvas;

async function storeChoice(page: Page, choice: Theme | "system") {
  await page.addInitScript(
    ([key, value]) => {
      localStorage.setItem(key, value);
    },
    [themeKey, choice] as const,
  );
}

function rootBackground(page: Page): Promise<string> {
  return page.evaluate(
    () => getComputedStyle(document.documentElement).backgroundColor,
  );
}

async function expectTheme(page: Page, theme: Theme) {
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await expect.poll(() => rootBackground(page)).toBe(canvas[theme]);
}

/** What the desktop window says of the system's scheme (src/desktop.ts). */
async function stateScheme(page: Page, colorScheme: Theme | "none") {
  await page.addInitScript((scheme) => {
    Reflect.set(window, "__ADE_DESKTOP__", {
      locale: "ru",
      ownFrame: false,
      colorScheme: scheme,
    });
  }, colorScheme);
}

/** The core's answer to `settings.get` of `theme`, over the control fixture. */
async function coreTheme(
  page: Page,
  answer: { value: Theme | "system"; configured: boolean },
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
  });
  await page.addInitScript((result) => {
    type Packet = { index: number; message: Uint8Array };
    type Bridge = {
      invoke(command: string, args: unknown): Promise<unknown>;
      transformCallback(callback: (packet: Packet) => void): number;
    };
    const target = window as unknown as { __TAURI_INTERNALS__?: Bridge };
    const asked = new Set<number>();
    const extend = (bridge: Bridge) => {
      const invoke = bridge.invoke.bind(bridge);
      bridge.invoke = (command, args) => {
        if (
          command === "core_send" &&
          args instanceof Uint8Array &&
          args[0] === 0
        ) {
          const frame = JSON.parse(
            new TextDecoder().decode(args.subarray(1)),
          ) as { id: number; op?: string; args?: { id?: string } };
          if (frame.op === "settings.get" && frame.args?.id === "theme")
            asked.add(frame.id);
        }
        return invoke(command, args);
      };
      const register = bridge.transformCallback.bind(bridge);
      bridge.transformCallback = (callback) =>
        register((packet) => {
          if (packet.message?.[0] !== 0) return callback(packet);
          const frame = JSON.parse(
            new TextDecoder().decode(packet.message.subarray(1)),
          ) as { id: number; t: string; ev: number };
          if (frame.t !== "res" || !asked.delete(frame.id))
            return callback(packet);
          const body = new TextEncoder().encode(
            JSON.stringify({
              t: "res",
              id: frame.id,
              ev: frame.ev,
              ok: true,
              result,
            }),
          );
          const message = new Uint8Array(body.length + 1);
          message.set(body, 1);
          callback({ ...packet, message });
        });
    };
    // Init scripts run in no set order, so the bridge may come after this.
    if (target.__TAURI_INTERNALS__) extend(target.__TAURI_INTERNALS__);
    else
      Object.defineProperty(target, "__TAURI_INTERNALS__", {
        configurable: true,
        set(bridge: Bridge) {
          extend(bridge);
          Object.defineProperty(target, "__TAURI_INTERNALS__", {
            configurable: true,
            writable: true,
            value: bridge,
          });
        },
      });
  }, answer);
}

async function open(page: Page, url: string) {
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    window.scrollTo(0, 0);
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(
      `${info.project.name}-${String(width)}-theme-${name}.png`,
    ),
    fullPage: true,
    animations: "disabled",
  });
}

test.describe("before the first paint", () => {
  // The app's script never arrives, so whatever theme the page has comes from
  // the document itself, before anything of the app could paint.
  test.beforeEach(async ({ page }) => {
    await page.route(/\/assets\/[^/]+\.js$/, (route) => route.abort());
  });

  test("the stored light choice is in force before the app's script runs", async ({
    page,
  }) => {
    await storeChoice(page, "light");
    await page.goto("/", { waitUntil: "load" });
    await expect(page.locator("[data-ui-ready]")).toHaveCount(0);
    await expectTheme(page, "light");
  });

  test("the stored dark choice wins over a light system", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "light" });
    await storeChoice(page, "dark");
    await page.goto("/", { waitUntil: "load" });
    await expectTheme(page, "dark");
  });

  test("the page's colour scheme and bar colour follow the theme", async ({
    page,
  }) => {
    await storeChoice(page, "light");
    await page.goto("/", { waitUntil: "load" });
    const meta = (name: string) => page.locator(`meta[name="${name}"]`);
    await expect(meta("color-scheme")).toHaveAttribute("content", "light");
    await expect(meta("theme-color")).toHaveAttribute("content", "#f3f4f8");
  });

  test("a desktop that states no preference starts dark", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "light" });
    await stateScheme(page, "none");
    await page.goto("/", { waitUntil: "load" });
    await expectTheme(page, "dark");
  });

  test("with no choice stored a light system starts light", async ({
    page,
  }) => {
    await page.emulateMedia({ colorScheme: "light" });
    await page.goto("/", { waitUntil: "load" });
    await expectTheme(page, "light");
  });
});

test("«Как в системе» follows a change of the system's scheme", async ({
  page,
}) => {
  await open(page, "/");
  await expectTheme(page, "dark");
  await page.emulateMedia({ colorScheme: "light" });
  await expectTheme(page, "light");
  await page.emulateMedia({ colorScheme: "dark" });
  await expectTheme(page, "dark");
});

test("«Как в системе» follows the scheme the desktop window sends", async ({
  page,
}) => {
  await open(page, "/");
  await expectTheme(page, "dark");
  const send = (scheme: string) =>
    page.evaluate((detail) => {
      window.dispatchEvent(new CustomEvent("ade-color-scheme", { detail }));
    }, scheme);
  await send("light");
  await expectTheme(page, "light");
  await send("none");
  await expectTheme(page, "dark");
});

/**
 * A control of each kind that colours itself with a transition: the current
 * item of the menu, a button and a switch.
 */
const controls = {
  menuItem:
    '.workspace > .sections .sections-nav .section-link[aria-current="page"]',
  button: ".language-setting .dropdown-button",
  switch: '.terminal-screen-reader input[role="switch"]',
} as const;

const controlNames = ["menuItem", "button", "switch"] as const;

function controlBackgrounds(page: Page) {
  return page.evaluate((selectors) => {
    const background = (selector: string) => {
      const element = document.querySelector(selector);
      return element ? getComputedStyle(element).backgroundColor : null;
    };
    return {
      menuItem: background(selectors.menuItem),
      button: background(selectors.button),
      switch: background(selectors.switch),
    };
  }, controls);
}

/** Shots of the same controls, as the window draws them. */
async function controlShots(page: Page) {
  const take = (selector: string) => shot(page.locator(selector));
  return {
    menuItem: await take(controls.menuItem),
    button: await take(controls.button),
    switch: await take(controls.switch),
  };
}

type ControlShots = Awaited<ReturnType<typeof controlShots>>;

/**
 * Each control is drawn as after a fresh start in the theme: the window may
 * keep the right computed colour and still paint the old one.
 */
async function expectDrawnAsFresh(
  page: Page,
  info: TestInfo,
  theme: Theme,
  fresh: ControlShots,
) {
  for (const control of controlNames) {
    let drawn = fresh[control];
    await expect
      .poll(
        async () => {
          drawn = await shot(page.locator(controls[control]));
          return drawn.equals(fresh[control]);
        },
        {
          message: `the ${control} is drawn as after a fresh start in ${theme}`,
        },
      )
      .toBe(true)
      .catch(async (error: unknown) => {
        await info.attach(`${theme}-${control}-fresh.png`, {
          body: fresh[control],
          contentType: "image/png",
        });
        await info.attach(`${theme}-${control}-after-the-change.png`, {
          body: drawn,
          contentType: "image/png",
        });
        throw error;
      });
  }
}

// Mac-4: a WebKit window kept the old theme's background on controls whose
// background-color has a transition, and they stopped following their own
// states, until it was opened again. A fresh start drew them right.
test("controls take the new theme's background in an open window, both ways, from the system and from «Настройки», and hover still animates", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const settings = "/?section=settings&settings=general";
  const fresh: Partial<
    Record<Theme, Awaited<ReturnType<typeof controlBackgrounds>>>
  > = {};
  const freshShots: Partial<Record<Theme, ControlShots>> = {};
  for (const theme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: theme });
    await open(page, settings);
    await expectTheme(page, theme);
    await expect(
      page.getByRole("switch", { name: /^Экранный диктор в терминале/ }),
    ).toBeVisible();
    fresh[theme] = await controlBackgrounds(page);
    freshShots[theme] = await controlShots(page);
  }
  const { dark, light } = fresh;
  const { dark: darkShots, light: lightShots } = freshShots;
  if (!dark || !light || !darkShots || !lightShots)
    throw new Error("both themes were measured");
  for (const control of controlNames) {
    expect(dark[control]).not.toBeNull();
    expect(light[control]).not.toBe(dark[control]);
  }

  // The window opened light, following the system; the system turns dark
  // and light again.
  await page.emulateMedia({ colorScheme: "dark" });
  await expectTheme(page, "dark");
  await expect.poll(() => controlBackgrounds(page)).toEqual(dark);
  await expectDrawnAsFresh(page, info, "dark", darkShots);
  await page.emulateMedia({ colorScheme: "light" });
  await expectTheme(page, "light");
  await expect.poll(() => controlBackgrounds(page)).toEqual(light);
  await expectDrawnAsFresh(page, info, "light", lightShots);

  // The owner changes it in «Настройки»: dark, light, then back to the
  // system's, which is dark by now.
  const themeChoice = page.getByRole("combobox", { name: "Тема" });
  const choose = async (name: string) => {
    await themeChoice.click();
    await page.getByRole("option", { name }).click();
    await expect(themeChoice).toContainText(name);
    await expect(themeChoice).toBeEnabled();
    // Away from the controls, so that none of them is hovered.
    await page.mouse.move(1430, 890);
  };
  await choose("Тёмная");
  await expectTheme(page, "dark");
  await expect.poll(() => controlBackgrounds(page)).toEqual(dark);
  await expectDrawnAsFresh(page, info, "dark", darkShots);
  await choose("Светлая");
  await expectTheme(page, "light");
  await expect.poll(() => controlBackgrounds(page)).toEqual(light);
  await expectDrawnAsFresh(page, info, "light", lightShots);
  await page.emulateMedia({ colorScheme: "dark" });
  await choose("Как в системе");
  await expectTheme(page, "dark");
  await expect.poll(() => controlBackgrounds(page)).toEqual(dark);
  await expectDrawnAsFresh(page, info, "dark", darkShots);

  const link = page
    .locator(
      '.workspace > .sections .sections-nav .section-link:not([aria-current="page"])',
    )
    .first();
  await link.evaluate((element, name) => {
    Reflect.set(window, name, false);
    element.addEventListener("transitionrun", (event) => {
      if (
        event instanceof TransitionEvent &&
        event.propertyName === "background-color"
      )
        Reflect.set(window, name, true);
    });
  }, "hoverAnimated");
  await link.hover();
  await expect
    .poll(() =>
      page.evaluate(
        (name) => Reflect.get(window, name) as boolean,
        "hoverAnimated",
      ),
    )
    .toBe(true);
});

test("a theme set in the core while the window was closed reaches the device's copy", async ({
  page,
}) => {
  await coreTheme(page, { value: "light", configured: true });
  await open(page, "/");
  await expectTheme(page, "light");
  expect(
    await page.evaluate((key) => localStorage.getItem(key), themeKey),
  ).toBe("light");
});

test("a theme reset in the core while the window was closed reaches the device's copy", async ({
  page,
}) => {
  await storeChoice(page, "light");
  await coreTheme(page, { value: "system", configured: false });
  await open(page, "/");
  await expectTheme(page, "dark");
  expect(
    await page.evaluate((key) => localStorage.getItem(key), themeKey),
  ).toBe("system");
});

test("a chosen theme stays when the system's scheme changes", async ({
  page,
}) => {
  await storeChoice(page, "dark");
  await open(page, "/");
  // The page tells its queries of a change in the order they were made, so
  // this one hears of it after the app has.
  await page.evaluate((name) => {
    Reflect.set(
      window,
      name,
      new Promise<boolean>((resolve) => {
        matchMedia("(prefers-color-scheme: light)").addEventListener(
          "change",
          (event) => resolve(event.matches),
          { once: true },
        );
      }),
    );
  }, "schemeSeen");
  await page.emulateMedia({ colorScheme: "light" });
  expect(
    await page.evaluate(
      (name) => Reflect.get(window, name) as Promise<boolean>,
      "schemeSeen",
    ),
  ).toBe(true);
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expectTheme(page, "dark");
});

test("«Тема» in «Настройки» switches the theme and keeps it after a reload", async ({
  page,
}) => {
  await open(page, "/?section=settings&settings=general");
  const choice = page.getByRole("combobox", { name: "Тема" });
  await expect(choice).toContainText("Как в системе");
  await choice.click();
  await page.getByRole("option", { name: "Светлая" }).click();
  await expectTheme(page, "light");
  expect(
    await page.evaluate((key) => localStorage.getItem(key), themeKey),
  ).toBe("light");
  await page.reload();
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expectTheme(page, "light");
  await expect(page.getByRole("combobox", { name: "Тема" })).toContainText(
    "Светлая",
  );
});

test("a running terminal takes the new theme's colours without a restart", async ({
  page,
}) => {
  await page.addInitScript(() => {
    window.ADE_RENDERER = "dom";
  });
  await page.goto("./?terminal=demo");
  const terminal = page.locator(".terminal-screen");
  const rows = terminal.locator(".xterm-rows");
  await expect(terminal).toHaveAttribute("data-attachment", "attached");
  await expect(rows).toContainText("Терминал готов");
  const colour = () =>
    rows.evaluate((element) => getComputedStyle(element).color);
  await expect.poll(colour).toBe(terminalText.dark);
  await page.emulateMedia({ colorScheme: "light" });
  await expect.poll(colour).toBe(terminalText.light);
  // The same attachment: the screen kept its text.
  await expect(terminal).toHaveAttribute("data-attachment", "attached");
  await expect(rows).toContainText("Терминал готов");
});

for (const theme of ["light", "dark"] as const) {
  for (const { width, height } of sizes) {
    test(`the four screens in ${theme} at ${width}px`, async ({
      page,
    }, info) => {
      await storeChoice(page, theme);
      await page.setViewportSize({ width, height });

      await open(page, "/");
      await expectTheme(page, theme);
      await capture(page, info, `${theme}-projects`);

      await open(page, "/?project=demo-lotos");
      await expect(
        page.getByRole("heading", { level: 2, name: "Лотос", exact: true }),
      ).toBeVisible();
      await capture(page, info, `${theme}-overview`);

      await open(page, "/?section=limits");
      await expect(page.locator(".usage")).toBeVisible();
      await capture(page, info, `${theme}-limits`);

      await open(page, "/?section=settings&settings=general");
      await page.getByRole("combobox", { name: "Тема" }).click();
      await expect(page.getByRole("option", { name: "Светлая" })).toBeVisible();
      await capture(page, info, `${theme}-settings`);
    });
  }
}

for (const { width, height } of sizes) {
  test(`a terminal in light at ${width}px`, async ({ page }, info) => {
    await storeChoice(page, "light");
    await page.addInitScript(() => {
      window.ADE_RENDERER = "dom";
    });
    await page.setViewportSize({ width, height });
    await page.goto("./?terminal=demo");
    const terminal = page.locator(".terminal-screen");
    await expect(terminal).toHaveAttribute("data-attachment", "attached");
    await expect(terminal.locator(".xterm-rows")).toContainText(
      "Терминал готов",
    );
    await expectTheme(page, "light");
    await capture(page, info, "light-terminal");
  });
}
