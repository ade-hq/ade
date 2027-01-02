import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Page,
} from "@playwright/test";

type Carrier = "lan" | "relay";
type Scene = { link: string; code?: string };
const phone = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  relay: string;
  projectName: string;
};
type Capture = {
  draft: string;
  pastes: string[];
  submissions: string[];
  files: { name: string; base64: string; ignored: boolean }[];
};

const fixture = "/_phone-e2e/attachments";
const photo = {
  name: "phone.png",
  mimeType: "image/png",
  buffer: Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAAEklEQVR4nGN4LuMvfzTCyPMqABMiA98JNQ7jAAAAAElFTkSuQmCC",
    "base64",
  ),
};
const note = {
  name: "phone note.txt",
  mimeType: "text/plain",
  buffer: Buffer.from("A note selected on the phone.\n"),
};

async function fixtureAction(request: APIRequestContext, action: string) {
  const reply = await request.post(`${fixture}/${action}`);
  expect(reply.ok(), `phone attachment fixture ${action}`).toBe(true);
  return reply;
}

async function open(page: Page, request: APIRequestContext, carrier: Carrier) {
  const reply = await fixtureAction(request, `start?carrier=${carrier}`);
  const scene = (await reply.json()) as Scene;
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "en");
    localStorage.setItem("ade.ui.terminal-screen-reader.v1", "true");
  });
  // The offer has a synthetic pairing credential. Keep it out of test errors.
  try {
    const link = new URL(scene.link);
    if (carrier === "relay") {
      const fields = new URLSearchParams(link.hash.slice(1));
      fields.set("r", new URL(phone.relay).origin);
      link.hash = fields.toString();
    }
    await page.goto(link.href);
  } catch {
    throw new Error("Could not open the phone attachment offer");
  }
  if (carrier === "lan") {
    await page.getByLabel("Code from the adehq window").fill(scene.code ?? "");
    await page.getByLabel("Name of this device").fill("Attachment phone");
    await page.getByRole("button", { name: "Pair", exact: true }).click();
  } else {
    await expect(page).toHaveURL(`${phone.origin}/`);
  }
  const project = page.locator("#projects .project-item").filter({
    has: page.getByText(phone.projectName, { exact: true }),
  });
  await project.click({ timeout: 20_000 });
  await page.getByRole("tab", { name: "Terminals" }).click();
  const terminal = page.locator(".project-terminals .terminal-screen");
  await expect(terminal).toHaveAttribute("data-attachment", "attached", {
    timeout: 20_000,
  });
  await terminal.locator(".xterm-screen").scrollIntoViewIfNeeded();
  await expect(terminal.locator(".xterm-accessibility-tree")).toContainText(
    "ADE-1206 ready",
  );
  await expect(
    page
      .locator(".terminal-head[data-compact] .terminal-attach-menu")
      .getByRole("button", { name: "Attach", exact: true }),
  ).toBeEnabled();
}

async function capture(request: APIRequestContext) {
  return (await (await fixtureAction(request, "capture")).json()) as Capture;
}

async function choose(
  page: Page,
  kind: "Photos" | "Camera" | "Files",
  files: (typeof photo)[],
) {
  const menu = page.locator(
    ".terminal-head[data-compact] .terminal-attach-menu",
  );
  await menu.getByRole("button", { name: "Attach", exact: true }).click();
  const picker = page.waitForEvent("filechooser");
  await menu.getByRole("button", { name: kind, exact: true }).click();
  const chooser = await picker;
  if (kind === "Camera")
    expect(await chooser.element().getAttribute("capture")).toBe("environment");
  await chooser.setFiles(files);
}

