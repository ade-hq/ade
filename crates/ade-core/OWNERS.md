# Core crate ownership

Card names follow [core IPC §9.1](../../docs/contracts/core-ipc.md#91-s1-cards-and-the-sections-they-implement).

| Path | Owning card |
| --- | --- |
| `src/main.rs`, `src/supervisor/`, `src/ipc/`, `src/events/` | Core service and supervisor |
| `src/pty/` | PTY manager with replay |
| `src/store/` | SQLite store |
| `src/git/` | Git and worktrees |
| `src/projects/` | Projects registry |
| `tests/conformance.rs` | e2e harness (wire conformance, seeded by ADE-10b) |
| `tests/health.rs` | Contract and repository skeleton, gate and CI, `cfg` guard |

ADE-10b owns the shared surfaces `src/lib.rs`, `Cargo.toml`, and `src/wire/`.
Later cards request changes to those surfaces through the development lead.
