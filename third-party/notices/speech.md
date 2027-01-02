# Local speech

Supertonic 3 M1 INT8 uses speaker 5 of the 2026-05-11 tar archive published by the sherpa-onnx project. Supertone's original weights and speaker data are under BigScience Open RAIL-M. The terms include the restrictions in Attachment A. ADE shows these terms before the owner requests the voice pack.

- [Model terms and use restrictions](https://huggingface.co/supertone-oss-archive/supertonic-3/blob/aafc6e32416a594460b32413efc49d7fe4ce6d46/LICENSE)
- [Source model and notices](https://huggingface.co/supertone-oss-archive/supertonic-3/tree/aafc6e32416a594460b32413efc49d7fe4ce6d46)
- [Publisher INT8 archive](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/sherpa-onnx-supertonic-3-tts-int8-2026-05-11.tar.bz2), 128,774,318 bytes, SHA-256 `82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427`
- [English voice preview](https://k2-fsa.github.io/sherpa/onnx/tts/all/supertonic/v3/mp3/en/sid-5-en-0.mp3), 12,293 bytes, SHA-256 `4686984523cdc7c9d27a4a2146a1d5cfbcbb4656090d51c7d2f5a73e9c5e8b96`
- [Russian voice preview](https://k2-fsa.github.io/sherpa/onnx/tts/all/supertonic/v3/mp3/ru/sid-5-ru-0.mp3), 12,505 bytes, SHA-256 `8be6cd708cbd9831e13cb354d6f76690ea06e5f744a3b81989f49cded8efa4bd`

The [sherpa-onnx 2.0.4 runtime](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.4) is Apache-2.0. ADE fetches the library packages directly from that release, preserves their files and uses the pinned C API in a helper process. The [sherpa-onnx source and licence](https://github.com/k2-fsa/sherpa-onnx/tree/v2.0.4) accompany the release. Inspect the hosted archives and their linked dependencies, and verify their notices before distribution.

| Release archive suffix | Bytes | SHA-256 |
| --- | ---: | --- |
| linux-x64-shared-lib.tar.bz2 | 10,803,890 | `aa6c181dc00285bb56ad0c9d7dcce77e536d44e265f96cb87da29cc8761ab242` |
| linux-aarch64-shared-cpu-lib.tar.bz2 | 13,572,156 | `1d2aa0aa974438cca101bb7cbf54995bf305ac0f6992d058f2b3fe29b5c2008c` |
| osx-universal2-shared-lib.tar.bz2 | 20,618,611 | `d8d86685fdc42ee5b335d7bf1192b17d07a40bb53171d4dd9422b121befabce5` |
| win-x64-shared-MD-Release-lib.tar.bz2 | 8,037,686 | `02b6a651f12fbddab0264a5cacc91a99507e591e0407de3c3a136495797bb838` |
| win-arm64-shared-MD-Release-lib.tar.bz2 | 7,675,513 | `3409100eb859c33ffb6922ccf274b312ba5b94621ffff09665776932a0dfb0a6` |
