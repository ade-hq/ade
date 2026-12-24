// English sentences that the browser cases check in Russian only: what those cases do needs one
// language, and words need no browser. Each test names the browser file it completes.
import { flush } from "solid-js";
import { beforeAll, expect, test } from "vitest";
import { catalogs, setLanguage } from "../strings";

beforeAll(() => {
  setLanguage("en");
  flush();
});

const { en } = catalogs;

test("limit-reset: the state of a role at its limit", () => {
  expect(en.terminal.role.limitWasReset).toBe("Limit reset");
  expect(en.terminal.role.state.at_limit).toBe("Limit reached");
  expect(en.control.role.unverified).toBe("Launch not confirmed");
});
