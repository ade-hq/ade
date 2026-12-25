# Strata v0.2.42

ADE's packaging profiles fetch the original Control archives from the v0.2.42 release and the Inkling 0.1.83 archives, which the v0.2.42 feed still names, from the v0.2.33 release. The archives run in their own process tree. ADE preserves the notices and ships neither the archives nor the weights. [Tagged MIT licence](https://github.com/Niko1221/Strata/blob/v0.2.42/LICENSE), [release and checksums](https://github.com/Niko1221/Strata/releases/tag/v0.2.42), [engine release and checksums](https://github.com/Niko1221/Strata/releases/tag/v0.2.33), [upstream package licences](https://github.com/Niko1221/Strata/tree/v0.2.42/tools/packaging/notices).

| Component | Licence and distribution terms |
| --- | --- |
| Strata Control, Inkling engine | MIT. Retain copyright and licence notices. |
| CPython 3.12.15 | PSF-2.0. The standalone Python distribution also carries its dependency notices. Retain them with the distribution. |
| AMD HIP and ROCm userspace | HIP, kpack, rocprofiler-register and ROCm math libraries use MIT. ROCR uses the University of Illinois/NCSA licence. COMGR and LLVM use Apache-2.0 with LLVM exception. The upstream sysdeps notice covers zlib (Zlib), bzip2 (BSD-style), Zstandard (BSD-3-Clause option), liblzma (0BSD), elfutils (LGPL-3.0-or-later option), libnuma (LGPL-2.1) and libdrm (MIT). Retain the LGPL notices and satisfy source and replacement requirements for any redistribution. |
| Engine static dependencies | Zstandard BSD-3-Clause and stb public domain/MIT. |
| GNU runtime libraries | GPL-3.0-or-later with GCC Runtime Library Exception 3.1. Retain the notices and comply with the terms for the libraries when redistributing them with the separate upstream programs. |
| Microsoft Visual C++ runtime DLLs | Microsoft Visual Studio distributable-code terms. Upstream supplies the DLLs unmodified where needed. Redistribution rights depend on the corresponding Visual Studio terms and REDIST list. |
| Apple Metal, AMD host graphics driver | Host platform prerequisites. ADE fetches no host drivers. |

The tagged Control wheel locks pin the following packages. The archive notices and the upstream components' licence files govern the copy installed by ADE. [Linux lock](https://github.com/Niko1221/Strata/blob/v0.2.42/tools/packaging/locks/runtime-linux-x86_64-cp312.txt), [macOS lock](https://github.com/Niko1221/Strata/blob/v0.2.42/tools/packaging/locks/runtime-darwin-arm64-cp312.txt), [Windows lock](https://github.com/Niko1221/Strata/blob/v0.2.42/tools/packaging/locks/runtime-windows-x86_64-cp312.txt).

| Licence | Python wheels |
| --- | --- |
| MIT | charset-normalizer, linkify-it-py, markdown-it-py, mdit-py-plugins, mdurl, platformdirs, PyYAML, rich, textual, truststore, urllib3 |
| BSD-3-Clause | colorama (Windows), idna, Jinja2, MarkupSafe, psutil, zstandard |
| BSD-2-Clause | Pygments |
| Apache-2.0 | requests |
| Apache-2.0 and CNRI-Python | regex |
| BSD-3-Clause, 0BSD, MIT, Zlib and CC0-1.0 | numpy |
| MIT-CMU | Pillow |
| MPL-2.0 | certifi |
| MPL-2.0 and MIT | tqdm |
| PSF-2.0 | typing-extensions |

The separately pinned Inkling-2-Mini SQ-15 model and associated files use Apache-2.0. [Model card at the pinned revision](https://huggingface.co/strata-engine/Inkling-2-Mini-Strata/tree/5623ceb47d7a01db827460ce1c23e7818a75661b).
