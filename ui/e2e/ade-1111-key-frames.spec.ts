// ADE-1111, a disposable carrier: frames of the key form and of a start refused on a linked key.
// Never part of a release head. The core is the stand-in of `control-core.ts`: no key, no vendor.
import { writeFile } from "node:fs/promises";
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type { Common_Account } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  controlRequests,
  keyAccount,
  nightAccount,
  teamId,
  type ControlSetup,
} from "./support/control-core";

const scenes = [
  {
    language: "ru",
    width: 390,
    height: 844,
    label: "OpenAI API",
    addMenu: "Добавить аккаунт Codex",
    addKey: "Добавить ключ API",
    replaceKey: "Заменить ключ",
    details: "Подробнее: OpenAI API",
    key: "Ключ",
    cancel: "Отмена",
    notice:
      "Запускать агентов с этим ключом adehq пока не умеет. Добавить и проверить ключ можно уже сейчас.",
    agents: "Агенты",
    addRole: "Добавить роль",
    roleName: "Название роли",
    role: "Ревьюер",
    account: "Аккаунт",
    start: "Запустить",
    refused:
      "adehq пока не запускает агентов на этом ключе. Выберите другой аккаунт.",
  },
  {
    language: "en",
    width: 1440,
    height: 900,
    label: "OpenAI API",
    addMenu: "Add a Codex account",
    addKey: "Add API key",
    replaceKey: "Replace key",
    details: "Details: OpenAI API",
    key: "Key",
    cancel: "Cancel",
    notice:
      "adehq cannot start agents on this key yet. You can add and check the key now.",
    agents: "Agents",
    addRole: "Add role",
    roleName: "Role name",
    role: "Reviewer",
    account: "Account",
    start: "Start",
    refused:
      "adehq cannot start agents on this key yet. Choose another account.",
  },
] as const;
type Scene = (typeof scenes)[number];

const keyed = (account: Common_Account, label: string): Common_Account => ({
  ...account,
  label,
  kind: "api_key",
  overage: "none",
  key: {
    state: "stored",
    added_at: account.created_at,
    checked_at: account.updated_at,
  },
});

async function open(
  page: Page,
  scene: Scene,
  path: string,
  setup: Partial<ControlSetup>,
) {
  await page.setViewportSize({ width: scene.width, height: scene.height });
  await page.addInitScript(
    (language) => localStorage.setItem("ade.ui.language.v1", language),
    scene.language,
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(path);
  await expect(page.locator("html")).toHaveAttribute("lang", scene.language);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

/** Whether the element is whole in the window and nothing covers its middle. */
const inReach = (target: Locator) =>
  target.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const hit = document.elementFromPoint(
      box.x + box.width / 2,
      box.y + box.height / 2,
    );
    return (
      box.top >= 0 &&
      box.bottom <= window.innerHeight &&
      (hit === element || element.contains(hit))
    );
  });

const painted = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      ),
  );

const picture = (page: Page, info: TestInfo, scene: Scene, name: string) =>
  shot(page, {
    path: info.outputPath(
      `ade-1111-${name}.${scene.language}.${scene.width}.png`,
    ),
    animations: "disabled",
  });

/** Turns the wheel as a person does, over the page, and says what came into reach. */
async function scrollToButtons(
  page: Page,
  info: TestInfo,
  scene: Scene,
  name: string,
  form: Locator,
) {
  const cancel = form.getByRole("button", { name: scene.cancel, exact: true });
  const notice = form.getByText(scene.notice, { exact: true });
  const before = await inReach(cancel);
  await picture(page, info, scene, `${name}-as-opened`);
  await page.mouse.move(scene.width / 2, scene.height / 2);
  let turns = 0;
  while (turns < 60 && !(await inReach(cancel))) {
    await page.mouse.wheel(0, 60);
    await painted(page);
    turns += 1;
  }
  const reached = await inReach(cancel);
  // One turn more shows the form's own lower edge.
  await page.mouse.wheel(0, 30);
  await painted(page);
  await picture(page, info, scene, name);
  const found = {
    form: name,
    window: `${scene.width}x${scene.height}`,
    cancelInReachAsOpened: before,
    cancelInReachByWheel: reached,
    wheelTurnsOf60: turns,
    noticeInTheSamePicture: await inReach(notice),
    buttons: await form.getByRole("button").allInnerTexts(),
  };
  await writeFile(
    info.outputPath(`${name}.${scene.language}.json`),
    JSON.stringify(found, null, 2),
  );
  expect(reached, "a person reaches the form's buttons by the wheel").toBe(
    true,
  );
  expect(found.noticeInTheSamePicture, "the form is whole in the picture").toBe(
    true,
  );
  await cancel.click();
  await expect(form).toHaveCount(0);
}

