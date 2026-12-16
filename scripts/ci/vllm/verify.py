"""Verify the assembled vLLM artifact and exercise it from two package prefixes."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory

from package import (
    ARCHIVE, BUILD_MANIFEST_SCHEMA, ENTRYPOINT, HERE, PROFILE, STAGING_MARGIN_BYTES, VERSION, dump, sha256,
)


class StageError(Exception):
    def __init__(self, code, measured, allowed, detail=""):
        self.code = code
        message = f"{code}: measured_bytes={measured}, allowed_bytes={allowed}"
        super().__init__(f"{message}, {detail}" if detail else message)


def validate_transfer(archive, manifest, available):
    sizes = manifest["sizes"]
    if sizes["peak_staging_bytes"] > available:
        raise StageError("disk_shortage", sizes["peak_staging_bytes"], available)
    received = archive.stat().st_size
    if received != sizes["compressed_bytes"]:
        raise StageError("size_mismatch", received, sizes["compressed_bytes"])
    digest = sha256(archive)
    if digest != manifest["sha256"]:
        raise StageError("digest_mismatch", received, sizes["compressed_bytes"],
                         f"measured_sha256={digest}, expected_sha256={manifest['sha256']}")


def require_stage_error(expected, *args):
    try:
        validate_transfer(*args)
    except StageError as error:
        if error.code == expected:
            print(f"Expected staging refusal: {error}", flush=True)
            return
        raise
    raise AssertionError(f"Expected staging to fail with {expected}")


class BoundedStream:
    def __init__(self, source, limit):
        self.source = source
        self.limit = limit
        self.bytes_read = 0

    def read(self, size):
        data = self.source.read(min(size, self.limit - self.bytes_read + 1))
        self.bytes_read += len(data)
        if self.bytes_read > self.limit:
            raise StageError("unpack_limit_exceeded", self.bytes_read, self.limit)
        return data


def extract(archive, prefix, sizes):
    with subprocess.Popen(["zstd", "-q", "-dc", archive], stdout=subprocess.PIPE) as decoder:
        stream = BoundedStream(decoder.stdout, sizes["unpack_limit_bytes"])
        extracted = 0
        names = set()
        try:
            with tarfile.open(fileobj=stream, mode="r|") as tar:
                for member in tar:
                    if member.name in names or not (member.isdir() or member.isfile() or member.islnk()):
                        raise StageError("invalid_archive", stream.bytes_read, stream.limit,
                                         "duplicate path or unsupported member type")
                    names.add(member.name)
                    extracted += member.size
                    tar.extract(member, prefix, filter="data")
            while stream.read(65536):
                pass
        except BaseException:
            decoder.kill()
            raise
        if decoder.wait():
            raise StageError("invalid_archive", stream.bytes_read, stream.limit, "decoder failed")
    if stream.bytes_read != sizes["tar_stream_bytes"]:
        raise StageError("tar_stream_size_mismatch", stream.bytes_read, sizes["tar_stream_bytes"])
    if extracted != sizes["expanded_bytes"]:
        raise StageError("expanded_size_mismatch", extracted, sizes["expanded_bytes"])
    if len(names) != sizes["archive_entry_count"]:
        raise StageError("archive_entry_count_mismatch", stream.bytes_read, sizes["tar_stream_bytes"],
                         f"measured_entries={len(names)}, expected_entries={sizes['archive_entry_count']}")


def verify_notices(prefix, output):
    for name, path in (("licenses.json", "notices/licenses.json"), ("sbom.cdx.json", "sbom.cdx.json"),
                       ("install-sizes.json", "install-sizes.json")):
        if sha256(output / name) != sha256(prefix / path):
            raise ValueError(f"Archive and evidence differ for {path}")
    packages = json.loads((prefix / "notices/licenses.json").read_text(encoding="utf-8"))
    sbom = json.loads((prefix / "sbom.cdx.json").read_text(encoding="utf-8"))
    if {item["name"].lower() for item in sbom["components"]} != {item["name"] for item in packages}:
        raise ValueError("SBOM and licence inventory cover different components")
    if {item["name"] for item in packages if item["distribution"] == "ade"} != {"rocm"}:
        raise ValueError("The licence inventory must identify only rocm as ADE-published")
    for package in packages:
        if package.get("unresolved_evidence") and not package.get("upstream_licence_urls"):
            raise ValueError(f"Missing upstream licence links for {package['name']}")
        for name in package["notice_paths"]:
            path = (prefix / name).resolve()
            if not path.is_relative_to(prefix) or not path.is_file() or not path.stat().st_size:
                raise ValueError(f"Invalid notice path for {package['name']}")


def main(output, temp):
    archive = output / ARCHIVE
    manifest = json.loads((output / "build-manifest.json").read_text(encoding="utf-8"))
    if (manifest["schema_version"], manifest["profile"], manifest["version"], manifest["entrypoint"]) != (
        BUILD_MANIFEST_SCHEMA, PROFILE, VERSION, ENTRYPOINT
    ):
        raise ValueError("Unknown build manifest identity")
    sizes = manifest["sizes"]
    print(json.dumps(sizes, sort_keys=True), flush=True)
    stream_limit = sizes["tar_stream_bytes"] + STAGING_MARGIN_BYTES
    if sizes["unpack_limit_bytes"] != stream_limit:
        raise StageError("invalid_stream_budget", sizes["unpack_limit_bytes"], stream_limit)
    block_bytes = os.statvfs(temp).f_frsize
    if block_bytes > sizes["allocation_block_bytes"]:
        raise StageError("allocation_block_exceeds_manifest", block_bytes, sizes["allocation_block_bytes"])
    allocation = stream_limit + sizes["archive_entry_count"] * sizes["allocation_block_bytes"]
    if sizes["allocated_limit_bytes"] != allocation:
        raise StageError("invalid_allocation_budget", sizes["allocated_limit_bytes"], allocation)
    peak = sizes["peak_staging_bytes"]
    required = sizes["compressed_bytes"] + allocation
    if peak != required:
        raise StageError("invalid_peak_staging_budget", peak, required)
    require_stage_error("disk_shortage", archive, manifest, peak - 1)
    wrong_digest = hashlib.sha256(bytes.fromhex(manifest["sha256"])).hexdigest()
    require_stage_error("digest_mismatch", archive, dict(manifest, sha256=wrong_digest), peak)
    validate_transfer(archive, manifest, shutil.disk_usage(temp).free + archive.stat().st_size)

    results = []
    repo = HERE.parents[2]
    env = {
        "PATH": "/usr/bin:/bin",
        "LANG": "C.UTF-8",
        "HF_HUB_OFFLINE": "1",
        "TRANSFORMERS_OFFLINE": "1",
        "HIP_VISIBLE_DEVICES": "",
        "ROCR_VISIBLE_DEVICES": "",
    }
    for relative, extractor in (("one", "python"), ("nested prefix/two", "ade-core")):
        with TemporaryDirectory(dir=temp) as scratch:
            root = Path(scratch)
            prefix = root / relative
            prefix.mkdir(parents=True)
            if extractor == "python":
                extract(archive, prefix, sizes)
            else:
                subprocess.run([
                    "cargo", "test", "--locked", "-p", "ade-core", "--lib",
                    "runtime_packages::vllm::tests::hosted_archive_uses_the_store_extractor",
                    "--", "--exact", "--ignored",
                ], check=True, cwd=repo, env=dict(
                    os.environ, ADE_VLLM_ARCHIVE=str(archive),
                    ADE_VLLM_MANIFEST=str(output / "build-manifest.json"), ADE_VLLM_PREFIX=str(prefix),
                    CARGO_INCREMENTAL="0", CARGO_PROFILE_TEST_DEBUG="0",
                ))
            usage = subprocess.check_output(["du", "-s", "-B1", prefix], text=True)
            allocated = int(usage.split()[0])
            if allocated > allocation:
                raise StageError("allocated_size_exceeds_allocation_limit", allocated, allocation)
            print(f"{extractor} allocation: measured_bytes={allocated}, allowed_bytes={allocation}",
                  flush=True)
            verify_notices(prefix, output)
            result = subprocess.run([prefix / ENTRYPOINT, "--ade-import-smoke"],
                                    check=True, capture_output=True, text=True,
                                    cwd=root, env=dict(env, HOME=str(root)), timeout=180)
            record = json.loads(result.stdout.splitlines()[-1])
            if record["prefix"] != str(prefix / "python"):
                raise ValueError("Interpreter escaped its installation prefix")
            results.append({
                "prefix": relative, "extractor": extractor, "allocated_bytes": allocated,
                "allocated_limit_bytes": allocation, "unpack_limit_bytes": stream_limit,
                "versions": record["versions"],
            })
    dump(output / "archive-verification.json", {
        "digest_mismatch": "refused", "disk_shortage": "refused", "gpu_import_smokes": results,
    })


if __name__ == "__main__":
    if os.getenv("GITHUB_ACTIONS") != "true":
        sys.exit("Artifact verification runs on the hosted package lane")
    main(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
