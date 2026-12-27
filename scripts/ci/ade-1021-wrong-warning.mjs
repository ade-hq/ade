import { readFileSync, writeFileSync } from "node:fs";

const [place, form] = process.argv.slice(2);
if (form !== "possible" && form !== "unknown")
  throw new Error("Invalid warning form");
const name = form === "possible" ? "overagePossible" : "overageUnknown";
const path = "ui/e2e/roster-start.spec.ts";
const original = readFileSync(path, "utf8");
const wrongAccount = '"Other subscription"';
const edits = {
  "no-extra": [
    "        for (const [words, count] of lines)\n          await expect(\n            row(page, tab)",
    `        if (account.kind === "subscription" && account.sign_in.method === "claude.ai" && account.overage === "none") await wrongWarning(row(page, tab), charge.${name}(${wrongAccount}));\n`,
  ],
  "oauth-none": [
    "        for (const [words, count] of lines)\n          await expect(\n            heading.getByText",
    `        if (account.sign_in.method === "oauth_token" && account.overage === "none") await wrongWarning(heading, charge.${name}(${wrongAccount}));\n`,
  ],
  "oauth-possible": [
    "        for (const [words, count] of lines)\n          await expect(\n            heading.getByText",
    `        if (account.sign_in.method === "oauth_token" && account.overage === "possible") await wrongWarning(heading, charge.${name}(${wrongAccount}));\n`,
  ],
  "switched-account": [
    "      for (const [words, count] of accountChargeLines(\n        charge,",
    `      await wrongWarning(row(page, updated), charge.${name}(${wrongAccount}));\n`,
  ],
  "opencode-row": [
    "      for (const [line, count] of lines) {\n        // Both starts",
    `      if (!warning) await wrongWarning(row(page, tab), words.${name}(${wrongAccount}));\n`,
  ],
  "opencode-tab": [
    "      for (const [line, count] of lines) {\n        await expect(\n          header.getByText",
    `      if (!warning) await wrongWarning(header, words.${name}(${wrongAccount}));\n`,
  ],
};
const edit = edits[place];
if (!edit) throw new Error("Invalid assertion location");
const [marker, injection] = edit;
if (original.split(marker).length !== 2)
  throw new Error("Assertion location changed");
const helper = `\nasync function wrongWarning(scope: Locator, text: string) {
  await scope.evaluate((element, warning) => {
    const notice = document.createElement("p");
    notice.textContent = warning;
    notice.dataset.ade1021WrongAccount = "true";
    element.append(notice);
  }, text);
  await expect(scope.locator("[data-ade1021-wrong-account]")).toHaveText(text);
  console.log("ADE-1021 wrong account was rendered: " + text);
}\n`;
writeFileSync(path, original.replace(marker, injection + marker) + helper);
