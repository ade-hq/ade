# Desktop build artifacts

GitHub Actions builds the [Linux RPM](https://github.com/ade-hq/ade/actions/workflows/rpm.yml) on pushes to `main`. Open a successful run and download `ade-rpm` under **Artifacts**.

The [macOS workflow](https://github.com/ade-hq/ade/actions/workflows/macos-app.yml) runs on pushes to `main` and on manual dispatch. Open a successful run and download the archive for your Mac under **Artifacts**. Downloads are available for seven days.

The Apple Silicon job then starts the app from that archive (`scripts/macos-launch.mjs`). It passes when the window is on the screen, the core that the window started answers with the build id of this run, and a command typed into a terminal of the window prints its result. It then needs a whole PNG of that window and no process of the run left behind. The screenshot, the check's own log, the app's output and the core's logs are in the artifact `ade-macos-launch`, also after a failure. The archive is uploaded before this check, so a red run can still hold one.

A manual run can spoil one check (`break`: `window`, `core`, `terminal` or `shot`) to show it going red on the same commit. The product is built as usual; only the unpacked copy, the running processes or the screenshot are spoiled.

The Intel build is packaged and inspected, and no job starts it. The check does not cover the first launch of a downloaded copy, which macOS may block as described below, or start at login.

| Mac | Archive |
| --- | --- |
| Apple Silicon | `ADE-macos-arm64.zip` |
| Intel | `ADE-macos-x86_64.zip` |

Extract the archive and move `ADE.app` into Applications. The Intel build is unsigned. The Apple Silicon build uses an ad-hoc signature so its native executables can run. Both builds lack a Developer ID signature and notarization.

If macOS blocks a build you trust, try opening it once, then choose **Open Anyway** in **System Settings → Privacy & Security**. You can also clear quarantine from the extracted app. [Apple's instructions](https://support.apple.com/en-us/102445)

```fish
xattr -dr com.apple.quarantine /Applications/ADE.app
```
