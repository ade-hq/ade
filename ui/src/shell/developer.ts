// Whether «Настройки» shows the developer section in the owner's own app
// (ADE-73). Off by default; demo data on screen shows it regardless, as the
// way back to «Мои проекты».
import { createSignal } from "solid-js";

const key = "ade.ui.developer.v1";

function saved(): boolean {
  try {
    return localStorage.getItem(key) === "true";
  } catch {
    return false;
  }
}

const [developerMode, selectDeveloperMode] = createSignal(saved());
export { developerMode };

export function setDeveloperMode(enabled: boolean): void {
  selectDeveloperMode(enabled);
  try {
    localStorage.setItem(key, String(enabled));
  } catch {
    // Keep the choice for this window if storage is unavailable.
  }
}