for (const carrier of ["lan", "relay"] as const) {
  test(`a phone stages a picture through the real core over ${carrier}`, async ({
    page,
    request,
  }) => {
    await open(page, request, carrier);
    const terminal = page.locator(".project-terminals .terminal-screen");
    const draft = terminal.locator("textarea.xterm-helper-textarea");
    await draft.focus();
    await page.keyboard.type("read this photo");
    await expect
      .poll(async () => (await capture(request)).draft)
      .toBe("read this photo");

    await choose(page, carrier === "lan" ? "Photos" : "Camera", [photo]);
    await expect(
      page.getByText(
        "Attachment added to the input line. Send your message to the agent",
        { exact: true },
      ),
    ).toBeVisible();
    await expect
      .poll(async () => (await capture(request)).pastes.length)
      .toBe(1);
    const staged = await capture(request);
    expect(staged.submissions).toEqual([]);
    expect(staged.draft).toContain("read this photo");
    expect(staged.pastes).toHaveLength(1);
    const openPaste = "\x1b[200~";
    const closePaste = "\x1b[201~ ";
    const paste = staged.pastes[0] ?? "";
    expect(paste.startsWith(openPaste)).toBe(true);
    expect(paste.endsWith(closePaste)).toBe(true);
    expect(staged.draft).toBe("read this photo" + paste);
    expect(paste).toContain(`/${staged.files[0]?.name}'`);
    expect(paste.slice(openPaste.length, -closePaste.length)).toMatch(
      /^'[^\r\n]*\/\.adehq\/attachments\/attachment-[^\r\n]+\.png'$/u,
    );
    expect(staged.files).toEqual([
      {
        name: expect.stringMatching(/^attachment-.*\.png$/u),
        base64: photo.buffer.toString("base64"),
        ignored: true,
      },
    ]);
    await expect(
      page.getByRole("button", { name: "Remove attachment" }),
    ).toHaveCount(0);
    await draft.focus();
    await page.keyboard.press("Enter");
    await expect
      .poll(async () => (await capture(request)).submissions)
      .toEqual([staged.draft]);
  });
}

// Hold the first slice after begin, before the client sends the part.
// A small text file avoids intercepting the photo decoder.
async function holdPart(page: Page, size = note.buffer.length) {
  await page.evaluate((bytes) => {
    const read = Blob.prototype.arrayBuffer;
    Blob.prototype.arrayBuffer = async function () {
      if (this.size === bytes) {
        Blob.prototype.arrayBuffer = read;
        await new Promise<void>((resolve) => {
          Reflect.set(window, "releaseAttachmentPart", resolve);
        });
      }
      return read.call(this);
    };
  }, size);
}

async function releasePart(page: Page) {
  await page.evaluate(() => {
    Reflect.get(window, "releaseAttachmentPart")();
    Reflect.deleteProperty(window, "releaseAttachmentPart");
  });
}

