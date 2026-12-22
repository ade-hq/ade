import { fromBase64 } from "../ipc/wire";

/** The most text a program may put on the clipboard, in bytes. */
export const COPY_LIMIT = 1024 * 1024;

/**
 * What a program's OSC 52, «selection;base64», asks to copy. A request to read
 * («?»), an empty or broken one and one for another selection ask for nothing.
 */
export function programCopy(
  data: string,
): { text: string } | "too-large" | undefined {
  const [selection, payload, ...rest] = data.split(";");
  if (
    selection === undefined ||
    !payload ||
    rest.length ||
    // «s» and none name the terminal's choice; «p» alone is the selection a
    // middle click pastes, which a web page cannot set.
    !(selection === "" || /[cs]/.test(selection))
  )
    return undefined;
  if (payload.length > Math.ceil(COPY_LIMIT / 3) * 4) return "too-large";
  try {
    const text = new TextDecoder().decode(fromBase64(payload));
    return text ? { text } : undefined;
  } catch {
    return undefined;
  }
}

/** Copies without a press, where the browser lets the page do that. */
export async function copyUnasked(text: string): Promise<boolean> {
  try {
    if (!navigator.clipboard?.writeText) return false;
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/**
 * Copies during a press. LAN HTTP has no async clipboard API, so a hidden
 * field and the legacy command stand in for it there.
 */
export async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard) return copyUnasked(text);
  const focused = document.activeElement;
  const field = document.createElement("textarea");
  field.value = text;
  field.readOnly = true;
  field.setAttribute("aria-hidden", "true");
  field.style.cssText = "position:fixed;top:0;left:0;opacity:0";
  document.body.append(field);
  try {
    field.focus({ preventScroll: true });
    field.setSelectionRange(0, text.length);
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    field.remove();
    if (focused instanceof HTMLElement) focused.focus({ preventScroll: true });
  }
}
