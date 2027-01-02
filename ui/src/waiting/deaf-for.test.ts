// Whom it concerns that an agent does not listen for messages (tasks.md 3.6).
import { expect, test } from "vitest";
import { deafFor, UNREAD_WAIT, UNREAD_WAIT_ROUTING } from "./unread";

const routing = [UNREAD_WAIT, UNREAD_WAIT_ROUTING];
const task = {};
const unread = { id: "unread:1:1", reason: "unread", since: "" } as const;

test.each(["worker", "reviewer"] as const)(
  "a %s concerns the team until its letter is the person's or its task stands",
  (set) => {
    expect(deafFor(routing, set, task, undefined)).toBe("team");
    expect(deafFor(routing, set, task, unread)).toBe("person");
    expect(deafFor(routing, set, null, undefined)).toBe("team");
    expect(deafFor(routing, set, null, unread)).toBe("person");
    expect(deafFor(routing, set, { ended: {} }, undefined)).toBe("person");
    expect(deafFor(routing, set, { ended: null, warning: {} }, undefined)).toBe(
      "person",
    );
    expect(deafFor(routing, set, undefined, undefined)).toBe("reading");
    expect(deafFor(routing, set, undefined, unread)).toBe("person");
    // An earlier core does not say whom it tells.
    expect(deafFor([UNREAD_WAIT], set, task, undefined)).toBe("unsaid");
  },
);

test.each(["pm", "lead", "duty", "agent", undefined] as const)(
  "a main role (%s) concerns the person, whatever it holds",
  (set) => {
    expect(deafFor(routing, set, task, undefined)).toBe("person");
    expect(deafFor([], set, null, undefined)).toBe("person");
  },
);
