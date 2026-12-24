import { mark } from "../ipc/client";

export class PhoneBuildError extends Error {}

export function buildPath(build: string | undefined): string {
  if (!build || !/^[a-z0-9][a-z0-9._+-]{0,127}$/i.test(build))
    throw new PhoneBuildError();
  const id = build.endsWith("-dev+unknown") ? "dev" : build;
  return `/ui/${encodeURIComponent(id)}/`;
}

export async function loadPhoneApp(build: string | undefined) {
  mark("app files asked");
  const path = buildPath(build);
  const script = `${path}app.js`;
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = `${path}app.css`;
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
        import(/* @vite-ignore */ script) as Promise<typeof import("./app")>,
        loaded,
      ]),
      deadline,
    ]);
    mark("app files here");
    if (
      module.phoneMountVersion !== 1 ||
      typeof module.mountPhoneApp !== "function"
    )
      throw new PhoneBuildError();
    return { mount: module.mountPhoneApp, removeStyle: () => css.remove() };
  } catch {
    css.remove();
    throw new PhoneBuildError();
  } finally {
    clearTimeout(timeout);
  }
}
