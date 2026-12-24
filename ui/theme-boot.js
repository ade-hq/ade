// ADE-204: the theme in force before the first paint. `vite.config.ts` puts
// this script into both entry pages. It applies the rule of
// `src/shell/themes.ts`, which takes over once the app loads: the device's
// copy of the choice, else the scheme the desktop states, else the page's
// colour scheme, else dark.
{
  const canvas = { dark: "__CANVAS_DARK__", light: "__CANVAS_LIGHT__" };
  let choice = null;
  try {
    choice = localStorage.getItem("ade.ui.theme.v1");
  } catch {
    // Storage can be unavailable; the system's scheme decides.
  }
  const stated = window.__ADE_DESKTOP__?.colorScheme;
  let theme = "dark";
  if (choice === "dark" || choice === "light") theme = choice;
  else if (stated === "dark" || stated === "light") theme = stated;
  else if (
    stated !== "none" &&
    matchMedia("(prefers-color-scheme: light)").matches
  )
    theme = "light";
  document.documentElement.dataset.theme = theme;
  document.querySelector('meta[name="color-scheme"]').content = theme;
  document.querySelector('meta[name="theme-color"]').content = canvas[theme];
}
