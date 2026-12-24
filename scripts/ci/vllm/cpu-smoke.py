"""CPU checks of vLLM on one tiny Llama model, written here without downloads.

`cpu-smoke.py <output>` generates one token on upstream's separate CPU build.
`cpu-smoke.py --package <qualification folder> <output>` runs the package the ROCm job has just
built: core's store installs its archive, and core's vLLM adapter starts it on the CPU with the
adapter's own environment, reads one answer over the OpenAI API and stops it (local-engines.md
5.1). A socket path over the limit fails the start. When that case fails, the same launcher of the
package starts once more directly with the adapter's arguments and environment, and its exit and
the end of its output are printed with the key removed.
"""

from importlib.metadata import version
import json
import math
import os
from pathlib import Path
import random
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory, mkdtemp
import time
from urllib.request import Request, urlopen

HIDDEN = 128
INTERMEDIATE = 256
VOCABULARY = 128
HEADS = 4
CONTEXT = 64
SPECIAL = ["<unk>", "<s>", "</s>"]
WORDS = SPECIAL + [f"w{index}" for index in range(VOCABULARY - len(SPECIAL))]
REPO = Path(__file__).resolve().parents[3]
HOSTED_TEST = "runtime_packages::vllm::serving::tests::the_hosted_package_answers_once_on_the_cpu_and_stops"
SERVED_NAME = "ade-cpu-smoke"
# The direct run of the launcher after a failed case: its time limit, the poll of its model list
# and the lines of its output that are printed.
LAUNCHER_BOUND = 600
LAUNCHER_POLL = 2
STOP_BOUND = 30
OUTPUT_LINES = 200


def write_model(directory):
    """One Llama layer with seeded random weights, a word-level tokenizer and a chat template."""
    directory = Path(directory)
    (directory / "config.json").write_text(json.dumps({
        "architectures": ["LlamaForCausalLM"], "model_type": "llama", "vocab_size": VOCABULARY,
        "hidden_size": HIDDEN, "intermediate_size": INTERMEDIATE, "num_attention_heads": HEADS,
        "num_key_value_heads": HEADS, "num_hidden_layers": 1, "max_position_embeddings": CONTEXT,
        "hidden_act": "silu", "rms_norm_eps": 1e-6, "rope_theta": 10000.0, "tie_word_embeddings": False,
        "bos_token_id": 1, "eos_token_id": 2, "torch_dtype": "float32",
    }), encoding="utf-8")
    layer = "model.layers.0."
    tensors = [("model.embed_tokens.weight", [VOCABULARY, HIDDEN])]
    tensors += [(f"{layer}self_attn.{name}_proj.weight", [HIDDEN, HIDDEN]) for name in "qkvo"]
    tensors += [(f"{layer}mlp.gate_proj.weight", [INTERMEDIATE, HIDDEN]),
                (f"{layer}mlp.up_proj.weight", [INTERMEDIATE, HIDDEN]),
                (f"{layer}mlp.down_proj.weight", [HIDDEN, INTERMEDIATE]),
                (f"{layer}input_layernorm.weight", [HIDDEN]),
                (f"{layer}post_attention_layernorm.weight", [HIDDEN]),
                ("model.norm.weight", [HIDDEN]),
                ("lm_head.weight", [VOCABULARY, HIDDEN])]
    generator = random.Random(271)
    header = {"__metadata__": {"format": "pt"}}
    data = bytearray()
    for name, shape in tensors:
        count = math.prod(shape)
        if name.endswith("norm.weight"):
            values = [1.0] * count
        else:
            values = [generator.gauss(0.0, 0.02) for _ in range(count)]
        start = len(data)
        data += struct.pack(f"<{count}f", *values)
        header[name] = {"dtype": "F32", "shape": shape, "data_offsets": [start, len(data)]}
    encoded = json.dumps(header, separators=(",", ":")).encode()
    encoded += b" " * (-len(encoded) % 8)
    (directory / "model.safetensors").write_bytes(struct.pack("<Q", len(encoded)) + encoded + data)
    (directory / "tokenizer.json").write_text(json.dumps({
        "version": "1.0", "truncation": None, "padding": None,
        "added_tokens": [
            {"id": index, "content": token, "single_word": False, "lstrip": False, "rstrip": False,
             "normalized": False, "special": True}
            for index, token in enumerate(SPECIAL)
        ],
        "normalizer": None, "pre_tokenizer": {"type": "Whitespace"}, "post_processor": None,
        "decoder": None,
        "model": {"type": "WordLevel", "vocab": {token: index for index, token in enumerate(WORDS)},
                  "unk_token": "<unk>"},
    }), encoding="utf-8")
    (directory / "tokenizer_config.json").write_text(json.dumps({
        "tokenizer_class": "PreTrainedTokenizerFast", "unk_token": "<unk>", "bos_token": "<s>",
        "eos_token": "</s>", "model_max_length": CONTEXT,
        "chat_template": "{% for message in messages %}{{ message['content'] }} {% endfor %}",
    }), encoding="utf-8")


