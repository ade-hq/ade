# Third-party software

GPL and AGPL programs are used only as separate programs started by ADE. They ship with their licences, notices, and a link to their source code. Libraries embedded in ADE must use permissive licences.

## Planned pack

| Component | Licence | Planned use |
| --- | --- | --- |
| Basic Memory | AGPL-3.0 | Separate program, installed on first enablement |
| Rulesync | MIT | Embedded or separate |
| Piper | GPL-3.0 | Separate program, downloaded on first voice enablement |
| sherpa-onnx | Apache-2.0 | Embedded |
| Supertonic | Its own model licence | Downloaded on first enablement; use limits are shown |

## Embedded

| Component | Licence | Use |
| --- | --- | --- |
| SQLite | Public domain | The core's store, built into `ade-core` from the source that `libsqlite3-sys` bundles |
