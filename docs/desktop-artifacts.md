# Desktop build artifacts

GitHub Actions builds the [Linux RPM](https://github.com/ade-hq/ade/actions/workflows/rpm.yml) on pushes to `main`. Open a successful run and download `ade-rpm` under **Artifacts**.

The [macOS workflow](https://github.com/ade-hq/ade/actions/workflows/macos-app.yml) runs on pushes to `main` and on manual dispatch. Open a successful run and download the archive for your Mac under **Artifacts**. Downloads are available for seven days.

The Apple Silicon job then starts the app from that archive (`scripts/macos-launch.mjs`). It passes when the app names the whole build id of this run (version, release number and commit), the window is on the screen, the core that the window started answers in time with the same build id, and the result of a command typed into a terminal can be read in the picture of the window. It also needs that picture to be a whole PNG. Then the check closes the window with the red button, opens it again from the Dock and quits with Cmd+Q under each choice of "When closing the window": the app stays in the Dock after a close, the core and the terminal go on or stop as chosen, and "Ask every time" asks before both. "Quit" in the menu of the Dock icon asks the same way while the window is open and ends the app at once when it is not. A second ⌘Q and the Dock's "Quit" before the answer leave the one question on the screen, and with "Stop all agents" chosen the app ends only after its core; after Escape the red button still closes the window, and the Dock brings back one window. At the end it needs no process of the run left behind, which a separate step checks once more. The screenshot, the check's own log, the app's output and the core's logs are in the artifact `ade-macos-launch`, also after a failure or an interrupted run. The archive is uploaded before this check, so a red run can still hold one.

A manual run can spoil one check (`break`: `window`, `core`, `welcome`, `terminal`, `blank`, `late`, `shot`, `hang`, `ps` or `slow`) to show it going red on the same commit; the script's head says what each one does. The product is built as usual; only the unpacked copy, the running processes or the screenshot are spoiled.

The Intel build is packaged and inspected, and no job starts it. The check does not cover the first launch of a downloaded copy, which macOS may block as described below, or start at login.

The icons come from two drawings in `app/src-tauri/icons`: `icon.svg`, and `icon-small.svg` with a thicker line for sizes up to 48. After changing one, run `node app/src-tauri/icons/make.mjs` to make every icon file again, those of the browser tab and the phone's home screen included.

| Mac           | Archive                  |
| ------------- | ------------------------ |
| Apple Silicon | `adehq-macos-arm64.zip`  |
| Intel         | `adehq-macos-x86_64.zip` |

Extract the archive and move `adehq.app` into Applications. The Intel build is unsigned. The Apple Silicon build uses an ad-hoc signature so its native executables can run. Both builds lack a Developer ID signature and notarization.

If macOS blocks a build you trust, try opening it once, then choose **Open Anyway** in **System Settings → Privacy & Security**. You can also clear quarantine from the extracted app. [Apple's instructions](https://support.apple.com/en-us/102445)

```fish
xattr -dr com.apple.quarantine /Applications/adehq.app
```

## From ADE.app to adehq.app

Older builds were named `ADE.app`. The new app uses the same data, so projects, settings and accounts stay. Go in this order:

1. Quit ADE.
2. Move `adehq.app` into Applications, beside `ADE.app`, and open it once. macOS then moves "Start at login" to the new app if it was on.
3. Move `ADE.app` to the Trash.

If `ADE.app` was deleted first and the core does not start at login, turn "Start at login" off and on again in the settings.