for (const scene of scenes) {
  for (const kind of ["add", "replace"] as const)
    test(`the ${kind} form of a key is whole with its buttons, ${scene.language} ${scene.width}`, async ({
      page,
    }, info) => {
      const fixture = accounts.find(({ id }) => id === keyAccount)!;
      await open(page, scene, "/?section=settings&settings=accounts", {
        accounts: [keyed(fixture, scene.label)],
      });
      const client = page.locator('[data-client="codex"]');
      if (kind === "add") {
        const add = client.getByRole("button", {
          name: scene.addKey,
          exact: true,
        });
        if (!(await add.isVisible()))
          await client
            .getByRole("button", { name: scene.addMenu, exact: true })
            .click();
        await add.click();
      } else {
        await client
          .getByRole("button", { name: scene.details, exact: true })
          .click();
        await client
          .getByRole("button", { name: scene.replaceKey, exact: true })
          .click();
      }
      const field = page
        .getByLabel(scene.key, { exact: true })
        .and(page.locator('input[type="password"]'));
      await expect(field).toBeVisible();
      const form = page.locator("form").filter({ has: field });
      await scrollToButtons(page, info, scene, `key-${kind}`, form);
    });

  test(`a start on a linked key is refused with its words, ${scene.language} ${scene.width}`, async ({
    page,
  }, info) => {
    const label = "Claude API";
    await open(page, scene, `/?project=${teamId}&tab=agents`, {
      accounts: accounts.map((account) =>
        account.id === nightAccount ? keyed(account, label) : account,
      ),
      launches: [{ unusable: "key_spending_off", account: nightAccount }],
    });
    const panel = page.getByRole("tabpanel", { name: scene.agents });
    await panel
      .getByRole("button", { name: scene.addRole, exact: true })
      .click();
    const form = panel.getByRole("form", { name: scene.addRole });
    await form.getByRole("textbox", { name: scene.roleName }).fill(scene.role);
    await form
      .getByRole("combobox", { name: scene.account, exact: true })
      .click();
    await picture(page, info, scene, "refused-start-account-list");
    await page.getByRole("option").filter({ hasText: label }).click();
    const start = form.getByRole("button", { name: scene.start, exact: true });
    await picture(page, info, scene, "refused-start-before");
    await start.click();
    const refusal = panel.getByRole("alert");
    await expect(refusal.first()).toBeVisible();
    await painted(page);
    await picture(page, info, scene, "refused-start");
    const sent = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.start",
    );
    await writeFile(
      info.outputPath(`refused-start.${scene.language}.json`),
      JSON.stringify(
        {
          said: await refusal.allInnerTexts(),
          refusalInReach: await inReach(refusal.first()),
          startInReach: await inReach(start),
          startEnabled: await start.isEnabled(),
          inTheRefusal: await refusal.locator("a, button").allInnerTexts(),
          buttonsOfTheForm: await form.getByRole("button").allInnerTexts(),
          starts: sent.length,
        },
        null,
        2,
      ),
    );
    await expect(refusal.locator("p").first()).toHaveText(scene.refused);
    await expect(refusal).toBeInViewport({ ratio: 1 });
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ args: { account_id: nightAccount } });
  });
}
