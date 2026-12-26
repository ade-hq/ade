#!/usr/bin/env bash
# Run in the trusted image-building guest. No runner is registered here.
set -euo pipefail
[[ $EUID == 0 ]]
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
fetch() {
  local url=$1 hash=$2 path=$3
  curl -fsSL --proto '=https' --retry 2 "$url" -o "$path"
  if [[ ${#hash} == 128 ]]; then
    printf '%s  %s\n' "$hash" "$path" | sha512sum -c --status
  else
    printf '%s  %s\n' "$hash" "$path" | sha256sum -c --status
  fi
}
# Keep runner tarball, source and SDK pinned as a set. An automatic update
# would discard the admission check. The JIT launcher disables it.
version=2.339.1
commit=2c08e0f25a4a47d58d3b7a04f70bb13cd84861e6
fetch "https://github.com/actions/runner/releases/download/v$version/actions-runner-linux-x64-$version.tar.gz" \
  54f810059f43463d2caf9d57fec2fc04fab8f57fd207c6d77be57ff7f07ba11f "$work/runner.tar.gz"
fetch https://builds.dotnet.microsoft.com/dotnet/Sdk/8.0.428/dotnet-sdk-8.0.428-linux-x64.tar.gz \
  33212bb99a2bf003973d41106c7e8fe94208a12958ff601d4a476be379403c85a7dc9183a6ec64dfb44ded7102965be09f35add1758e68e9251bae7891d7b7bf \
  "$work/dotnet.tar.gz"
mkdir "$work/dotnet"
tar -xz -C "$work/dotnet" -f "$work/dotnet.tar.gz"
git init -q "$work/source"
git -C "$work/source" fetch --depth=1 https://github.com/actions/runner.git "$commit"
git -C "$work/source" checkout -q --detach "$commit"
git -C "$work/source" apply "$PWD/runner-admission.patch"
export DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_NOLOGO=1 DOTNET_CLI_HOME="$work" NUGET_PACKAGES="$work/packages"
(
  cd "$work/source/src"
  "$work/dotnet/dotnet" msbuild dir.proj -t:GenerateConstant \
    -p:PackageRuntime=linux-x64 -p:RunnerVersion="$version"
  "$work/dotnet/dotnet" build Runner.Worker/Runner.Worker.csproj \
    -c Release --runtime linux-x64 --no-self-contained --output "$work/worker" \
    -p:RuntimeIdentifiers=linux-x64 -p:PackageRuntime=linux-x64 -p:Version="$version"
)
install -d -m 0755 /opt/ci-runner /usr/local/lib/ci-guest
tar -xz -C /opt/ci-runner --no-same-owner -f "$work/runner.tar.gz"
install -m 0644 "$work/worker/Runner.Worker.dll" /opt/ci-runner/bin/Runner.Worker.dll
install -m 0755 admit-push.sh launch-runner.sh /usr/local/lib/ci-guest
echo 'Installed the pinned runner with push admission'
