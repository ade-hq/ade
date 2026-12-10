// The accounts screen's own lines for the core's refusals (accounts.md 6.4).
import type { ErrorTexts } from "../core/errors";
import { strings } from "../strings";

const text = strings.accounts;

export const accountErrorText: ErrorTexts = (code, details) => {
  if (code === "invalid_argument" && details.reason === "home_fixed")
    return text.errors.home_fixed;
  if (code === "conflict" && details.state === "in_use")
    return text.errors.in_use;
  return text.errors[code];
};
