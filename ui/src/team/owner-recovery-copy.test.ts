import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

test("project status supplies the program name for charge-wait recovery copy", () => {
  const statusPage = readFileSync(
    new URL("./OwnerPages.tsx", import.meta.url),
    "utf8",
  );
  expect(statusPage).toContain("recoveryStatus(role.recovery, role.client)");
});