def upstream(output):
    import torch
    from vllm import LLM, SamplingParams, TokensPrompt
    from vllm.platforms import current_platform

    vllm_version = version("vllm")
    if vllm_version != "0.34.0+cpu":
        raise RuntimeError(f"Expected vLLM 0.34.0+cpu, got {vllm_version}")
    if not current_platform.is_cpu() or torch.version.cuda or torch.version.hip:
        raise RuntimeError(f"Expected CPU execution with CPU-only Torch, got {torch.__version__}")
    with TemporaryDirectory() as directory:
        write_model(directory)
        llm = LLM(model=directory, skip_tokenizer_init=True, dtype="float32",
                  max_model_len=32, max_num_seqs=1, enforce_eager=True)
        results = llm.generate(
            [TokensPrompt(prompt_token_ids=[1, 2, 3])],
            SamplingParams(temperature=0, max_tokens=1, detokenize=False, ignore_eos=True),
        )
        if len(results) != 1 or len(results[0].outputs[0].token_ids) != 1:
            raise RuntimeError("CPU smoke did not generate one token")
    Path(output).write_text(json.dumps({
        "vllm": vllm_version, "torch": torch.__version__, "generated_tokens": 1,
    }) + "\n", encoding="utf-8")


def package(qualification, output):
    from package import ARCHIVE

    with TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as scratch:
        model = Path(scratch) / "model"
        model.mkdir()
        write_model(model)
        result = Path(scratch) / "result.json"
        try:
            subprocess.run([
                "cargo", "test", "--locked", "-p", "ade-core", "--lib", HOSTED_TEST,
                "--", "--exact", "--ignored", "--nocapture",
            ], check=True, cwd=REPO, env=dict(
                os.environ, ADE_VLLM_ARCHIVE=str(qualification / ARCHIVE),
                ADE_VLLM_MANIFEST=str(qualification / "build-manifest.json"), ADE_VLLM_MODEL=str(model),
                ADE_VLLM_ROOT=scratch, ADE_VLLM_RESULT=str(result),
                CARGO_INCREMENTAL="0", CARGO_PROFILE_TEST_DEBUG="0",
            ))
        except subprocess.CalledProcessError:
            try:
                launch_directly(qualification, model, Path(scratch))
            except Exception as error:
                print(f"The direct launcher run could not start: {error!r}", flush=True)
            raise
        record = json.loads(result.read_text(encoding="utf-8"))
    print(json.dumps(record, sort_keys=True), flush=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(record, sort_keys=True) + "\n", encoding="utf-8")


def answers(port, key):
    """Whether the server lists the served model, as the adapter's readiness check reads it."""
    request = Request(f"http://127.0.0.1:{port}/v1/models", headers={"Authorization": f"Bearer {key}"})
    try:
        with urlopen(request, timeout=5) as reply:
            models = json.loads(reply.read(256 * 1024))
    except (OSError, ValueError):
        return False
    entries = models.get("data") if isinstance(models, dict) else None
    return isinstance(entries, list) and any(
        isinstance(entry, dict) and entry.get("id") == SERVED_NAME for entry in entries
    )


