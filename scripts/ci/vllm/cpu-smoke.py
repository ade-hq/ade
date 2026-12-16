"""Exercise one generation on upstream's separate CPU build without model downloads."""

from importlib.metadata import version
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

import torch
from transformers import LlamaConfig, LlamaForCausalLM

from vllm import LLM, SamplingParams, TokensPrompt
from vllm.platforms import current_platform


def main(output):
    vllm_version = version("vllm")
    if vllm_version != "0.34.0+cpu":
        raise RuntimeError(f"Expected vLLM 0.34.0+cpu, got {vllm_version}")
    if not current_platform.is_cpu() or torch.version.cuda or torch.version.hip:
        raise RuntimeError(f"Expected CPU execution with CPU-only Torch, got {torch.__version__}")
    torch.manual_seed(271)
    with TemporaryDirectory() as directory:
        LlamaForCausalLM(LlamaConfig(
            vocab_size=128, hidden_size=128, intermediate_size=256,
            num_attention_heads=4, num_key_value_heads=4, num_hidden_layers=1,
        )).save_pretrained(directory)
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


if __name__ == "__main__":
    main(sys.argv[1])
