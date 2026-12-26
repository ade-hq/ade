const frameCases = [
  { surface: "waiting", width: 390, height: 844, paid: true },
  { surface: "waiting", width: 800, height: 600, paid: false },
  { surface: "waiting", width: 1440, height: 900, paid: true },
  { surface: "tab", width: 390, height: 844, paid: true, refuse: true },
  { surface: "tab", width: 1440, height: 900, paid: false },
  { surface: "menu", width: 800, height: 600, paid: true },
  { surface: "menu", width: 1440, height: 900, paid: false },
  { surface: "replace", width: 390, height: 844, paid: true },
  { surface: "replace", width: 800, height: 600, paid: false },
] as const;

for (const frame of frameCases) {
  const { surface, width, height, paid } = frame;
  test(
    `Legacy account frames: ${surface} at ${width}`,
    { tag: "@webkit" },
    async ({ page }, info) => {
      await addLateAnswers(page, "account.resolve");
      const title =
        surface === "waiting"
          ? "Разработчик переводов"
          : "Разработчик международных переводов";
      const terminal: Common_Terminal = {
        ...legacyStopped(surface === "menu"),
        state: surface === "menu" ? "running" : "exited",
        title,
        title_user: title,
      };
      const agent = terminal.agent!;
      terminal.agent = {
        ...agent,
        model: "gpt-5.6",
        state: surface === "menu" ? "waiting_input" : "ended",
      };
      const candidate: Common_Account = paid
        ? {
            ...legacyKey,
            label:
              surface === "replace" && width === 390
                ? "КлючМеждународныхПереводовДляОбработкиПлатежейИРасчётовКоманды"
                : "Ключ для международных переводов и расчётов",
          }
        : {
            ...legacyIncluded,
            label: "Подписка команды международных расчётов",
          };
      const previous: Common_Account = {
        ...chosen,
        kind: "subscription",
        label: "Подписка команды международных переводов",
        overage: "possible",
        sign_in: { ...legacyIncluded.sign_in },
      };
      const refuses = "refuse" in frame;
      const attached = {
        ...terminal,
        state: surface === "waiting" ? ("closed" as const) : terminal.state,
        accounts: [resolvedLaunch(candidate, "role").binding],
      };
      const savedRole = savedLegacyRole(attached);
      const waitingRole = {
        ...savedRole,
        id: "01a254bc-f780-7913-8913-000000000003",
        key: "waiting",
        terminal_id: null,
        state: "never_started" as const,
        session: null,
      };
      const view = await open(
        page,
        "ru",
        width,
        {
          previews: byPlan,
          unplanned: true,
          terminal:
            surface === "waiting" ? { ...attached, agent: null } : attached,
          accounts: [candidate, previous],
          roles: surface === "waiting" ? [waitingRole] : [savedRole],
          refusals: refuses ? [accountChanged(candidate, previous)] : [],
        },
        surface === "waiting" ? "agents" : "terminals",
        surface === "menu",
      );
      await page.setViewportSize({ width, height });
      if (surface === "menu") {
        await page
          .locator("button.role-tab-dialog")
          .filter({ visible: true })
          .click();
        await expect(
          page.getByText("В записи сессии пока нет сообщений."),
        ).toBeVisible();
      }
      if (surface === "menu" || surface === "replace") await view.openMenu();
      if (surface === "replace") {
        await view.menu
          .getByRole("button", { name: view.handover.menu, exact: true })
          .click();
        await page
          .getByRole("radio", { name: view.handover.fresh, exact: true })
          .check();
      }
      await answerIsLate(page);
      await answerWith(
        page,
        "account.resolve",
        resolvedLaunch(candidate, surface === "replace" ? "explicit" : "role"),
      );
      await releaseAnswers(page);

      const action =
        surface === "waiting"
          ? page
              .locator(".agent-row-waiting")
              .getByRole("button", { name: ru.team.roster.live.start(title) })
          : surface === "menu"
            ? view.menu.getByRole("button", { name: view.role.newSession })
            : surface === "replace"
              ? page.locator(".handover-panel").getByRole("button", {
                  name: view.handover.submit,
                  exact: true,
                })
              : page.getByRole("button", {
                  name: view.role.start,
                  exact: true,
                });
      const description =
        surface === "replace"
          ? view.words.newChosen(candidate.label)
          : view.words.startsOn(candidate.label, view.words.roleAccount);
      await expect(action).toHaveAccessibleDescription(
        paid
          ? new RegExp(`${description}.*Аккаунт платный`)
          : new RegExp(description),
      );
      if (!paid)
        await expect(action).not.toHaveAccessibleDescription(
          /Аккаунт платный|Сверх подписки|Аккаунт может/,
        );
      await action.scrollIntoViewIfNeeded();
      await expect(
        page.getByText("Не удалось подключить терминал.", { exact: true }),
      ).toHaveCount(0);
      if (surface === "replace" && width === 390) {
        const hint = page.locator(".handover-panel .legacy-account-hint");
        await expect(hint).toBeVisible();
        await expect
          .poll(() =>
            hint.evaluate((element) => {
              const style = getComputedStyle(element);
              if (
                style.overflowWrap !== "break-word" ||
                style.minInlineSize !== "0px"
              )
                throw new Error("The account line does not wrap in its grid");
              return element.scrollWidth - element.clientWidth;
            }),
          )
          .toBe(0);
      }
      if (!refuses)
        await shot(page, {
          path: info.outputPath(`ade-913-ru-${width}-${surface}.png`),
        });

      if (refuses) {
        await holdAnswers(page, "account.resolve");
        await action.click();
        await answerIsLate(page);
        await answerWith(
          page,
          "account.resolve",
          resolvedLaunch(previous, "project"),
        );
        await releaseAnswers(page);
        const refusal = page.locator(".launch-refusal");
        await expect(refusal).toContainText(
          view.words.resolvedChanged(candidate.label, previous.label),
        );
        await expect(action).toHaveAccessibleDescription(
          /Сверх подписки возможна доплата/,
        );
        await refusal.scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath(`ade-913-ru-${width}-refusal.png`),
        });
      }
    },
  );
}

test(
  "Legacy account frames: saved card checking at 390",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await addLateAnswers(page, "account.resolve");
    const role = {
      ...legacySavedPm,
      title: "Руководитель международных переводов",
    };
    await open(
      page,
      "ru",
      390,
      {
        previews: byPlan,
        unplanned: true,
        terminal: { ...legacyStopped(false), state: "closed", agent: null },
        accounts: [legacyIncluded],
        roles: [role],
      },
      "agents",
      false,
    );
    await answerIsLate(page);
    const card = legacySavedCard(page, role.title);
    await expect(card.getByRole("status")).toHaveText(
      ru.accounts.plan.checking,
    );
    const retry = card.getByRole("button", {
      name: ru.wizard.agents.retry,
      exact: true,
    });
    await expect(retry).toBeEnabled();
    await retry.scrollIntoViewIfNeeded();
    await shot(page, { path: info.outputPath("ade-913-ru-390-checking.png") });
  },
);
