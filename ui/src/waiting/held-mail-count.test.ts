import { expect, test } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { ownerTerminalMail, UNREAD_WAIT, UNREAD_WAIT_ROUTING } from "./unread";

test("the limit line keeps the count without a second unread mark", () => {
  for (const features of [[], [UNREAD_WAIT, UNREAD_WAIT_ROUTING]]) {
    const row = (id: string) =>
      ownerTerminalMail(
        {
          unread_mail: true,
          unread_mail_count: 2,
          waits: { id, reason: "limit", since: "" },
        } as Common_Terminal,
        features,
        "worker",
      );
    for (const id of ["limit_dispatch:manual:1:10", "limit_undated:1:10"]) {
      expect(row(id).unread_mail).toBe(false);
      expect(row(id).unread_mail_count).toBe(2);
    }
    expect(row("limit:1:10").unread_mail_count).toBeUndefined();
  }
});