def stop_group(launcher):
    """Ends the launcher's whole process group, as the engine starts workers of its own."""
    for sent in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(launcher.pid, sent)
        except ProcessLookupError:
            break
        try:
            launcher.wait(timeout=STOP_BOUND)
        except subprocess.TimeoutExpired:
            pass


def launch_directly(qualification, model, scratch):
    """Starts the package's launcher once more as core's adapter starts it on the CPU: the same
    arguments, working directory and complete environment (vllm/launch.rs and vllm/serving.rs,
    local-engines.md 5.1), and prints how it ended and the end of its output without the key."""
    from package import ARCHIVE, ENTRYPOINT
    from verify import extract

    manifest = json.loads((qualification / "build-manifest.json").read_text(encoding="utf-8"))
    prefix = scratch / "direct-prefix"
    runtime = scratch / "direct-runtime"
    for folder in (prefix, runtime / "cache", runtime / "config"):
        folder.mkdir(parents=True)
    extract(qualification / ARCHIVE, prefix, manifest["sizes"])
    sockets = Path(mkdtemp(prefix="v", dir=os.environ.get("XDG_RUNTIME_DIR") or "/tmp"))
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    key = secrets.token_urlsafe(32)
    arguments = [
        str(prefix / ENTRYPOINT), "serve", str(model), "--served-model-name", SERVED_NAME,
        "--host", "127.0.0.1", "--port", str(port), "--tensor-parallel-size", "1",
    ]
    environment = {
        "PATH": "/usr/bin:/bin", "HF_HUB_OFFLINE": "1", "VLLM_NO_USAGE_STATS": "1", "DO_NOT_TRACK": "1",
        "VLLM_TARGET_DEVICE": "cpu", "HIP_VISIBLE_DEVICES": "", "CUDA_VISIBLE_DEVICES": "",
        "ROCR_VISIBLE_DEVICES": "", "HOME": str(runtime), "TMPDIR": str(sockets),
        "VLLM_CACHE_ROOT": str(runtime / "cache"), "VLLM_CONFIG_ROOT": str(runtime / "config"),
        "VLLM_RPC_BASE_PATH": str(sockets), "VLLM_API_KEY": key,
    }
    log = scratch / "direct-launcher.log"
    print(f"The case failed; the package's launcher starts once more directly, for up to "
          f"{LAUNCHER_BOUND} s: {' '.join(arguments[1:])}", flush=True)
    started = time.monotonic()
    with open(log, "wb") as sink:
        launcher = subprocess.Popen(arguments, cwd=prefix, env=environment, stdin=subprocess.DEVNULL,
                                    stdout=sink, stderr=subprocess.STDOUT, start_new_session=True)
    try:
        ready = False
        while launcher.poll() is None and time.monotonic() - started < LAUNCHER_BOUND:
            if answers(port, key):
                ready = True
                break
            time.sleep(LAUNCHER_POLL)
        code = launcher.poll()
        elapsed = round(time.monotonic() - started)
    finally:
        stop_group(launcher)
    if code is not None:
        print(f"Direct launcher run: exited by itself with code {code} after {elapsed} s", flush=True)
    elif ready:
        print(f"Direct launcher run: listed {SERVED_NAME} on /v1/models after {elapsed} s, then stopped",
              flush=True)
    else:
        print(f"Direct launcher run: still running at the {LAUNCHER_BOUND} s limit, then stopped",
              flush=True)
    lines = log.read_text(encoding="utf-8", errors="replace").replace(key, "[key]").splitlines()
    print(f"Last {OUTPUT_LINES} lines of its output:", flush=True)
    for line in lines[-OUTPUT_LINES:]:
        print(line, flush=True)
    shutil.rmtree(sockets, ignore_errors=True)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--package":
        if os.getenv("GITHUB_ACTIONS") != "true":
            sys.exit("The package run on the CPU runs on the hosted package lane")
        package(Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve())
    elif len(sys.argv) == 2:
        upstream(sys.argv[1])
    else:
        sys.exit(__doc__)
