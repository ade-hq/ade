"""Resolve, install, or qualify the pinned vLLM ROCm runtime."""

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
from tempfile import TemporaryDirectory
from urllib.parse import quote, unquote, urlsplit
import zipfile

from licences import notice_path, require_review, validate_bundled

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
ROCM_BUILD_ENV = {"SOURCE_DATE_EPOCH": "1700000000", "ROCM_SDK_TARGET_FAMILY": "gfx1100"}
LOCK_INPUTS = {
    "python": PYTHON, "rocm_metapackage_sdist": ROCM, "rocm_build_backend": SETUPTOOLS,
    "rocm_build_environment": ROCM_BUILD_ENV,
}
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
NOTICE_ORIGINS = {"sourceware.org", "git.kernel.org", "gitlab.inria.fr"}
WHEEL_ORIGINS = {"files.pythonhosted.org", "wheels.vllm.ai", "stable.repo.amd.com"}
ROCM_WHEEL = "rocm-10.0.0-py3-none-any.whl"
ENTRYPOINT = "bin/ade-vllm"
ARCHIVE = PROFILE + ".tar.zst"
BUILD_MANIFEST_SCHEMA = 2
STAGING_MARGIN_BYTES = 128 * 1024 * 1024


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def dump(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def name_key(name):
    return re.sub(r"[-_.]+", "-", name).lower()


def check_url(url, *, supplemental=False, release=False):
    parsed = urlsplit(url)
    origins = ORIGINS | NOTICE_ORIGINS if supplemental else ORIGINS
    query_allowed = supplemental and parsed.netloc in NOTICE_ORIGINS
    if (parsed.scheme != "https" or not parsed.hostname or parsed.username or parsed.password
            or (not release and parsed.netloc not in origins) or parsed.fragment
            or (parsed.query and not query_allowed)):
        raise ValueError(f"Unexpected upstream artifact origin: {parsed.hostname}")
    return unquote(Path(parsed.path).name)


def verify(path, digest):
    if not re.fullmatch(r"[0-9a-f]{64}", digest) or sha256(path) != digest:
        raise ValueError(f"SHA-256 mismatch for {path.name}")


def download(source, directory, *, supplemental=False, release=False):
    filename = check_url(source["url"], supplemental=supplemental, release=release)
    if filename != source["filename"] or filename in ("", ".", ".."):
        raise ValueError("Artifact filename does not match its URL")
    dest = directory / filename
    # curl waits 1, 2, 4 ... 128 seconds between tries, or as long as Retry-After asks.
    run("curl", "--disable", "--fail", "--silent", "--show-error", "--location",
        "--proto", "=https", "--proto-redir", "=https",
        "--connect-timeout", "15", "--max-time", "1200",
        "--retry", "8", "--retry-max-time", "300",
        "--output", dest, source["url"])
    if "sha256" in source:
        verify(dest, source["sha256"])
    return dest


def pip(python, *args, **kwargs):
    run(python, "-I", "-m", "pip", "--isolated", "--disable-pip-version-check", "--no-input",
        *args, **kwargs)


def bootstrap(work, runtime):
    source = download(PYTHON, work)
    download_bytes = source.stat().st_size
    with tarfile.open(source) as archive:
        archive.extractall(runtime, filter="data")
    source.unlink()
    python = runtime / "python/bin/python3.12"
    builder = work / "builder"
    run(python, "-I", "-m", "venv", builder)
    return builder / "bin/python", download_bytes


def rocm_metawheel(python, work, wheelhouse):
    setuptools = download(SETUPTOOLS, work)
    source = download(ROCM, work)
    pip(python, "install", "--no-index", "--no-deps", setuptools)
    build_env = dict(os.environ, **ROCM_BUILD_ENV)
    pip(python, "wheel", "--no-index", "--no-build-isolation", "--no-deps",
        "--wheel-dir", wheelhouse, source, env=build_env)
    return wheelhouse / ROCM_WHEEL


def bundled_libraries(name, members):
    if name == "rocm-sdk-core":
        prefix = "_rocm_sdk_core/lib/rocm_sysdeps/lib/"
    elif name in ("numpy", "scipy", "opencv-python-headless"):
        prefix = f"{name.replace('-', '_')}.libs/"
    else:
        return []
    return sorted(path for path in members if path.startswith(prefix)
                  and re.search(r"\.so(?:\.[0-9.]+)?$", path))


def metadata(wheel, *, include_legacy_license=False):
    with zipfile.ZipFile(wheel) as archive:
        members = archive.namelist()
        dist_metadata = [name for name in members
                         if name.count("/") == 1 and name.endswith(".dist-info/METADATA")]
        if len(dist_metadata) != 1:
            raise ValueError(f"Expected one top-level distribution METADATA in {wheel.name}")
        info = email.message_from_bytes(archive.read(dist_metadata[0]))
        notices = [
            name for name in members
            if not name.endswith("/") and (
                "/licenses/" in name.lower()
                or re.match(r"(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT|THIRD[_-]PARTY)([._-]|$)",
                            Path(name).name, re.I)
            )
        ]
    name = name_key(info["Name"])
    legacy = info["License"]
    result = {
        "name": name,
        "version": info["Version"],
        "license_expression": info["License-Expression"],
        "legacy_license_sha256": hashlib.sha256(legacy.encode("utf-8")).hexdigest()
        if legacy is not None else None,
        "license_classifiers": [
            item for item in info.get_all("Classifier", []) if item.startswith("License ::")
        ],
        "notice_paths": sorted(notices),
        "bundled_libraries": bundled_libraries(name, members),
    }
    if include_legacy_license:
        result["legacy_license"] = legacy
    return result


def sizes(wheel):
    """What core shows before an install: the download, and the files and folders on disk."""
    with zipfile.ZipFile(wheel) as archive:
        items = archive.infolist()
    folders = set()
    for item in items:
        parts = item.filename.rstrip("/").split("/")
        folders.update("/".join(parts[:end]) for end in range(1, len(parts) + item.is_dir()))
    files = sum((item.file_size + 4095) // 4096 * 4096 for item in items if not item.is_dir())
    return {"bytes": wheel.stat().st_size, "installed_bytes": files + 4096 * len(folders)}


def chips(name):
    """The cards a device wheel is for; other wheels are for every card."""
    device = re.search(r"-device-(gfx.+)$", name)
    if not device:
        return {}
    generic = {
        "gfx110x": ["gfx1100", "gfx1101"],
        "gfx115x": ["gfx1150", "gfx1151"],
        "gfx12-0": ["gfx1200", "gfx1201"],
    }
    return {"chips": generic.get(device[1], [device[1]])}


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
            entry = {"filename": wheel.name, "source": "rocm-metawheel", "hash_source": "built"}
        else:
            entry = {
                "filename": check_url(url), "url": url,
                "hash_source": "upstream" if upstream and urlsplit(url).hostname == "files.pythonhosted.org"
                else "first_download",
            }
            wheel = download({**entry, **({"sha256": upstream} if upstream else {})}, wheelhouse)
        described = metadata(wheel, include_legacy_license=True)
        entries.append({**entry, **described, **sizes(wheel), **chips(described["name"]),
                        "sha256": sha256(wheel)})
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


def preflight_lock(lock):
    if (lock["schema_version"], lock["profile"]) != (1, PROFILE):
        raise ValueError("Unknown vLLM wheel lock format or profile")
    if lock["inputs"] != LOCK_INPUTS or lock["selection_reason"] != SELECTION_REASON:
        raise ValueError("The reviewed lock must match the pinned packaging inputs")
    validate_stack(lock["wheels"])
    if not lock["standalone_components"]:
        raise ValueError("Standalone Python licence inventory missing")
    wheels_by_name = {entry["name"]: entry for entry in lock["wheels"]}
    published = wheels_by_name["rocm"]
    if (published.get("source"), published["filename"], published["hash_source"]) != (
        "rocm-metawheel", ROCM_WHEEL, "built"
    ) or "url" in published:
        raise ValueError("The ROCm metawheel must be the only ADE-published wheel")
    if not published.get("source_urls") or published.get("blocked") or published.get("bundled_components"):
        raise ValueError("Unresolved licence or source evidence for the published ROCm metawheel")
    require_review(published)
    if [notice["filename"] for notice in published["supplemental_notices"]] != ["LICENSE"]:
        raise ValueError("The published ROCm metawheel requires its pinned upstream LICENSE")

    filenames = set()
    for entry in lock["wheels"]:
        filename = entry["filename"]
        if (not filename.endswith(".whl") or filename in filenames
                or not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"])):
            raise ValueError(f"Invalid wheel pin for {entry['name']}")
        filenames.add(filename)
        if entry is not published and (
            "source" in entry or entry["hash_source"] not in ("upstream", "first_download")
            or check_url(entry["url"]) != filename
            or urlsplit(entry["url"]).netloc not in WHEEL_ORIGINS
        ):
            raise ValueError(f"Expected an official upstream wheel pin for {entry['name']}")

    for entry in lock["wheels"] + lock["standalone_components"]:
        validate_bundled(entry)
        if host := entry.get("shared_notice_from"):
            if host == entry["name"] or not wheels_by_name.get(host, {}).get("notice_paths"):
                raise ValueError(f"Missing host-wheel notices for {entry['name']}")
        grouped = [entry, *entry.get("bundled_components", [])]
        if any(component.get("blocked") for component in grouped):
            links = entry.get("upstream_licence_urls", [])
            if not links or any(urlsplit(link).scheme != "https" or not urlsplit(link).hostname
                                for link in links):
                raise ValueError(f"Missing upstream licence links for {entry['name']}")
        for component in grouped:
            for notice in component.get("supplemental_notices", []):
                if (check_url(notice["url"], supplemental=True) != notice["filename"]
                        or not re.fullmatch(r"[0-9a-f]{64}", notice["sha256"])):
                    raise ValueError(f"Unexpected supplemental notice filename for {component['name']}")
    return published


def wheelhouse_install(python, work, runtime, wheelhouse, rocm_wheel, entries):
    requirements = work / "requirements.txt"
    for entry in entries:
        wheel = rocm_wheel if entry.get("source") == "rocm-metawheel" else download(entry, wheelhouse)
        verify(wheel, entry["sha256"])
        observed = {**metadata(wheel), **sizes(wheel)}
        if chips(observed["name"]) != {key: entry[key] for key in ("chips",) if key in entry}:
            raise ValueError(f"Wheel card list drift for {wheel.name}")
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
    pip(python, "install", "--no-index", "--no-cache-dir", "--only-binary=:all:", "--require-hashes",
        "--find-links", wheelhouse, "--target", site, "--no-compile", "-r", requirements,
        env=dict(os.environ, TMPDIR=str(runtime.parent)))
    # pip-generated console scripts have the builder's absolute shebang.
    if (site / "bin").is_dir():
        shutil.rmtree(site / "bin")
    for direct_url in site.glob("*.dist-info/direct_url.json"):
        direct_url.unlink()
    shutil.rmtree(site / "pip", ignore_errors=False)
    for dist_info in site.glob("pip-*.dist-info"):
        shutil.rmtree(dist_info)
    for executable in (runtime / "python/bin").glob("pip*"):
        executable.unlink()
    ensurepip = site.parent / "ensurepip"
    if ensurepip.is_dir():
        shutil.rmtree(ensurepip)
    return site


def write_notices(runtime, site, lock):
    notices = runtime / "notices"
    notices.mkdir()
    inventory = []
    components = []
    wheels_by_name = {entry["name"]: entry for entry in lock["wheels"]}

    def record(entry, parent=None, *, standalone=False):
        name = f"{parent['name']}/{entry['name']}" if parent else entry["name"]
        installed_root = runtime / "python" if standalone else site
        paths = [(installed_root / notice_path(path)).resolve() for path in entry["notice_paths"]]
        if host := entry.get("shared_notice_from"):
            paths.extend((site / notice_path(path)).resolve()
                         for path in wheels_by_name[host]["notice_paths"])
        for number, notice in enumerate(entry.get("supplemental_notices", [])):
            dest = notices / name / str(number)
            dest.mkdir(parents=True)
            paths.append(download(notice, dest, supplemental=True))
        if not all(path.is_relative_to(runtime) and path.is_file() and path.stat().st_size
                   for path in paths):
            raise ValueError(f"Missing or empty installed licence notice for {name}")
        sources = entry.get("source_urls", [])
        links = (parent or entry).get("upstream_licence_urls", [])
        expression = entry.get("reviewed_license")
        licence = {
            "name": name, "version": entry["version"],
            "distribution": "ade" if entry.get("source") == "rocm-metawheel" else "upstream",
            "license": expression,
            "notice_paths": sorted({path.relative_to(runtime).as_posix() for path in paths}),
            "source_urls": sources,
        }
        if links:
            licence["upstream_licence_urls"] = links
        if reason := entry.get("blocked"):
            licence["unresolved_evidence"] = reason
        inventory.append(licence)
        component = {"type": "library", "name": name, "version": entry["version"]}
        if expression:
            component["licenses"] = [{"expression": expression}]
        if "sha256" in entry:
            component["hashes"] = [{"alg": "SHA-256", "content": entry["sha256"]}]
        if parent is None and not standalone:
            component["purl"] = f"pkg:pypi/{name}@{quote(entry['version'], safe='')}"
        if sources or links:
            component["externalReferences"] = [
                *({"type": "source-distribution", "url": url} for url in sources),
                *({"type": "license", "url": url} for url in links),
            ]
        components.append(component)

    for entry in lock["standalone_components"]:
        record(entry, standalone=True)
    for entry in lock["wheels"]:
        record(entry)
        for bundled in entry.get("bundled_components", []):
            record(bundled, parent=entry)
    dump(notices / "licenses.json", inventory)
    dump(runtime / "sbom.cdx.json", {
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {"component": {"type": "application", "name": PROFILE, "version": VERSION}},
        "components": components,
    })


def install_launcher(runtime):
    launcher = runtime / ENTRYPOINT
    launcher.parent.mkdir()
    shutil.copyfile(HERE / "launch.sh", launcher)
    launcher.chmod(0o755)


def build_metawheel(work, output, pin):
    python, _ = bootstrap(work, work / "builder-python")
    wheel = rocm_metawheel(python, work, output)
    verify(wheel, pin["sha256"])
    shutil.copyfile(work / ROCM["filename"], output / ROCM["filename"])
    download(pin["supplemental_notices"][0], output, supplemental=True)


def install_runtime(work, prefix, metawheel, lock, pin):
    if prefix.exists():
        raise FileExistsError(prefix)
    with TemporaryDirectory(prefix=".ade-vllm-", dir=prefix.parent) as scratch:
        runtime = Path(scratch) / "runtime"
        wheelhouse = work / "wheelhouse"
        wheelhouse.mkdir()
        if urlsplit(metawheel).scheme:
            wheel = download(dict(pin, url=metawheel), wheelhouse, release=True)
        else:
            wheel = wheelhouse / ROCM_WHEEL
            shutil.copyfile(metawheel, wheel)
            verify(wheel, pin["sha256"])
        python, python_bytes = bootstrap(work, runtime)
        if python_bytes != lock["standalone_python"]["bytes"]:
            raise ValueError("Standalone Python size drift")
        site = wheelhouse_install(python, work, runtime, wheelhouse, wheel, lock["wheels"])
        write_notices(runtime, site, lock)
        dump(runtime / "notices/sources.json", lock)
        dump(runtime / "install-sizes.json", {
            "standalone_python_bytes": python_bytes,
            "upstream_wheel_bytes": sum(path.stat().st_size for path in wheelhouse.iterdir()
                                        if path != wheel),
            "ade_metawheel_bytes": wheel.stat().st_size,
        })
        install_launcher(runtime)
        runtime.rename(prefix)


def assemble_archive(runtime, output):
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
    entry_count = 0
    with path.open("wb") as dest:
        with subprocess.Popen(["zstd", "-q", "-T2", "-3", "-c"], stdin=subprocess.PIPE,
                              stdout=dest) as encoder:
            with tarfile.open(fileobj=encoder.stdin, mode="w|", format=tarfile.GNU_FORMAT) as archive:
                def headers(member):
                    nonlocal entry_count
                    entry_count += 1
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
    unpack_limit = stream_bytes + STAGING_MARGIN_BYTES
    block_bytes = os.statvfs(output).f_frsize
    # Allow block rounding for each archived filesystem entry, including directories.
    allocated_limit = unpack_limit + entry_count * block_bytes
    dump(output / "build-manifest.json", {
        "schema_version": BUILD_MANIFEST_SCHEMA, "profile": PROFILE, "version": VERSION,
        "entrypoint": ENTRYPOINT,
        "sha256": sha256(path),
        "sizes": {
            "compressed_bytes": compressed, "expanded_bytes": sum(inode_sizes.values()),
            "tar_stream_bytes": stream_bytes, "unpack_limit_bytes": unpack_limit,
            "archive_entry_count": entry_count, "allocation_block_bytes": block_bytes,
            "allocated_limit_bytes": allocated_limit, "peak_staging_bytes": compressed + allocated_limit,
        },
    })
    shutil.copyfile(runtime / "sbom.cdx.json", output / "sbom.cdx.json")
    shutil.copyfile(runtime / "notices/licenses.json", output / "licenses.json")
    shutil.copyfile(runtime / "install-sizes.json", output / "install-sizes.json")


def cpu_smoke(python, work, output):
    cpu = download(CPU, work)
    pip(python, "install", "--no-cache-dir", "--only-binary=:all:",
        "--extra-index-url", "https://download.pytorch.org/whl/cpu", cpu)
    env = dict(os.environ, VLLM_TARGET_DEVICE="cpu", VLLM_CPU_KVCACHE_SPACE="1",
               VLLM_CPU_OMP_THREADS_BIND="auto", HF_HUB_OFFLINE="1")
    run(python, "-I", HERE / "cpu-smoke.py", output / "cpu-smoke.json", env=env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("discover", "build-metawheel", "install", "archive", "cpu-smoke"))
    parser.add_argument("work", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--metawheel", help="Path or pinned-release HTTPS URL for the converted ROCm wheel")
    args = parser.parse_args()
    if sys.platform != "linux" or os.uname().machine != "x86_64":
        parser.error("vLLM ROCm is available on Linux x86-64")
    if args.mode != "install" and os.getenv("GITHUB_ACTIONS") != "true":
        parser.error("Resolution, conversion and qualification run on the hosted package lane")
    if (args.mode == "install") != bool(args.metawheel):
        parser.error("--metawheel is required for install and only accepted in that mode")
    work = args.work.resolve()
    output = args.output.resolve()
    if args.mode in ("install", "build-metawheel"):
        lock = json.loads((HERE / "wheel-lock.json").read_text(encoding="utf-8"))
        pin = preflight_lock(lock)
    if args.mode == "install":
        if not work.is_dir():
            parser.error("The install scratch parent must be an existing directory")
        with TemporaryDirectory(prefix="ade-vllm-", dir=work) as scratch:
            install_runtime(Path(scratch), output, args.metawheel, lock, pin)
        return
    if args.mode == "archive":
        output.mkdir()
        assemble_archive(work, output)
        return
    work.mkdir()
    output.mkdir()
    if args.mode == "build-metawheel":
        build_metawheel(work, output, pin)
        return
    runtime = work / "archive-root"
    python, _ = bootstrap(work, runtime)
    wheelhouse = work / "wheelhouse"
    wheelhouse.mkdir()
    if args.mode == "cpu-smoke":
        cpu_smoke(python, work, output)
        return
    rocm_wheel = rocm_metawheel(python, work, wheelhouse)
    discover(python, work, wheelhouse, output, rocm_wheel)


if __name__ == "__main__":
    main()
