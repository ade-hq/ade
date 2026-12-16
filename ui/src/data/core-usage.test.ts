import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { unavailableUsage } from "./core-usage";

test("phone usage only suggests an update for a known older core", () => {
  const own = "0.1.0-100+0123456789ab";
  const message = (core: string | null) =>
    unavailableUsage("phone", { own, core, remedy: "restart" });
  const older = message("0.1.0-99+abcdef012345");
  expect(en.usage.problems[older]).toContain("Update or restart");
  expect(ru.usage.problems[older]).toContain("Обновите или перезапустите");

  for (const core of [
    own,
    "0.1.0-100+abcdef012345",
    "0.1.0-101+abcdef012345",
    "0.1.0-dev+unknown",
    null,
  ]) {
    const problem = message(core);
    expect(en.usage.problems[problem]).toBe(
      "This device did not get access to limits and usage.",
    );
    expect(ru.usage.problems[problem]).toBe(
      "Это устройство не получило доступ к лимитам и расходу.",
    );
  }
  expect(unavailableUsage("phone", null)).toBe("unsupported");
});

test("owner usage suggests an update if the core lacks usage operations", () => {
  expect(unavailableUsage("owner", null)).toBe("older_core");
});
