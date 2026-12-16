#!/bin/sh
set -eu

case $0 in
    /*) entry=$0 ;;
    *) entry=$PWD/$0 ;;
esac
prefix=$(CDPATH='' cd -- "${entry%/*}/.." && pwd -P)
python=$prefix/python
site=$python/lib/python3.12/site-packages
rocm_core=$site/_rocm_sdk_core
rocm_libraries=$site/_rocm_sdk_libraries

unset LD_PRELOAD ROCM_SDK_PRELOAD_LIBRARIES
export LD_LIBRARY_PATH="$rocm_core/lib:$rocm_libraries/lib:$site/torch/lib:$python/lib"
export PATH="$python/bin:$rocm_core/bin:$site/ninja/data/bin:/usr/bin:/bin"
export ROCM_PATH="$rocm_core"
# Matches the v0.34.0 ROCm image's workaround for queue teardown.
export ROCPROFILER_QUEUE_INTERPOSITION=0

# The CI verifier exercises the same isolated interpreter and library path.
if [ "$#" -eq 1 ] && [ "$1" = --ade-import-smoke ]; then
    exec "$python/bin/python3.12" -IB -c '
import json
from importlib.metadata import version
from pathlib import Path
import sys

import rocm_sdk
import torch
import triton
import vllm

prefix = Path(sys.prefix).resolve()
versions = {module.__name__: module.__version__ for module in (rocm_sdk, torch, triton, vllm)}
versions["vllm"] = version("vllm")
for module in (rocm_sdk, torch, triton, vllm):
    assert Path(module.__file__).resolve().is_relative_to(prefix), module.__file__
assert sys.version_info[:3] == (3, 12, 16)
assert versions["rocm_sdk"] == "10.0.0"
assert versions["torch"] == "2.13.0+rocm10.0.0" and torch.version.hip
assert versions["vllm"] == "0.34.0+rocm100"
assert not torch.cuda.is_available()
print(json.dumps({"prefix": str(prefix), "versions": versions}, sort_keys=True))
'
fi
exec "$python/bin/python3.12" -IB -m vllm.entrypoints.cli.main "$@"
