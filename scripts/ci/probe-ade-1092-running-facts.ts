test("ADE-1092 ru 390 frame of the running terminal header", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const saved = stopped(1, longName);
  const tab = {
    ...saved,
    state: "running",
    exit: null,
    accounts: [
      {
        client: "claude_code",
        account_id: paidAccount.id,
        resolved_by: "explicit",
      },
    ],
    agent: { ...saved.agent, state: "waiting_input" },
  } satisfies Common_Terminal;
  await open(page, [tab], {
    accounts: [includedAccount, ...accounts.slice(1), paidAccount],
    planPreviews: { [tab.agent.role_id]: chosenPreview(paidAccount) },
  });
  await opener(page, tab).click();
  const header = page.locator(".role-tab-header");
  await expect(header.locator(".role-tab-state")).toHaveAttribute(
    "data-state",
    "waiting_input",
  );
  await expect(header.locator(".role-tab-account dd")).toHaveText(
    paidAccount.label,
  );
  await expect(page.locator(".role-view-terminal")).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  await shot(page, {
    path: "artifacts/ade-1092/running-ru-390.png",
    animations: "disabled",
  });
});
