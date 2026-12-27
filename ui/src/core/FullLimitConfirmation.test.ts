import { children, createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import { FullLimitQuestionContent } from "./FullLimitConfirmation";

test("a second limit question shows its own account without an empty render", () => {
  const first = {
    kind: "unknown" as const,
    accountId: "account-1",
    accountName: "First subscription",
    offerId: "offer-1",
    mayChargeExtra: true,
    resume: true,
  };
  const second = {
    ...first,
    accountId: "account-2",
    accountName: "Second subscription",
    offerId: "offer-2",
  };
  const { shown, setOffer, dispose } = createRoot((dispose) => {
    const [offer, setOffer] = createSignal(first);
    const shown = children(() =>
      FullLimitQuestionContent({
        get offer() {
          return offer();
        },
        children: (question) => question.accountName,
      }),
    );
    return { shown, setOffer, dispose };
  });
  try {
    expect(shown()).toBe(first.accountName);
    setOffer(second);
    flush();
    expect(shown()).toBe(second.accountName);
  } finally {
    dispose();
  }
});
