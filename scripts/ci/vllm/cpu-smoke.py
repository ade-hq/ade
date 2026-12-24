"""CPU checks on upstream's separate CPU build of vLLM, with one tiny Llama model written here
without downloads: one generated token, and one answer through core's vLLM adapter from a build
whose launcher only runs this vLLM (local-engines.md 5.1).
"""

from importlib.metadata import version
import json
import math
import os
from pathlib import Path
import random
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

import torch

from vllm import LLM, SamplingParams, TokensPrompt
from vllm.platforms import current_platform

HIDDEN = 128
INTERMEDIATE = 256
VOCABULARY = 128
HEADS = 4
CONTEXT = 64
SPECIAL = ["<unk>", "<s>", "</s>"]
WORDS = SPECIAL + [f"w{index}" for index in range(VOCABULARY - len(SPECIAL))]
REPO = Path(__file__).resolve().parents[3]
ADAPTER_TEST = (
    "runtime_packages::vllm::serving::tests::"
    "a_real_vllm_on_the_cpu_answers_once_through_the_adapter_and_stops"
)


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


def main(output):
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
        # The adapter starts the launcher with its own arguments and environment, so the launcher
        # runs this vLLM by its path.
        subprocess.run([
            "cargo", "test", "--locked", "-p", "ade-core", "--lib", ADAPTER_TEST,
            "--", "--exact", "--ignored", "--nocapture",
        ], check=True, cwd=REPO, env=dict(
            os.environ, ADE_VLLM_COMMAND=str(Path(sys.executable).with_name("vllm")),
            ADE_VLLM_MODEL=directory, CARGO_INCREMENTAL="0", CARGO_PROFILE_TEST_DEBUG="0",
        ))
    Path(output).write_text(json.dumps({
        "vllm": vllm_version, "torch": torch.__version__, "generated_tokens": 1,
        "adapter_answers": 1,
    }) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(sys.argv[1])
