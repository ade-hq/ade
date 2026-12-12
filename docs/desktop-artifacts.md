# Desktop build artifacts

GitHub Actions builds the [Linux RPM](https://github.com/ade-hq/ade/actions/workflows/rpm.yml) on pushes to `main`. Open a successful run and download `ade-rpm` under **Artifacts**.

The [macOS workflow](https://github.com/ade-hq/ade/actions/workflows/macos-app.yml) runs on pushes to `main` and on manual dispatch. Open a successful run and download the archive for your Mac under **Artifacts**. Downloads are available for seven days.

The macOS builds verify packaging only. ADE cannot start or connect to its core on macOS until platform cards M1 through M3 implement PTY and process support, core lifetime and IPC, and paths, shell and secrets.

| Mac | Archive |
| --- | --- |
| Apple Silicon | `ADE-macos-arm64.zip` |
| Intel | `ADE-macos-x86_64.zip` |

Extract the archive and move `ADE.app` into Applications. The Intel build is unsigned. The Apple Silicon build uses an ad-hoc signature so its native executables can run. Both builds lack a Developer ID signature and notarization.

If macOS blocks a build you trust, try opening it once, then choose **Open Anyway** in **System Settings → Privacy & Security**. You can also clear quarantine from the extracted app. [Apple's instructions](https://support.apple.com/en-us/102445)

```fish
xattr -dr com.apple.quarantine /Applications/ADE.app
```
