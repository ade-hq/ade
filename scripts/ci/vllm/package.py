"""Resolve a candidate lock, or assemble a reviewed vLLM ROCm package on hosted CI."""

import argparse
import email
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
from urllib.parse import quote, unquote, urlsplit
import zipfile

HERE = Path(__file__).resolve().parent
PROFILE = "vllm-rocm100-linux-x86_64"
VERSION = "0.34.0+rocm100"
WHEEL_INDEX = "https://wheels.vllm.ai/rocm/62d4bc3c7e33b1b6c906e233e6af2d3506c482ca/rocm100"
AMD_INDEX = "https://stable.repo.amd.com/rocm/whl-next"
PYTHON = {
    "filename": "cpython-3.12.16+20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz",
    "sha256": "482ab7e324d42b0701f9ae88a8a86e9591b84a9a89d69e91d760796474609aad",
}
PYTHON["url"] = (
    "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/"
    + quote(PYTHON["filename"])
)
ROCM = {
    "filename": "rocm-10.0.0.tar.gz",
    "url": f"{AMD_INDEX}/rocm/rocm-10.0.0.tar.gz",
    "sha256": "65b5982249612a310135f5e061b9f28909e8ad718a1ddb3f1abba92298b7216b",
}
SETUPTOOLS = {
    "name": "setuptools",
    "version": "79.0.1",
    "backend": "setuptools.build_meta",
    "filename": "setuptools-79.0.1-py3-none-any.whl",
    "url": "https://files.pythonhosted.org/packages/0d/6d/b4752b044bf94cb802d88a888dc7d288baaf77d7910b7dedda74b5ceea0c/setuptools-79.0.1-py3-none-any.whl",
    "sha256": "e147c0549f27767ba362f9da434eab9c5dc0045d5304feb602a0af001089fc51",
}
LOCK_INPUTS = {"python": PYTHON, "rocm_metapackage_sdist": ROCM, "rocm_build_backend": SETUPTOOLS}
SELECTION_REASON = (
    "vLLM 0.35.0 ROCm publishes a CPython 3.14 wheel whose exact Quark pin requires Python <3.14. "
    "The official 0.34.0 ROCm 10.0 wheel targets CPython 3.12, which satisfies that Quark pin."
)
ROCM_PACKAGES = {
    "vllm": VERSION,
    "torch": "2.13.0+rocm10.0.0",
    "torchvision": "0.28.0+rocm10.0.0",
    "torchaudio": "2.11.0+rocm10.0.0",
    "triton": "3.8.0+git669b31ac",
    "amd-aiter": "0.1.28.post1",
    "amd-quark": "0.12.post1",
    "amdsmi": "27.0.0+6b0e43f3",
    "flash-attn": "2.8.3",
    "rocm": "10.0.0",
    "rocm-sdk-core": "10.0.0",
    "rocm-sdk-libraries": "10.0.0",
}
CPU = {
    "filename": "vllm-0.34.0+cpu-cp38-abi3-manylinux_2_39_x86_64.whl",
    "sha256": "47fc0adfbbb00168d5a755b08a4b5fbde7e180c91c0a065221e7a253b8bbb5ff",
}
CPU["url"] = "https://github.com/vllm-project/vllm/releases/download/v0.34.0/" + quote(CPU["filename"])
ORIGINS = {
    "files.pythonhosted.org", "github.com", "wheels.vllm.ai",
    "stable.repo.amd.com", "raw.githubusercontent.com",
}
ENTRYPOINT = "bin/ade-vllm"
ARCHIVE = PROFILE + ".tar.zst"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def dump(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def name_key(name):
    return re.sub(r"[-_.]+", "-", name).lower()


def check_url(url):
    parsed = urlsplit(url)
    if parsed.scheme != "https" or parsed.netloc not in ORIGINS or parsed.query or parsed.fragment:
        raise ValueError(f"Unexpected upstream artifact origin: {parsed.hostname}")
    return unquote(Path(parsed.path).name)


def verify(path, digest):
    if not re.fullmatch(r"[0-9a-f]{64}", digest) or sha256(path) != digest:
        raise ValueError(f"SHA-256 mismatch for {path.name}")


def download(source, directory):
    filename = check_url(source["url"])
    if filename != source["filename"] or filename in ("", ".", ".."):
        raise ValueError("Artifact filename does not match its URL")
    dest = directory / filename
    run("curl", "--fail", "--silent", "--show-error", "--location",
        "--proto", "=https", "--proto-redir", "=https",
        "--connect-timeout", "15", "--max-time", "1200", "--retry", "2",
        "--output", dest, source["url"])
    if "sha256" in source:
        verify(dest, source["sha256"])
    return dest


def pip(python, *args, **kwargs):
    run(python, "-I", "-m", "pip", "--isolated", "--disable-pip-version-check", "--no-input",
        *args, **kwargs)


def bootstrap(work, runtime):
    source = download(PYTHON, work)
    with tarfile.open(source) as archive:
        archive.extractall(runtime, filter="data")
    source.unlink()
    python = runtime / "python/bin/python3.12"
    builder = work / "builder"
    run(python, "-I", "-m", "venv", builder)
    return builder / "bin/python"


def rocm_metawheel(python, work, wheelhouse):
    setuptools = download(SETUPTOOLS, work)
    source = download(ROCM, work)
    pip(python, "install", "--no-index", "--no-deps", setuptools)
    build_env = dict(os.environ, SOURCE_DATE_EPOCH="1700000000", ROCM_SDK_TARGET_FAMILY="gfx1100")
    pip(python, "wheel", "--no-index", "--no-build-isolation", "--no-deps",
        "--wheel-dir", wheelhouse, source, env=build_env)
    return wheelhouse / "rocm-10.0.0-py3-none-any.whl"


def metadata(wheel):
    with zipfile.ZipFile(wheel) as archive:
        members = [name for name in archive.namelist()
                   if name.count("/") == 1 and name.endswith(".dist-info/METADATA")]
        if len(members) != 1:
            raise ValueError(f"Expected one top-level distribution METADATA in {wheel.name}")
        info = email.message_from_bytes(archive.read(members[0]))
        notices = [
            name for name in archive.namelist()
            if not name.endswith("/") and (
                "/licenses/" in name.lower()
                or re.match(r"(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT|THIRD[_-]PARTY)([._-]|$)",
                            Path(name).name, re.I)
            )
        ]
    return {
        "name": name_key(info["Name"]),
        "version": info["Version"],
        "license_expression": info["License-Expression"],
        "legacy_license": info["License"],
        "license_classifiers": [
            item for item in info.get_all("Classifier", []) if item.startswith("License ::")
        ],
        "notice_paths": sorted(notices),
    }


def validate_stack(entries):
    versions = {entry["name"]: entry["version"] for entry in entries}
    if len(versions) != len(entries):
        raise ValueError("The wheelhouse contains duplicate distributions")
    for name, version in ROCM_PACKAGES.items():
        if versions.get(name) != version:
            raise ValueError(f"Expected {name}=={version} in the ROCm wheelhouse")
    for arch in ("gfx90a", "gfx942", "gfx950", "gfx1100", "gfx1101",
                 "gfx1200", "gfx1201", "gfx1150", "gfx1151"):
        if versions.get(f"rocm-sdk-device-{arch}") != "10.0.0":
            raise ValueError(f"Missing ROCm 10.0.0 device wheel for {arch}")
    if any(name.startswith(("nvidia-", "cuda-")) for name in versions):
        raise ValueError("Unexpected CUDA distribution in the ROCm wheelhouse")


def discover(python, work, wheelhouse, output, rocm_wheel):
    # Prefer the tagged upstream wheels for native vLLM dependencies even when
    # PyPI contains another wheel with the same public version.
    pinned = [
        ("vllm", "vllm-0.34.0%2Brocm100-cp312-cp312-manylinux_2_34_x86_64.whl"),
        ("torch", "torch-2.13.0%2Brocm10.0.0-cp312-cp312-manylinux_2_34_x86_64.whl"),
        ("triton", "triton-3.8.0%2Bgit669b31ac-cp312-cp312-manylinux_2_35_x86_64.whl"),
        ("amd-aiter", "amd_aiter-0.1.28.post1-cp312-cp312-manylinux_2_34_x86_64.whl"),
        ("amdsmi", "amdsmi-27.0.0%2B6b0e43f3-py3-none-any.whl"),
        ("flash-attn", "flash_attn-2.8.3-cp312-cp312-manylinux_2_34_x86_64.whl"),
    ]
    wheel_base = WHEEL_INDEX.removesuffix("/rocm100") + "/rocm100-wheels"
    report = work / "resolution.json"
    pip(python, "install", "--dry-run", "--ignore-installed", "--report", report,
        "--no-cache-dir", "--only-binary=:all:", "--index-url", "https://pypi.org/simple",
        "--extra-index-url", AMD_INDEX,
        *(f"{name} @ {wheel_base}/{filename}" for name, filename in pinned),
        f"rocm[libraries] @ {rocm_wheel.as_uri()}",
        f"torchvision=={ROCM_PACKAGES['torchvision']}",
        f"torchaudio=={ROCM_PACKAGES['torchaudio']}", setuptools_requirement())
    entries = []
    for candidate in json.loads(report.read_text())["install"]:
        url = candidate["download_info"]["url"]
        upstream = candidate["download_info"]["archive_info"].get("hashes", {}).get("sha256")
        if url == rocm_wheel.as_uri():
            wheel = rocm_wheel
            entry = {"filename": wheel.name, "source": "rocm-metawheel"}
        else:
            entry = {"filename": check_url(url), "url": url}
            wheel = download({**entry, **({"sha256": upstream} if upstream else {})}, wheelhouse)
        entries.append({**entry, **metadata(wheel), "sha256": sha256(wheel)})
        if wheel != rocm_wheel:
            wheel.unlink()
    validate_stack(entries)
    dump(output / "candidate-wheel-lock.json", {
        "schema_version": 1, "profile": PROFILE,
        "selection_reason": SELECTION_REASON, "inputs": LOCK_INPUTS,
        "wheels": sorted(entries, key=lambda entry: entry["name"]),
    })


def setuptools_requirement():
    return f"setuptools @ {SETUPTOOLS['url']}#sha256={SETUPTOOLS['sha256']}"


def wheelhouse_install(python, work, runtime, wheelhouse, rocm_wheel, lock):
    if (lock["schema_version"], lock["profile"]) != (1, PROFILE):
        raise ValueError("Unknown vLLM wheel lock format or profile")
    if lock["inputs"] != LOCK_INPUTS or lock["selection_reason"] != SELECTION_REASON:
        raise ValueError("The reviewed lock must match the pinned packaging inputs")
    entries = lock["wheels"]
    validate_stack(entries)
    requirements = work / "requirements.txt"
    for entry in entries:
        if not entry.get("reviewed_license") or re.search(
            r"\b(?:A?GPL)(?:-|\b)", entry["reviewed_license"], re.I
        ):
            raise ValueError(f"Missing redistributable licence review for {entry['name']}")
        wheel = rocm_wheel if entry.get("source") == "rocm-metawheel" else download(entry, wheelhouse)
        verify(wheel, entry["sha256"])
        observed = metadata(wheel)
        if any(entry[key] != observed[key] for key in observed):
            raise ValueError(f"Wheel metadata drift for {wheel.name}")
    if {entry["filename"] for entry in entries} != {wheel.name for wheel in wheelhouse.iterdir()}:
        raise ValueError("The wheelhouse differs from the reviewed lock")

    # Explicit extras exercise the dependency closure even when no GPU is present.
    requirements.write_text("".join(
        f"{entry['name']}{'[libraries]' if entry['name'] == 'rocm' else ''}"
        f"=={entry['version']} --hash=sha256:{entry['sha256']}\n" for entry in entries
    ), encoding="utf-8")
    site = runtime / "python/lib/python3.12/site-packages"
    pip(python, "install", "--no-index", "--only-binary=:all:", "--require-hashes",
        "--find-links", wheelhouse, "--target", site, "--no-compile", "-r", requirements)
    # pip-generated console scripts have the builder's absolute shebang.
    if (site / "bin").is_dir():
        shutil.rmtree(site / "bin")
    for direct_url in site.glob("*.dist-info/direct_url.json"):
        direct_url.unlink()
    ensurepip = site.parent / "ensurepip"
    if ensurepip.is_dir():
        shutil.rmtree(ensurepip)
    return site


def write_notices(runtime, site, entries):
    notices = runtime / "notices"
    notices.mkdir()
    python_notices = [
        path.relative_to(runtime).as_posix() for path in (runtime / "python").rglob("*")
        if path.is_file() and re.match(r"(LICENSE|LICENCE|COPYING|NOTICE)([._-]|$)", path.name, re.I)
        and not path.is_relative_to(site)
    ]
    if not python_notices:
        raise ValueError("Standalone Python licence notices missing")
    inventory = [{
        "name": "cpython", "version": "3.12.16+20261215",
        "license": "Python-2.0", "notice_paths": sorted(python_notices),
    }]
    components = [{
        "type": "application", "name": "CPython", "version": "3.12.16+20261215",
        "hashes": [{"alg": "SHA-256", "content": PYTHON["sha256"]}],
        "licenses": [{"expression": "Python-2.0"}],
    }]
    for entry in entries:
        paths = [(site / path).resolve() for path in entry["notice_paths"]]
        for number, notice in enumerate(entry.get("supplemental_notices", [])):
            dest = notices / entry["name"] / str(number)
            dest.mkdir(parents=True)
            paths.append(download(notice, dest))
        if not paths or not all(path.is_relative_to(runtime) and path.is_file() for path in paths):
            raise ValueError(f"Missing installed licence notices for {entry['name']}")
        inventory.append({
            "name": entry["name"], "version": entry["version"],
            "license": entry["reviewed_license"],
            "notice_paths": [path.relative_to(runtime).as_posix() for path in paths],
        })
        components.append({
            "type": "library", "name": entry["name"], "version": entry["version"],
            "purl": f"pkg:pypi/{entry['name']}@{quote(entry['version'], safe='')}",
            "hashes": [{"alg": "SHA-256", "content": entry["sha256"]}],
            "licenses": [{"expression": entry["reviewed_license"]}],
        })
    dump(notices / "licenses.json", inventory)
    dump(runtime / "sbom.cdx.json", {
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {"component": {"type": "application", "name": PROFILE, "version": VERSION}},
        "components": components,
    })


def assemble_archive(runtime, output):
    launcher = runtime / ENTRYPOINT
    launcher.parent.mkdir()
    shutil.copyfile(HERE / "launch.sh", launcher)
    launcher.chmod(0o755)
    # The ADE extractor stores archive links as hard links to regular files.
    for path in runtime.rglob("*"):
        if path.is_symlink():
            target = path.resolve(strict=True)
            if not target.is_relative_to(runtime) or not target.is_file():
                raise ValueError(f"Unpackable runtime link {path.relative_to(runtime)}")
            path.unlink()
            path.hardlink_to(target)
    inode_sizes = {}
    for path in runtime.rglob("*"):
        if path.is_file():
            stat = path.stat()
            inode_sizes[(stat.st_dev, stat.st_ino)] = stat.st_size

    path = output / ARCHIVE
    with path.open("wb") as dest:
        with subprocess.Popen(["zstd", "-q", "-T2", "-3", "-c"], stdin=subprocess.PIPE,
                              stdout=dest) as encoder:
            with tarfile.open(fileobj=encoder.stdin, mode="w|", format=tarfile.GNU_FORMAT) as archive:
                def headers(member):
                    member.uid = member.gid = member.mtime = 0
                    member.uname = member.gname = ""
                    member.mode &= 0o755
                    return member

                for entry in sorted(runtime.iterdir()):
                    archive.add(entry, arcname=entry.name, filter=headers)
                stream_bytes = (
                    (archive.offset + 1024 + tarfile.RECORDSIZE - 1) // tarfile.RECORDSIZE
                    * tarfile.RECORDSIZE
                )
            encoder.stdin.close()
            if encoder.wait():
                raise RuntimeError("Zstandard encoding failed")

    compressed = path.stat().st_size
    unpack_limit = stream_bytes + 128 * 1024 * 1024
    dump(output / "build-manifest.json", {
        "schema_version": 1, "profile": PROFILE, "version": VERSION, "entrypoint": ENTRYPOINT,
        "sha256": sha256(path),
        "sizes": {
            "compressed_bytes": compressed, "expanded_bytes": sum(inode_sizes.values()),
            "tar_stream_bytes": stream_bytes, "unpack_limit_bytes": unpack_limit,
            "peak_staging_bytes": compressed + unpack_limit,
        },
    })
    shutil.copyfile(runtime / "sbom.cdx.json", output / "sbom.cdx.json")
    shutil.copyfile(runtime / "notices/licenses.json", output / "licenses.json")


def cpu_smoke(python, work, output):
    cpu = download(CPU, work)
    pip(python, "install", "--no-cache-dir", "--only-binary=:all:",
        "--extra-index-url", "https://download.pytorch.org/whl/cpu", cpu)
    env = dict(os.environ, VLLM_TARGET_DEVICE="cpu", VLLM_CPU_KVCACHE_SPACE="1",
               VLLM_CPU_OMP_THREADS_BIND="auto", HF_HUB_OFFLINE="1")
    run(python, "-I", HERE / "cpu-smoke.py", output / "cpu-smoke.json", env=env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("discover", "build", "cpu-smoke"))
    parser.add_argument("work", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    if sys.platform != "linux" or os.uname().machine != "x86_64" or os.getenv("GITHUB_ACTIONS") != "true":
        parser.error("This command runs on the Linux x86-64 hosted package lane")
    work = args.work.resolve()
    output = args.output.resolve()
    work.mkdir()
    output.mkdir()
    runtime = work / "archive-root"
    python = bootstrap(work, runtime)
    wheelhouse = work / "wheelhouse"
    wheelhouse.mkdir()
    if args.mode == "cpu-smoke":
        cpu_smoke(python, work, output)
        return
    rocm_wheel = rocm_metawheel(python, work, wheelhouse)
    if args.mode == "discover":
        discover(python, work, wheelhouse, output, rocm_wheel)
        return
    lock = json.loads((HERE / "wheel-lock.json").read_text(encoding="utf-8"))
    site = wheelhouse_install(python, work, runtime, wheelhouse, rocm_wheel, lock)
    write_notices(runtime, site, lock["wheels"])
    dump(runtime / "notices/sources.json", lock)
    shutil.rmtree(wheelhouse)
    shutil.rmtree(python.parent.parent)
    assemble_archive(runtime, output)
    shutil.rmtree(runtime)


if __name__ == "__main__":
    main()
