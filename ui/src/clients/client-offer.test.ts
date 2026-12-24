// ADE-572: OpenCode in the forms that start an agent, by what the core has and what it found.
import { expect, test } from "vitest";
import { accountClients } from "../accounts/clients";
import { clientOffer, type ClientOffer } from "./client-offer";

const codex = { client: "codex" } as const;
const openCode = { client: "open_code2" } as const;

/** The core's word on OpenCode where it starts it, and where it does not (macOS, Windows). */
const here = (installed: boolean) => [{ ...openCode, installed }];
const elsewhere = [
  { ...openCode, installed: false, launch_available: false },
] as const;

test.each([
  ["with an account", [codex, openCode], undefined, "open"],
  ["with an account, on a computer", [openCode], here(true), "open"],
  ["installed, without an account", [codex], here(true), "needsAccount"],
  ["not installed, as every other client", [codex], here(false), "open"],
  ["on a system it does not start on", [], elsewhere, "none"],
  ["with an account of another system", [openCode], elsewhere, "none"],
  ["before the core has answered", [codex], undefined, "none"],
  ["with a core that does not know it", [], [], "none"],
] as const)("OpenCode %s", (_, accounts, found, offer: ClientOffer) => {
  expect(clientOffer("open_code2", accounts, found)).toBe(offer);
});

test("no other client waits for an account or for the core's answer", () => {
  for (const client of accountClients.filter((each) => each !== "open_code2"))
    for (const found of [undefined, [{ client, installed: false }]])
      expect(clientOffer(client, [], found)).toBe("open");
});
