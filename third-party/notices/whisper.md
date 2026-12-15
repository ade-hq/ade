# whisper.cpp and Whisper Tiny

ADE fetches both assets directly from their publishers when the owner first imports audio. It verifies the pinned SHA-256 before use. The meeting audio stays on the owner's host.

- whisper.cpp b5907 (v1.9.6), MIT, Copyright (c) 2023–2026 The ggml authors. [Release archives](https://github.com/ggml-org/whisper.cpp/releases/tag/b5907) · [Pinned build source and LICENSE](https://github.com/ggml-org/whisper.cpp/blob/5eaee0cc9024eb9e9a99469199920c8b7f5cb9ec/LICENSE).
  - Linux x86-64, 10,413,708 bytes, SHA-256 `a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd`.
  - Linux ARM64, 4,623,550 bytes, SHA-256 `da2e86ac058e1db0281167355428665b82c0d92e4506d186a3894bec55ceefef`.
- Whisper Tiny, MIT, Copyright (c) OpenAI. The multilingual model is OpenAI's Whisper Tiny, converted to ggml format by the whisper.cpp upstream project. [Publisher revision 5359861c739e955e79d9a303bcbc70fb988958b1](https://huggingface.co/ggerganov/whisper.cpp/blob/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.bin) · [OpenAI source and LICENSE](https://github.com/openai/whisper/blob/main/LICENSE).
  - Model file `ggml-tiny.bin`, 77,691,713 bytes, SHA-256 `be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21`.
