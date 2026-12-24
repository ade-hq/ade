import { mark } from "../ipc/client";

export class PhoneBuildError extends Error {}

export function buildPath(build: string | undefined): string {
  if (!build || !/^[a-z0-9][a-z0-9._+-]{0,127}$/i.test(build))
    throw new PhoneBuildError();
  const id = build.endsWith("-dev+unknown") ? "dev" : build;
  return `/ui/${encodeURIComponent(id)}/`;
}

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
  mark("app files asked");
  const path = buildPath(build);
  const script = `${path}app.js`;
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = `${path}app.css`;
  // Loaded now, in force only once the app is shown.
  css.media = "not all";
  let timeout: ReturnType<typeof setTimeout> | undefined;
  try {
    const loaded = new Promise<void>((resolve, reject) => {
      css.onload = () => resolve();
      css.onerror = () => reject(new PhoneBuildError());
    });
    const deadline = new Promise<never>((_, reject) => {
      timeout = setTimeout(() => reject(new PhoneBuildError()), 15_000);
    });
    document.head.append(css);
    const [module] = await Promise.race([
      Promise.all([
        import(/* @vite-ignore */ script) as Promise<Partial<PhoneModule>>,
        loaded,
      ]),
      deadline,
    ]);
    mark("app files here");
    return {
      ...phoneVersion(module),
      applyStyle: () => {
        css.media = "all";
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
