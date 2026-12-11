# Notice: Rulesync 46.0.0 and its dependencies

- Component: Rulesync 46.0.0, the npm package `rulesync`, source https://github.com/dyoshikawa/rulesync/tree/v46.0.0.
- Licence: MIT. Holder: dyoshikawa.

```
MIT License

Copyright (c) 2024 dyoshikawa

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

- Dependencies: the production closure of 164 packages (`third-party/rulesync-closure.tsv`). Their licences are MIT, ISC, BSD-2-Clause, BSD-3-Clause, Apache-2.0, Python-2.0 and PSF-2.0. None is copyleft. Each package folder that ADE installs keeps its own licence file.
- `argparse` appears twice: 2.0.1 (Python-2.0, through `js-yaml` 4.3.2) and 3.0.4 (PSF-2.0, through `js-yaml` 5.5.0). Both allow redistribution when the PSF licence agreement and the notice "Copyright (c) 2001 ... 2019 Python Software Foundation; All Rights Reserved" stay with the package; each installed `argparse` folder keeps its `LICENSE` file with both.
- How ADE uses it: ADE does not host or ship Rulesync. The core downloads each package from the npm registry on the owner's machine, checks every tarball against the registry integrity pinned in the source and the installed folder against a pinned digest, and writes the packages with its own reader, so no install script runs. Node runs Rulesync as a separate process in a scratch folder. ADE does not change Rulesync.
