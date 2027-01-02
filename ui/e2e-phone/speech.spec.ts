import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";

// The disposable hosted probe supplies two paired scenes with the same
// completed Codex transcript. Its owner endpoint performs revoke.
type Scene = {
  offer: string;
  origin: string;
  project: string;
  terminal: string;
  revoke: string;
};
const scenes = JSON.parse(
  readFileSync(".tmp/speech-phone-e2e.json", "utf8"),
) as {
  missing: Scene;
  installed: Scene;
};

// The one-use pairing offers should stay out of hosted trace artifacts.
test.use({ trace: "off" });

async function open(page: Page, scene: Scene) {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "en");
    const start = AudioBufferSourceNode.prototype.start;
    AudioBufferSourceNode.prototype.start = function (...args) {
      start.apply(this, args);
      const root = document.documentElement;
      const count = Number(root.getAttribute("data-speech-played") ?? 0);
      root.setAttribute("data-speech-played", String(count + 1));
      const ended = this.onended;
      if (root.hasAttribute("data-speech-hold-end") && ended) {
        this.onended = null;
        document.addEventListener(
          "speech-fixture-end",
          () => ended.call(this, new Event("ended")),
          { once: true },
        );
      }
    };
  });
  try {
    await page.goto(scene.offer);
  } catch {
    throw new Error("Could not open the hosted speech pairing offer");
  }
  await expect(page).toHaveURL(`${scene.origin}/`);
  await expect(
    page.locator(`#projects .project-item[data-project-id="${scene.project}"]`),
  ).toBeVisible();
  await page.goto(
    `${scene.origin}/?project=${scene.project}&tab=terminals&terminal=${scene.terminal}`,
  );
  await page.getByRole("button", { name: "Dialogue", exact: true }).click();
  const list = page.locator(".dialogue-list");
  const listen = list.getByRole("button", { name: "Listen", exact: true });
  await expect(listen).toHaveCount(1);
  return { list, listen };
}

test("a phone with no voice is sent to the computer to download it", async ({
  page,
}, info) => {
  const { list, listen } = await open(page, scenes.missing);
  await listen.click();
  await expect(list.getByRole("status")).toHaveText(
    /^Download the voice on the computer\.( \([\d.]+ MB\))?$/,
  );
  await expect(
    list.getByRole("link", { name: "Download the voice" }),
  ).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("speech-phone-missing.png"),
    animations: "disabled",
  });
});

test("a paired phone stops a reply and loses playback after revoke", async ({
  page,
  request,
}, info) => {
  const { list, listen } = await open(page, scenes.installed);
  const stop = list.getByRole("button", { name: "Stop", exact: true });
  await listen.click();
  await expect(page.locator("html")).toHaveAttribute(
    "data-speech-played",
    /[1-9]/,
  );
  await expect(list.getByLabel("Speed")).toBeVisible();
  await page.screenshot({
    path: info.outputPath("speech-phone-listening.png"),
    animations: "disabled",
  });
  await stop.click();
  await expect(list.locator(".speech-reply-controls")).toHaveCount(0);
  await expect(stop).toHaveCount(0);
  await expect(listen).toBeVisible();
  const html = page.locator("html");
  const prior = Number(await html.getAttribute("data-speech-played"));
  await html.evaluate((root) => root.setAttribute("data-speech-hold-end", ""));
  await listen.click();
  await expect(stop).toBeVisible();
  await expect(html).toHaveAttribute("data-speech-played", String(prior + 1));
  const revoked = await request.post(scenes.installed.revoke);
  expect(revoked.ok()).toBe(true);
  await expect(stop).toHaveCount(0);
  await expect(listen).toHaveCount(0);
  await page.evaluate(() =>
    document.dispatchEvent(new Event("speech-fixture-end")),
  );
  await expect(html).toHaveAttribute("data-speech-played", String(prior + 1));
  await page.screenshot({
    path: info.outputPath("speech-phone-revoked.png"),
    animations: "disabled",
  });
});
