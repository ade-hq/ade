import { expect, test } from "vitest";
import { flush } from "solid-js";
import { language, setLanguage } from "../strings";
import type { Common_TaskMail } from "../ipc/wire.generated";
import { deliveryLabel } from "./TaskParts";
import { messageOf } from "./task-wire";

test("a letter that waits for its agent’s payer says why, and an ordinary one says as before", () => {
  const previous = language();
  const label = (kept?: "key" | "unknown" | "asking") => {
    const mail = {
      id: "m1",
      from: { kind: "role", role_id: "lead" },
      to: { kind: "role", role_id: "worker" },
      kind: "note",
      text: "Read the page",
      reply_to: null,
      sent_at: "2026-12-13T00:00:00.000Z",
      delivery: {
        state: "queued",
        reach: "on_read",
        failed: null,
        ...(kept ? { kept } : {}),
      },
    } as Common_TaskMail;
    return deliveryLabel(messageOf(mail, new Set()));
  };
  try {
    setLanguage("ru");
    flush();
    const usual = label();
    expect(usual).not.toContain("оплачива");
    expect(label("key")).toBe(
      "ждёт: работа агента может оплачиваться по ключу API",
    );
    expect(label("unknown")).toBe(
      "ждёт: неизвестно, кто оплачивает работу агента",
    );
    expect(label("asking")).toBe(
      "ждёт: adehq выясняет, кто оплачивает работу агента",
    );
    setLanguage("en");
    flush();
    expect(label("key")).toBe(
      "waiting: the agent’s work may be billed to an API key",
    );
    expect(label("unknown")).toBe(
      "waiting: it is not known who pays for the agent’s work",
    );
    expect(label("asking")).toBe(
      "waiting: adehq is asking who pays for the agent’s work",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});
