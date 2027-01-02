# Local speech

Supertonic 3 M1 INT8 uses speaker 5 of the 2026-05-11 tar archive published by the sherpa-onnx project. Supertone's original weights and speaker data are under BigScience Open RAIL-M. The terms include the restrictions in Attachment A. ADE shows these terms before the owner requests the voice pack.

- [Model terms and use restrictions](https://huggingface.co/supertone-oss-archive/supertonic-3/blob/aafc6e32416a594460b32413efc49d7fe4ce6d46/LICENSE)
- [Source model and notices](https://huggingface.co/supertone-oss-archive/supertonic-3/tree/aafc6e32416a594460b32413efc49d7fe4ce6d46)
- [Publisher INT8 archive](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/sherpa-onnx-supertonic-3-tts-int8-2026-05-11.tar.bz2), 128,774,318 bytes, SHA-256 `82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427`
- [English voice preview](https://k2-fsa.github.io/sherpa/onnx/tts/all/supertonic/v3/mp3/en/sid-5-en-0.mp3), 12,293 bytes, SHA-256 `4686984523cdc7c9d27a4a2146a1d5cfbcbb4656090d51c7d2f5a73e9c5e8b96`
- [Russian voice preview](https://k2-fsa.github.io/sherpa/onnx/tts/all/supertonic/v3/mp3/ru/sid-5-ru-0.mp3), 12,505 bytes, SHA-256 `8be6cd708cbd9831e13cb354d6f76690ea06e5f744a3b81989f49cded8efa4bd`

The [sherpa-onnx 2.0.4 runtime](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.4) is Apache-2.0. ADE fetches the library packages directly from that release, preserves their files and uses the pinned C API in a helper process. The [sherpa-onnx source and licence](https://github.com/k2-fsa/sherpa-onnx/tree/v2.0.4) accompany the release. The build combines the [ADE notice template](speech-runtime.txt) and the exact upstream texts listed below. ADE publishes the result as `THIRD-PARTY-NOTICES.txt` alongside the runtime, model and licence revision in each installed voice pack.

| Release archive suffix | Bytes | SHA-256 |
| --- | ---: | --- |
| linux-x64-shared-lib.tar.bz2 | 10,803,890 | `aa6c181dc00285bb56ad0c9d7dcce77e536d44e265f96cb87da29cc8761ab242` |
| linux-aarch64-shared-cpu-lib.tar.bz2 | 13,572,156 | `1d2aa0aa974438cca101bb7cbf54995bf305ac0f6992d058f2b3fe29b5c2008c` |
| osx-universal2-shared-lib.tar.bz2 | 20,618,611 | `d8d86685fdc42ee5b335d7bf1192b17d07a40bb53171d4dd9422b121befabce5` |
| win-x64-shared-MD-Release-lib.tar.bz2 | 8,037,686 | `02b6a651f12fbddab0264a5cacc91a99507e591e0407de3c3a136495797bb838` |
| win-arm64-shared-MD-Release-lib.tar.bz2 | 7,675,513 | `3409100eb859c33ffb6922ccf274b312ba5b94621ffff09665776932a0dfb0a6` |

All five archive inventories were inspected in [hosted run 53301983707](https://github.com/ade-hq/ade/actions/runs/53301983707). The platform archives contained no notice files. The C API links sherpa-onnx's static core. The C++ API uses the C API. The CMake dependencies and the notices below apply to the runtime pack on all five targets. The table includes configured dependencies and does not claim that every platform links every listed component. [Pinned core link rules](https://github.com/k2-fsa/sherpa-onnx/blob/4d40f91e0ddedf4bc7937aee5a2ca5862785a745/sherpa-onnx/csrc/CMakeLists.txt#L375), [pinned C API and C++ API link rules](https://github.com/k2-fsa/sherpa-onnx/blob/4d40f91e0ddedf4bc7937aee5a2ca5862785a745/sherpa-onnx/c-api/CMakeLists.txt).

| Component | Licence | Input SHA-256 from the pinned sherpa-onnx build |
| --- | --- | --- |
| OpenFst v1.8.5-2026-11-21 | Apache-2.0 | `9ea090fd9b17cf4edfbc47ab49f0645d1b70eb48cd21047c1897509c379a9ef1` |
| kaldi-native-fbank v1.23.3 | Apache-2.0 | `1f14b426da8701b6e14acf6c72e7517f42710d7239dc2868e6610b8fc46ae4b0` |
| kaldi-native-io v1.23.2 | Apache-2.0 | `8c0eadd3aa2d9cafe62e82c2e3075a57bc41cac7e83f9553671413f07b070426` |
| kaldifst v1.9.2 | Apache-2.0 | `8007cfde794f6c5e287d0e5e22753c1cf3503c9b02512fbcd6dc5d75e5b41fa2` |
| kaldi-decoder v0.6.5 | Apache-2.0 | `05ff4b0350eb6e18f670d0c78903b3c5dab436e4321dffd90ef14f26ea6d7c85` |
| kaldi-hmm-gmm v1.4.0 | Apache-2.0 | `8bf0e2e13fe9f2a8d24ac6cc8ec74baba2e7d97dbe75da6b2733b0733b02d59b` |
| KissFFT [`febd4caeed32e33ad8b2e0bb5ea77542c40f18ec`](https://github.com/mborgerding/kissfft/tree/febd4caeed32e33ad8b2e0bb5ea77542c40f18ec) | BSD-3-Clause | `497103e664168ebe39580b757adbe616f6cf85a16572af581ca7bc42d0ab13fd` |
| utf8proc v2.12.0 | MIT and Unicode data terms stated in its licence | `f564011d38b2888d583d510b08e69ffa15aa117155db1b9b49ef1dfe1fa25111` |
| simple-sentencepiece v0.7 | Apache-2.0 | `1748a822060a35baa9f6609f84efc8eb54dc0e74b9ece3d82367b7119fdc75af` |
| nlohmann/json v3.12.0 | MIT | `4b92eb0c06d10683f7447ce9406cb97cd4b453be18d7279320f7b2f025c10187` |
| hclust-cpp 2026-02-25 | BSD-2-Clause | `8f14e024c709d73afb40ae69cb22de4b73dba67cbce40f2e518813da8139ab56` |

[Exact sherpa-onnx CMake inputs](https://github.com/k2-fsa/sherpa-onnx/tree/4d40f91e0ddedf4bc7937aee5a2ca5862785a745/cmake). The bundled licence text for each component names its immutable upstream source.

### ONNX Runtime and compiler runtimes

ONNX Runtime 1.28.2 uses the MIT licence. Its public source is `33ca9628233dc8f002435e868d4c2e9f82766ca1`. The pack contains that commit's full ThirdPartyNotices, as used by the linked platform builds. The publisher's build recipes are at `5cc3d2e84d9eade2562cf29a93fa3a520a75ca57`. [ONNX Runtime source and licences](https://github.com/microsoft/onnxruntime/tree/33ca9628233dc8f002435e868d4c2e9f82766ca1), [publisher recipes](https://github.com/csukuangfj/onnxruntime-libs/tree/5cc3d2e84d9eade2562cf29a93fa3a520a75ca57/.github/workflows).

| ONNX Runtime build input | SHA-256 |
| --- | --- |
| `onnxruntime-linux-x64-glibc2_17-Release-1.28.2.zip` | `c4f8994d56191d9d2c92a961b39fe790459f2c5d155f912b239506ea31359534` |
| `onnxruntime-linux-aarch64-glibc2_17-Release-1.28.2.zip` | `28083273643f40fa6477ef9d53986fe216304710c4b1c743b217a4effd016339` |
| `onnxruntime-osx-universal2-1.28.2.zip` | `b5033fb68b907fb31b80f9735f4d97270de5a1958f3234f5ffd09ee6ae0d0191` |
| `onnxruntime-win-x64-MD-Release-1.28.2.tar.bz2` | `cdb3c68e317db991f85504e0f0ce5959528fba2c240b6c22e93366e80b3d2d58` |
| `onnxruntime-win-arm64-MD-Release-1.28.2.tar.bz2` | `82b68e70358030dcbe0901d3435db3398a6e34ef46e45f071088f94104062ef1` |

| Component | Licence | Source evidence |
| --- | --- | --- |
| Eigen [`1d8b82b0740839c0de7f1242a3585e3390ff5f33`](https://github.com/eigen-mirror/eigen/tree/1d8b82b0740839c0de7f1242a3585e3390ff5f33) | MPL-2.0 | ONNX Runtime sets `EIGEN_MPL2_ONLY` in its common build flags and applies both patches below to the pinned archive. |
| Boost.MP11 1.82.0 | BSL-1.0 | ONNX Runtime pins the [MP11 release](https://github.com/boostorg/mp11/tree/0a0b5fb001ce0233ae3a6f99d849c0649e5a7361) and archive SHA-1 `9BC9E01DFFB64D9E0773B2E44D2F22C51AACE063` in its dependencies. |
| G3log | Unlicense | Named in the exact ONNX Runtime 1.28.2 ThirdPartyNotices. That entry supplies no separate G3log version or compiled-members list. |
| GCC libstdc++, libgcc and libgomp | GPL-3.0-or-later WITH GCC-exception-3.1 | The [Linux AArch64 recipe](https://github.com/csukuangfj/onnxruntime-libs/blob/5cc3d2e84d9eade2562cf29a93fa3a520a75ca57/.github/workflows/aarch64-shared-217.yaml#L130-L145) names GCC 11.4.0 and passes `-static-libstdc++ -static-libgcc`. The bundled notice includes GCC's full GPLv3 text and Runtime Library Exception 3.1. |

The archive dependency tables also identify dynamically linked system libraries, including Linux glibc, macOS libSystem and libc++, and Windows system and Microsoft C/C++ runtime DLLs. These files are provided by the host. ADE's archive pins carry the libraries listed in the hosted artifact and its own notice. LLVM and Microsoft runtime components are covered by their respective terms.

### Eigen sources as built by ONNX Runtime

The exact [ONNX Runtime deps.txt](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/cmake/deps.txt#L24) pins the Eigen archive with SHA-1 `05B19B49E6FBB91246BE711D801160528C135E34`. Its [common CMake entry](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/cmake/CMakeLists.txt#L462) includes the [flags defining EIGEN_MPL2_ONLY](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/cmake/adjust_global_compile_flags.cmake#L185-L187). The [Eigen fetch step](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/cmake/external/eigen.cmake#L7-L15) applies the two upstream patches. ADE keeps exact copies of all three upstream files.

| Kept source | Upstream source | SHA-256 |
| --- | --- | --- |
| [Eigen archive](../sources/speech/eigen-1d8b82b0740839c0de7f1242a3585e3390ff5f33.zip) | [Exact ZIP](https://github.com/eigen-mirror/eigen/archive/1d8b82b0740839c0de7f1242a3585e3390ff5f33/eigen-1d8b82b0740839c0de7f1242a3585e3390ff5f33.zip) | `6a60d76351f97132669daeeb721d6bf14b008101883ad2d687a3201c5c461eb0` |
| [s390x-build.patch](../sources/speech/s390x-build.patch) | [Exact patch](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/cmake/patches/eigen/s390x-build.patch) | `6d41f4504f665bc591336c668a1aa16ffc5e0f02fe9c2f9c46c6f5660b54c849` |
| [s390x-build-werror.patch](../sources/speech/s390x-build-werror.patch) | [Exact patch](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/cmake/patches/eigen/s390x-build-werror.patch) | `a1a7b0ca8382cb00542587b6bc725f59abd59ad5bb491825f7876ad6e344ef0b` |

### Exact upstream licence and notice files

| Kept text | Upstream source | SHA-256 |
| --- | --- | --- |
| [sherpa-onnx.txt](speech-runtime/sherpa-onnx.txt) | [Source](https://raw.githubusercontent.com/k2-fsa/sherpa-onnx/4d40f91e0ddedf4bc7937aee5a2ca5862785a745/LICENSE) | `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30` |
| [onnxruntime.txt](speech-runtime/onnxruntime.txt) | [Source](https://raw.githubusercontent.com/microsoft/onnxruntime/33ca9628233dc8f002435e868d4c2e9f82766ca1/LICENSE) | `2f07c72751aed99790b8a4869cf2311df85a860b22ded05fa22803587a48922c` |
| [onnxruntime-third-party.txt](speech-runtime/onnxruntime-third-party.txt) | [Source](https://raw.githubusercontent.com/microsoft/onnxruntime/33ca9628233dc8f002435e868d4c2e9f82766ca1/ThirdPartyNotices.txt) | `0e07b95f3a8d6230037707c5c4a2b554d12c4cb67369669ac255635528ffcee2` |
| [openfst.txt](speech-runtime/openfst.txt) | [Source](https://raw.githubusercontent.com/csukuangfj/openfst/619a3c47e0208c918aa193874bb9fb2db0c59de2/COPYING) | `4300529197035fd3452350718a0b8cee984e9412c9932d7f35fcde849fc97a4b` |
| [kaldi-native-fbank.txt](speech-runtime/kaldi-native-fbank.txt) | [Source](https://raw.githubusercontent.com/csukuangfj/kaldi-native-fbank/24133e7a70326de71c07de2bee68c28e249d53be/LICENSE) | `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30` |
| [kaldi-native-io.txt](speech-runtime/kaldi-native-io.txt) | [Source](https://raw.githubusercontent.com/csukuangfj/kaldi_native_io/af5bc7e794e3d238ccfce4946511fc88bed56dc2/LICENSE) | `a682d6efd1ee5dee08a8e405c233c2c198ea70ae0718129daa83ab58cfe31c5d` |
| [kaldifst.txt](speech-runtime/kaldifst.txt) | [Source](https://raw.githubusercontent.com/k2-fsa/kaldifst/d9e9e9b9af671ac0010c8fd6068f53641dbf57b6/LICENSE) | `a682d6efd1ee5dee08a8e405c233c2c198ea70ae0718129daa83ab58cfe31c5d` |
| [kaldi-decoder.txt](speech-runtime/kaldi-decoder.txt) | [Source](https://raw.githubusercontent.com/k2-fsa/kaldi-decoder/46383a7c3ec8eccd20b0946dd0828416d4d8ee3f/LICENSE) | `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30` |
| [kaldi-hmm-gmm.txt](speech-runtime/kaldi-hmm-gmm.txt) | [Source](https://raw.githubusercontent.com/csukuangfj/kaldi-hmm-gmm/e554201b055e3ca0d51d5bdad0c2c1e555046852/LICENSE) | `a682d6efd1ee5dee08a8e405c233c2c198ea70ae0718129daa83ab58cfe31c5d` |
| [kissfft-copying.txt](speech-runtime/kissfft-copying.txt) | [Source](https://raw.githubusercontent.com/mborgerding/kissfft/febd4caeed32e33ad8b2e0bb5ea77542c40f18ec/COPYING) | `a2840585f8411be8e6826a31ef15ae65c950bd74a2437a73b013398a934ad0c6` |
| [kissfft-bsd-3-clause.txt](speech-runtime/kissfft-bsd-3-clause.txt) | [Source](https://raw.githubusercontent.com/mborgerding/kissfft/febd4caeed32e33ad8b2e0bb5ea77542c40f18ec/LICENSES/BSD-3-Clause) | `4d6bcab46f27d6d0c878e8305d4bdcfe040d52bf6656b9771f04c9fb9902c0ed` |
| [utf8proc.txt](speech-runtime/utf8proc.txt) | [Source](https://raw.githubusercontent.com/JuliaStrings/utf8proc/79cdd5ab40c79afa559f689ffc13b76812dee1ac/LICENSE.md) | `3b510150d34f248a221bb88e1d811238d6c6c18b51231822c42974c39bb07256` |
| [simple-sentencepiece.txt](speech-runtime/simple-sentencepiece.txt) | [Source](https://raw.githubusercontent.com/pkufool/simple-sentencepiece/62dd423df1d51da5ea06f1c3a046fc04f01b4f39/LICENSE) | `c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4` |
| [nlohmann-json.txt](speech-runtime/nlohmann-json.txt) | [Source](https://raw.githubusercontent.com/nlohmann/json/55f93686c01528224f448c19128836e7df245f72/LICENSE.MIT) | `46a65cffd1ea955132d95a8dd921640714a8d6b537d2e4e482d31145ae95b603` |
| [hclust-cpp.txt](speech-runtime/hclust-cpp.txt) | [Source](https://raw.githubusercontent.com/csukuangfj/hclust-cpp/db76039198979ce8d03632ab6ef14fe6accb127c/LICENSE) | `e361d842da1d290351860ad6dcce2673a1e42e4f873a3ae1ff4eb92c6adaa882` |
| [boost-mp11.txt](speech-runtime/boost-mp11.txt) | [Source](https://raw.githubusercontent.com/boostorg/boost/b6928ae5c92e21a04bbe17a558e6e066dbe632f6/LICENSE_1_0.txt) | `c9bff75738922193e67fa726fa225535870d2aa1059f91452c411736284ad566` |
| [gcc-gpl-v3.txt](speech-runtime/gcc-gpl-v3.txt) | [Source](https://raw.githubusercontent.com/gcc-mirror/gcc/ff4bf326d03e750a8d4905ea49425fe7d15a04b8/COPYING3) | `8ceb4b9ee5adedde47b31e975c1d90c73ad27b6b165a1dcd80c7c545eb65b903` |
| [gcc-runtime-exception.txt](speech-runtime/gcc-runtime-exception.txt) | [Source](https://raw.githubusercontent.com/gcc-mirror/gcc/ff4bf326d03e750a8d4905ea49425fe7d15a04b8/COPYING.RUNTIME) | `9d6b43ce4d8de0c878bf16b54d8e7a10d9bd42b75178153e3af6a815bdc90f74` |
