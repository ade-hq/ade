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
  await visible("section.wizard");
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
  await visible('.terminal-screen[data-attachment="attached"]');
  await capture("terminals");

  await call("e2e_request_window_size", { width: 640, height: 480 });
  await new Promise((resolve) => setTimeout(resolve, 500));
  await call("e2e_log", {
    line: `requested 640x480; the Weston kiosk reports ${window.innerWidth}x${window.innerHeight}`,
  });
};
