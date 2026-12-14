import { createSignal } from "solid-js";
import { desktopWindow } from "./desktop";
import { en } from "./i18n/en";
import { ru } from "./i18n/ru";

export const languages = ["en", "ru"] as const;
export type Language = (typeof languages)[number];
export const languageKey = "ade.ui.language.v1";
export const catalogs: Record<Language, typeof en> = { en, ru };

function isLanguage(value: unknown): value is Language {
  return value === "ru" || value === "en";
}

export function systemLanguage(locale: string): Language {
  const base = locale.toLowerCase().split("-")[0];
  return isLanguage(base) ? base : "en";
}

function initialLanguage(): Language {
  try {
    const saved = localStorage.getItem(languageKey);
    if (isLanguage(saved)) return saved;
  } catch {
    // Storage can be unavailable in the webview or browser.
  }
  // The desktop window passes the system locale: WebKitGTK's
  // navigator.language misses LANGUAGE and LC_MESSAGES (window_frame.rs).
  return systemLanguage(
    desktopWindow()?.locale ?? globalThis.navigator?.language ?? "",
  );
}

const [current, selectLanguage] = createSignal(initialLanguage());
export const language = current;

export function setLanguage(value: string): void {
  if (value === "system") {
    selectLanguage(
      systemLanguage(
        desktopWindow()?.locale ?? globalThis.navigator?.language ?? "",
      ),
    );
    try {
      localStorage.removeItem(languageKey);
    } catch {
      // The current window uses the system language.
    }
    return;
  }
  if (!isLanguage(value)) return;
  selectLanguage(value);
  try {
    localStorage.setItem(languageKey, value);
  } catch {
    // The selection still applies to this window.
  }
}

/**
 * Keep catalog groups stable so components can alias them at module scope.
 * Reading a leaf in a Solid expression subscribes to the active language.
 */
function liveCatalog<T extends object>(shape: T, selected: () => T): T {
  const branches = new Map<PropertyKey, object>();
  return new Proxy(shape, {
    get(target, key) {
      const value: unknown = Reflect.get(target, key);
      if (!value || typeof value !== "object")
        return Reflect.get(selected(), key);

      let branch = branches.get(key);
      if (!branch) {
        branch = liveCatalog(
          value,
          () => Reflect.get(selected(), key) as object,
        );
        branches.set(key, branch);
      }
      return branch;
    },
  });
}

export const strings = liveCatalog(en, () => catalogs[language()]);
