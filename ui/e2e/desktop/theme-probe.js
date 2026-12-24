// ADE-641 probe, not for main. Loaded before real-core.js by theme-probe.sh,
// in the place of the display pass: changes the theme of the open window and
// keeps pictures of the whole window, with its transitions running. The next
// window of the probe opens in the theme the last one ended with, so its
// first picture shows how that theme is to look.
//
// The system's way has two halves here, as on a desktop: GTK's own theme
// changes under the page (theme-probe.sh sets it when a note asks), and the
// page hears the scheme from its window. No portal runs on the runner, so the
// page sends itself the message that window_frame.rs sends after a portal's.
globalThis.ADE_E2E_DISPLAY_PASS = async ({
  all,
  call,
  openSettings,
  shown,
  text,
  until,
}) => {
  const part = globalThis.ADE_THEME_PROBE;
  const root = document.documentElement;
  const log = (line) => call("e2e_log", { line: `theme ${line}` });
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const controls = {
    menuItem:
      '.workspace > .sections .sections-nav .section-link[aria-current="page"]',
    settingsItem: '.settings-link[aria-current="page"]',
    button: ".language-setting .dropdown-button",
    switch: '.terminal-screen-reader input[role="switch"]',
  };
  /** The longest transition of the controls is 160 ms; then a few seconds. */
  const afterChange = 5_000;

  let ran = {};
  for (const type of ["transitionrun", "transitionend", "transitioncancel"])
    document.addEventListener(
      type,
      (event) => {
        if (event.propertyName !== "background-color" || event.pseudoElement)
          return;
        for (const [name, selector] of Object.entries(controls))
          if (event.target instanceof Element && event.target.matches(selector))
            ran[`${name} ${type}`] = (ran[`${name} ${type}`] ?? 0) + 1;
      },
      true,
    );

  /** The picture comes first: reading styles could repair what it shows. */
  const look = async (name) => {
    if (!(await call("e2e_shot", { name })))
      throw new Error("this run takes no pictures");
    const seen = {};
    for (const [control, selector] of Object.entries(controls)) {
      const element = document.querySelector(selector);
      if (!shown(element)) throw new Error(`no ${control} in the window`);
      const { x, y, width, height } = element.getBoundingClientRect();
      seen[control] = {
        box: [x, y, width, height].map(Math.round),
        computed: getComputedStyle(element).backgroundColor,
      };
    }
    await log(
      `${name}: ${root.dataset.theme}, page ${getComputedStyle(root).backgroundColor}, ${JSON.stringify(seen)}`,
    );
  };

  const change = async (name, theme, way) => {
    ran = {};
    await way();
    await until(`the ${theme} theme`, () => root.dataset.theme === theme);
    await sleep(afterChange);
    await log(`${name} transitions: ${JSON.stringify(ran)}`);
    await look(name);
  };

  let asked = 0;
  const system = (scheme) => async () => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    asked += 1;
    await call("e2e_note", { name: `theme-system-${asked}`, text: scheme });
    const end = Date.now() + 8_000;
    while (media.matches !== (scheme === "dark") && Date.now() < end)
      await sleep(50);
    await log(
      `the page's own reading of the system ${media.matches === (scheme === "dark") ? "turned" : "did not turn"} ${scheme}`,
    );
    window.dispatchEvent(
      new CustomEvent("ade-color-scheme", { detail: scheme }),
    );
  };

  const choose = (name) => async () => {
    const button = await until("the button of «Тема»", () =>
      document.querySelector(".theme-setting .dropdown-button:not(:disabled)"),
    );
    button.click();
    const option = await until(`«${name}» in the list`, () =>
      all('[role="option"]').find(
        (element) => shown(element) && text(element) === name,
      ),
    );
    option.click();
  };

  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  await log(
    `window ${part}: reduced motion ${reduced}, prefers dark ${matchMedia("(prefers-color-scheme: dark)").matches}, visible ${document.visibilityState}, focus ${document.hasFocus()}, ${navigator.userAgent}`,
  );
  if (reduced)
    throw new Error("reduced motion is on, so the page has no transitions");
  await openSettings("general");
  await until("the controls of General", () =>
    Object.values(controls).every((selector) =>
      shown(document.querySelector(selector)),
    ),
  );
  await sleep(2_000);

  if (part === 1) {
    await look("1-start-dark");
    await change("2-system-light-after", "light", system("light"));
    await change("3-system-dark-after", "dark", system("dark"));
    await change("4-settings-light-after", "light", choose("Светлая"));
  } else if (part === 2) {
    await look("5-light-anew");
    await change("6-settings-dark-after", "dark", choose("Тёмная"));
  } else {
    await look("7-dark-anew");
  }
  await log(`window ${part} is done`);
};
