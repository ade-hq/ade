// Capture the requested native frames on the same seeded core as the display pass.
globalThis.ADE_E2E_DISPLAY_PASS = async ({
  all,
  call,
  open,
  openProject,
  openSettings,
  projectPanel,
  shown,
  text,
  until,
}) => {
  const [width, height] = globalThis.ADE_E2E_FRAME_SIZE;
  const capture = async (name) => {
    await document.fonts.ready;
    await new Promise((ready) =>
      requestAnimationFrame(() => requestAnimationFrame(ready)),
    );
    await call("e2e_shot", { name: `ade-768-ru-${name}-${width}x${height}` });
    const right = document.documentElement.scrollWidth;
    await call("e2e_log", {
      line: `frame ${name} at ${window.innerWidth}x${window.innerHeight}; document width ${right}`,
    });
  };
  const visible = (selector) =>
    until(selector, () => all(selector).find(shown));
  const click = async (selector, label) => {
    (
      await until(label, () =>
        all(selector).find((item) => shown(item) && text(item) === label),
      )
    ).click();
  };
  if (window.innerWidth !== width || window.innerHeight !== height)
    throw new Error(
      `expected ${width}x${height}, got ${window.innerWidth}x${window.innerHeight}`,
    );

  await openSettings("folder");
  await click(".projects-root-settings button", "Изменить папку");
  await visible(".projects-root-settings input");
  await capture("settings");
  if (width !== 800) return;

  await open("projects");
  await click("#projects button", "Новый проект");
  const nameField = await visible(".wizard-card[data-step=name] input");
  nameField.scrollIntoView({ block: "center", behavior: "instant" });
  await new Promise((ready) => setTimeout(ready, 350));
  await capture("wizard");
  (await visible(".wizard-head button")).click();

  const fixture = JSON.parse(
    await call("e2e_wait", { name: "display-pass-ready", timeoutMs: 5000 }),
  );
  await openProject(fixture.sandbox);
  const overview = await projectPanel("Обзор");
  await visible(".ov-pm-body");
  await capture("overview");
  const pm = await until("the sandbox PM terminal button", () =>
    all('[data-block="pm"] button', overview).find(
      (item) => shown(item) && text(item) === "Открыть терминал",
    ),
  );
  pm.click();
  const terminal = await visible(
    '.terminal-screen[data-attachment="attached"]',
  );
  terminal.scrollIntoView({ block: "center", behavior: "instant" });
  await until("the visible terminal grid", () => {
    const screen = terminal.querySelector(".xterm-screen");
    if (!screen || Number(terminal.dataset.rows) < 1) return false;
    const box = screen.getBoundingClientRect();
    return box.top >= 0 && box.bottom <= window.innerHeight + 1;
  });
  await call("e2e_log", {
    line: `terminal grid ${terminal.dataset.cols}x${terminal.dataset.rows} at ${width}x${height}`,
  });
  await capture("terminals");
};