test("a phone retries without choosing again and can cancel the next upload", async ({
  page,
  request,
}) => {
  await open(page, request, "relay");
  const row = page.locator(".owner-attachments");
  await holdPart(page);
  await choose(page, "Files", [note, photo]);
  await page.waitForFunction(
    () => typeof Reflect.get(window, "releaseAttachmentPart") === "function",
  );
  await expect(
    page.getByRole("progressbar", { name: "Attachment upload" }),
  ).toHaveCount(2);
  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  // A closed relay socket can reconnect without replacing the core connection.
  const cut = await request.post("/_phone-e2e/link?cut=silent");
  expect(cut.ok()).toBe(true);
  const reconnected = page.waitForEvent("websocket", { timeout: 20_000 });
  await page.evaluate(() => {
    Reflect.deleteProperty(document, "visibilityState");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await reconnected;
  await releasePart(page);
  await expect(row.getByText("Connection lost", { exact: true })).toHaveCount(
    2,
  );
  await expect(
    page.locator(".project-terminals .terminal-screen"),
  ).toHaveAttribute("data-attachment", "attached", { timeout: 20_000 });
  const retry = row.getByRole("button", { name: "Try again", exact: true });
  await expect(retry).toBeEnabled();
  await retry.click();
  await expect.poll(async () => (await capture(request)).pastes.length).toBe(2);
  expect((await capture(request)).submissions).toEqual([]);
  await expect(
    page.getByRole("button", { name: "Remove attachment" }),
  ).toHaveCount(0);

  const before = await capture(request);
  expect(before.files.map(({ base64 }) => base64).sort()).toEqual(
    [photo, note].map(({ buffer }) => buffer.toString("base64")).sort(),
  );
  expect(before.files.every(({ ignored }) => ignored)).toBe(true);
  expect(before.draft).toBe(before.pastes.join(""));
  await holdPart(page);
  await choose(page, "Files", [note]);
  await page.waitForFunction(
    () => typeof Reflect.get(window, "releaseAttachmentPart") === "function",
  );
  await expect(
    page.getByRole("progressbar", { name: "Attachment upload" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Remove attachment" }).click();
  await releasePart(page);
  await expect(
    page
      .locator(".terminal-head[data-compact] .terminal-attach-menu")
      .getByRole("button", { name: "Attach", exact: true }),
  ).toBeEnabled();
  await expect.poll(() => capture(request)).toEqual(before);
});

test("a phone holds Try again until the reconnect is ready", async ({
  page,
  request,
}) => {
  await open(page, request, "relay");
  const row = page.locator(".owner-attachments");
  await holdPart(page);
  await choose(page, "Files", [note, photo]);
  await page.waitForFunction(
    () => typeof Reflect.get(window, "releaseAttachmentPart") === "function",
  );
  // The page closes its connection and dials no other until it is shown again.
  await page.evaluate(() =>
    window.dispatchEvent(new PageTransitionEvent("pagehide")),
  );
  await releasePart(page);
  await expect(row.getByText("Connection lost", { exact: true })).toHaveCount(
    2,
  );
  const connection = page.locator(".core-status[data-core]");
  await expect(connection).toHaveAttribute("data-core", "connecting");
  const retry = row.getByRole("button", { name: "Try again", exact: true });
  await expect(retry).toBeVisible();
  // The page keeps the closed connection's values for 4 s, and the button with them.
  await expect(retry).toBeDisabled({ timeout: 1_000 });
  await row.screenshot({ path: test.info().outputPath("retry-held.png") });

  await page.evaluate(() =>
    window.dispatchEvent(
      new PageTransitionEvent("pageshow", { persisted: true }),
    ),
  );
  await expect(connection).toHaveCount(0, { timeout: 20_000 });
  await expect(
    page.locator(".project-terminals .terminal-screen"),
  ).toHaveAttribute("data-attachment", "attached", { timeout: 20_000 });
  await expect(retry).toBeEnabled();
  // The client serializes every request it sends: count the uploads it starts.
  await page.evaluate(() => {
    Reflect.set(window, "attachmentBegins", 0);
    JSON.stringify = new Proxy(JSON.stringify, {
      apply(write, self, input: unknown[]) {
        const frame = input[0] as
          { op?: unknown; args?: { action?: unknown } } | undefined;
        if (frame?.op === "attachment.put" && frame.args?.action === "begin")
          Reflect.set(
            window,
            "attachmentBegins",
            Number(Reflect.get(window, "attachmentBegins")) + 1,
          );
        return Reflect.apply(write, self, input);
      },
    });
  });
  await retry.click();
  await expect.poll(async () => (await capture(request)).pastes.length).toBe(2);
  const sent = await capture(request);
  expect(sent.files.map(({ base64 }) => base64).sort()).toEqual(
    [photo, note].map(({ buffer }) => buffer.toString("base64")).sort(),
  );
  expect(sent.files.every(({ ignored }) => ignored)).toBe(true);
  expect(sent.draft).toBe(sent.pastes.join(""));
  expect(sent.submissions).toEqual([]);
  await expect(
    row.getByRole("button", { name: "Remove attachment" }),
  ).toHaveCount(0);
  expect(
    await page.evaluate(() => Reflect.get(window, "attachmentBegins")),
  ).toBe(1);
  await row.screenshot({ path: test.info().outputPath("retry-sent.png") });
});

test("a phone resizes a large photo before uploading through the real core", async ({
  page,
  request,
}) => {
  await open(page, request, "lan");
  const source = await page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 3072;
    canvas.height = 1536;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Could not draw the source photo");
    context.fillStyle = "#2255cc";
    context.fillRect(0, 0, canvas.width, canvas.height);
    return canvas
      .toDataURL("image/png")
      .replace(/^data:image\/png;base64,/u, "");
  });
  await choose(page, "Photos", [
    {
      name: "large.png",
      mimeType: "image/png",
      buffer: Buffer.from(source, "base64"),
    },
  ]);
  await expect(
    page.getByText(
      "Attachment added to the input line. Send your message to the agent",
      { exact: true },
    ),
  ).toBeVisible();
  await expect.poll(async () => (await capture(request)).pastes.length).toBe(1);
  const staged = await capture(request);
  expect(staged.files).toEqual([
    {
      name: expect.stringMatching(/^attachment-.*\.jpg$/u),
      base64: expect.any(String),
      ignored: true,
    },
  ]);
  const [received] = staged.files;
  if (!received) throw new Error("The resized photo was not staged");
  const jpeg = Buffer.from(received.base64, "base64");
  expect(jpeg.subarray(0, 3)).toEqual(Buffer.from([0xff, 0xd8, 0xff]));
  const size = await page.evaluate(async (base64) => {
    const image = new Image();
    image.src = `data:image/jpeg;base64,${base64}`;
    await image.decode();
    return [image.naturalWidth, image.naturalHeight];
  }, received.base64);
  expect(size).toEqual([2048, 1024]);
  expect(staged.draft).toBe(staged.pastes[0]);
  expect(staged.draft).toContain(`/${received.name}'`);
  expect(staged.submissions).toEqual([]);
  const draft = page.locator(
    ".project-terminals textarea.xterm-helper-textarea",
  );
  await draft.focus();
  await page.keyboard.press("Enter");
  await expect
    .poll(async () => (await capture(request)).submissions)
    .toEqual([staged.draft]);
});

test("a phone retries before terminal attachment and keeps the file for manual insertion", async ({
  page,
  request,
}) => {
  await open(page, request, "relay");
  const terminal = page.locator(".project-terminals .terminal-screen");
  const toggle = page.locator(".project-terminals .terminal-attach");
  const row = page.locator(".owner-attachments");
  await holdPart(page);
  await choose(page, "Files", [note, photo]);
  await page.waitForFunction(
    () => typeof Reflect.get(window, "releaseAttachmentPart") === "function",
  );
  await expect(toggle).toHaveAccessibleName("Detach");
  await toggle.click();
  await expect(terminal).toHaveAttribute("data-attachment", "detached");

  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  const cut = await request.post("/_phone-e2e/link?cut=silent");
  expect(cut.ok()).toBe(true);
  const reconnected = page.waitForEvent("websocket", { timeout: 20_000 });
  await page.evaluate(() => {
    Reflect.deleteProperty(document, "visibilityState");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await reconnected;
  await releasePart(page);
  await expect(row.getByText("Connection lost", { exact: true })).toHaveCount(
    2,
  );
  const retry = row.getByRole("button", { name: "Try again", exact: true });
  await expect(retry).toBeEnabled();
  await expect(terminal).toHaveAttribute("data-attachment", "detached");
  await holdPart(page, photo.buffer.length);
  await retry.click();

  const insert = row.getByRole("button", {
    name: "Insert in the draft",
    exact: true,
  });
  await page.waitForFunction(
    () => typeof Reflect.get(window, "releaseAttachmentPart") === "function",
  );
  await expect(terminal).toHaveAttribute("data-attachment", "detached");
  const readyNote = row
    .locator(".owner-attachment-row")
    .filter({ hasText: note.name });
  const copyPath = readyNote.getByRole("button", {
    name: "Copy file path",
    exact: true,
  });
  await expect(copyPath).toBeVisible();
  await expect(copyPath).toBeEnabled();
  await expect(
    readyNote.getByRole("button", { name: "Insert in the draft", exact: true }),
  ).toHaveCount(0);

  await expect(toggle).toHaveAccessibleName("Attach");
  await toggle.click();
  await expect(terminal).toHaveAttribute("data-attachment", "attached");
  await releasePart(page);
  await expect(insert).toHaveCount(1);
  const insertNote = row
    .locator(".owner-attachment-row")
    .filter({ hasText: note.name })
    .getByRole("button", { name: "Insert in the draft", exact: true });
  await expect(insertNote).toBeEnabled();
  await expect.poll(async () => (await capture(request)).pastes.length).toBe(1);
  const staged = await capture(request);
  expect(staged.files).toEqual([
    expect.objectContaining({ ignored: true }),
    expect.objectContaining({ ignored: true }),
  ]);
  expect(staged.files.map(({ base64 }) => base64).sort()).toEqual(
    [note, photo].map(({ buffer }) => buffer.toString("base64")).sort(),
  );
  const stagedPhoto = staged.files.find(({ name }) => name.endsWith(".png"));
  expect(staged.pastes).toHaveLength(1);
  expect(staged.draft).toBe(staged.pastes[0]);
  expect(staged.draft).toContain(`/${stagedPhoto?.name}'`);
  expect(staged.submissions).toEqual([]);

  await insertNote.click();
  await expect.poll(async () => (await capture(request)).pastes.length).toBe(2);
  const inserted = await capture(request);
  const stagedNote = staged.files.find(({ name }) => name.endsWith(".txt"));
  expect(inserted.pastes).toHaveLength(2);
  expect(inserted.pastes[0]).toBe(staged.pastes[0]);
  expect(inserted.pastes[1]).toContain(`/${stagedNote?.name}'`);
  expect(inserted.draft).toBe(inserted.pastes.join(""));
  expect(inserted.files).toEqual(staged.files);
  expect(inserted.submissions).toEqual([]);
  await expect(
    row.getByRole("button", { name: "Remove attachment" }),
  ).toHaveCount(0);
});
