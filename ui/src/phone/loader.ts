export class PhoneBuildError extends Error {}

export function buildPath(build: string | undefined): string {
  if (!build || !/^[a-z0-9][a-z0-9._+-]{0,127}$/i.test(build))
    throw new PhoneBuildError();
  const id = build.endsWith("-dev+unknown") ? "dev" : build;
  return `/ui/${encodeURIComponent(id)}/`;
}

/** An app's one stylesheet, beside its script. */
const stylePath = (path: string) => `${path}app.css`;

type PhoneModule = typeof import("./app");

/** What an app offers a page. Apps from before ADE-677 have no `openPhoneApp`. */
export type PhoneVersion = Pick<PhoneModule, "mountPhoneApp"> &
  Partial<Pick<PhoneModule, "openPhoneApp">>;

export type PhoneApp = PhoneVersion & {
  /** Until then the page may still turn out to need another build's app. */
  applyStyle(): void;
  removeStyle(): void;
};

export function phoneVersion(module: Partial<PhoneModule>): PhoneVersion {
  const { phoneMountVersion, mountPhoneApp, openPhoneApp } = module;
  if (phoneMountVersion !== 1 || typeof mountPhoneApp !== "function")
    throw new PhoneBuildError();
  return typeof openPhoneApp === "function"
    ? { mountPhoneApp, openPhoneApp }
    : { mountPhoneApp };
}

export async function loadPhoneApp(
  build: string | undefined,
): Promise<PhoneApp> {
  const path = buildPath(build);
  const script = `${path}app.js`;
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = stylePath(path);
  // Loaded now, in force only once the app is shown.
  css.media = "not all";
  let timeout: ReturnType<typeof setTimeout> | undefined;
  try {
    const loaded = new Promise<CSSStyleSheet>((resolve, reject) => {
      css.onload = () => {
        if (css.sheet) resolve(css.sheet);
        else reject(new PhoneBuildError());
      };
      css.onerror = () => reject(new PhoneBuildError());
    });
    const deadline = new Promise<never>((_, reject) => {
      timeout = setTimeout(() => reject(new PhoneBuildError()), 15_000);
    });
    document.head.append(css);
    const [module, sheet] = await Promise.race([
      Promise.all([
        import(/* @vite-ignore */ script) as Promise<Partial<PhoneModule>>,
        loaded,
      ]),
      deadline,
    ]);
    return {
      ...phoneVersion(module),
      // On the sheet, not on the link: WebKit requests a link's sheet again
      // when its `media` changes, and until the answer nothing styles the app.
      applyStyle: () => {
        sheet.media.mediaText = "all";
      },
      removeStyle: () => css.remove(),
    };
  } catch {
    css.remove();
    throw new PhoneBuildError();
  } finally {
    clearTimeout(timeout);
  }
}

/**
 * Switches off the page's own styles, which stand before the app's, and
 * returns the way back. The page is published apart from the apps, so a rule
 * this build has replaced would go on working under the new one (ADE-701).
 * The app's styles have to be in force already. A sheet that is only disabled
 * keeps its rules, so neither switch leaves a moment without styles.
 */
export function pageStylesOff(path: string): () => void {
  const own = new URL(stylePath(path), location.href).href;
  const sheets = [...document.styleSheets];
  const end = sheets.findIndex(({ href }) => href === own);
  const page = sheets.filter(({ href }, index) => href && index < end);
  for (const sheet of page) sheet.disabled = true;
  return () => {
    for (const sheet of page) sheet.disabled = false;
  };
}
