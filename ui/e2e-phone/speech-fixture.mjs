import { execFileSync } from "node:child_process";
import {
  chmod,
  copyFile,
  mkdir,
  readFile,
  rm,
  symlink,
  writeFile,
} from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** Install the npm-shaped launcher used by the paired speech scene. */
export async function writeSpeechLauncher(home, input) {
  const npm = resolve(home, "codex-fixture/node_modules/@openai/codex");
  const nativeDir = resolve(
    npm,
    "node_modules/@openai/codex-linux-x64/vendor/x86_64-unknown-linux-musl/bin",
  );
  const native = resolve(nativeDir, "codex");
  const launcher = resolve(npm, "bin/codex.js");
  const command = resolve(home, "bin/codex");
  const child = fileURLToPath(new URL("fake-codex.mjs", import.meta.url));
  await mkdir(resolve(npm, "bin"), { recursive: true, mode: 0o700 });
  await mkdir(nativeDir, { recursive: true, mode: 0o700 });
  await writeFile(
    resolve(npm, "package.json"),
    JSON.stringify({ name: "@openai/codex", type: "module" }),
    { mode: 0o600 },
  );
  // The core identifies the native child by its executable file.
  await copyFile(process.execPath, native);
  await chmod(native, 0o700);
  await writeFile(
    launcher,
    [
      "#!" + process.execPath,
      'import { spawn } from "node:child_process";',
      "const args = " +
        JSON.stringify([child, input, "--speech-fixture"]) +
        ";",
      "args.push(...process.argv.slice(2));",
      "const child = spawn(" +
        JSON.stringify(native) +
        ', args, { stdio: "inherit" });',
      'child.once("exit", (code) => { process.exitCode = code ?? 1; });',
      "",
    ].join("\n"),
    { mode: 0o700 },
  );
  await rm(command, { force: true });
  await symlink(launcher, command);
}

/** The same layout as seed_pack in crates/ade-core/tests/speech.rs. */
export async function seedSpeechPack(root) {
  const pack = resolve(
    root,
    "data/runtime/speech/m1-int8-2026-05-11-sherpa-2.0.4",
  );
  const model = resolve(pack, "model");
  const lib = resolve(pack, "runtime/lib");
  await mkdir(model, { recursive: true });
  await mkdir(lib, { recursive: true });
  for (const name of [
    "duration_predictor.int8.onnx",
    "text_encoder.int8.onnx",
    "vector_estimator.int8.onnx",
    "vocoder.int8.onnx",
    "tts.json",
    "unicode_indexer.bin",
    "voice.bin",
  ])
    await writeFile(resolve(model, name), "fixture");
  await writeFile(
    resolve(pack, "licence-revision"),
    "aafc6e32416a594460b32413efc49d7fe4ce6d46",
  );
  // Expand the pinned notice as ade-core/build.rs does. Pack inspection
  // compares the installed notice size to the bundled notice.
  const notices = new URL("../../third-party/notices/", import.meta.url);
  const template = await readFile(
    new URL("speech-runtime.txt", notices),
    "utf8",
  );
  const bundled = [];
  for (const line of template.match(/[^\n]*\n|[^\n]+$/g) ?? []) {
    const name = /^@include ([a-z0-9-]+\.txt)\r?\n?$/.exec(line)?.[1];
    if (name) {
      const bytes = await readFile(new URL(`speech-runtime/${name}`, notices));
      bundled.push(bytes);
      if (bytes.at(-1) !== 10) bundled.push(Buffer.from("\n"));
    } else {
      bundled.push(Buffer.from(line));
    }
  }
  await writeFile(
    resolve(pack, "THIRD-PARTY-NOTICES.txt"),
    Buffer.concat(bundled),
  );
  execFileSync("cc", [
    "-std=c11",
    "-Wall",
    "-Wextra",
    "-Werror",
    "-shared",
    "-fPIC",
    "-o",
    resolve(lib, "libsherpa-onnx-c-api.so"),
    fileURLToPath(new URL("speech-silence.c", import.meta.url)),
  ]);
}
