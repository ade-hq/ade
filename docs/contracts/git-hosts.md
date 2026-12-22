# Git hosts in the core

ADE-210 Stage A introduces the Git host registry inside the core. A host
adapter handles provider operations. Local Git continues to handle clone,
checkout, branch and worktree operations through the Git service. The core
still verifies task hand-in and merge against Git and the configured task
policy. The runtime has no provider-side repository creation, PR or issue
calls. Those operations have capability entries for later stages.

## Binding and dispatch

A project binding carries the following fields.

| Field | Meaning |
| --- | --- |
| Adapter kind | The key used to dispatch to a registered adapter. |
| Instance base | The provider instance's canonical base URL. GitHub uses `https://github.com`. |
| Remote | The local remote name. Stage A reads the fetch URL of `origin` from the verified checkout. |
| Provider repository ID | An opaque provider-scoped key. GitHub uses the existing `owner/repo` locator in Stage A. |
| Account reference | An optional opaque core account reference. The GitHub binding leaves it absent and uses the existing non-interactive GitHub CLI connection. |
| Web URL | The canonical credential-free repository URL. |

The registry asks its adapters to recognize the remote locally, then selects
the adapter by the resulting binding kind for each operation. Every request
uses that binding's repository and instance. A missing or unrecognized
remote yields an unsupported host operation. Stage A derives the binding at
read time and adds no project rows, migration, settings, or IPC fields. Raw
Git remote URLs may contain credentials and are used only for recognition.
Bindings and errors carry no credential values.

## Adapter and capabilities

`HostAdapter` recognizes a remote, reports its capabilities for a binding,
opens a `HostSession` for provider reads, and constructs canonical web
links offline. A session can read branch CI runs, list jobs by opaque run ID,
and read exact-commit evidence. The registry checks capabilities before
dispatch. The overview uses one session and reads jobs only for its first
run, as before. Job failures leave the run summary available. The overview
and the exact-commit reader continue to share read spacing.

| Trait method | Input | Result |
| --- | --- | --- |
| `HostAdapter::kind` | Adapter | `HostKind` |
| `HostAdapter::bind` | Remote name, Git URL | Optional `ProjectBinding` |
| `HostAdapter::capability` | Binding, `Operation` | `Capability` |
| `HostAdapter::connect` | Core platform, binding | `HostSession` or `HostError` |
| `HostAdapter::run_web_link` | Binding, opaque run ID | Canonical web URL or `HostError` |
| `HostSession::list_runs` | Binding, branch | Run summaries with opaque run and workflow IDs and creation times, or `HostError` |
| `HostSession::list_jobs` | Binding, opaque run ID | Job summaries or `HostError` |
| `HostSession::read_commit_checks` | Binding, `CommitChecks` | Exact-commit evidence or `HostError` |

| Operation | GitHub Stage A |
| --- | --- |
| List CI runs and list CI jobs | Supported individually. Overview uses its existing branch order, filters, and per-branch limit. |
| Read exact-commit checks | Supported. Accepts the project ID, exact SHA, task CI policy, observation time and eligible cached evidence. The current receipt and workflow-attempt formats are preserved. |
| Web link | Supported for the repository and GitHub Actions runs. Receipts use a canonical link from the binding and run ID. |
| Create repository, list/create/merge changes, list/create issues | Unsupported. Generic project creation, external human merges and local ADE tasks keep their existing paths. |

Each operation independently reports `Supported`, `Unsupported` or
`Disabled`. Capability describes adapter support or feature configuration.
A supported operation may still require a connection or additional
permission. An adapter must never substitute a different account or
provider after a failed dispatch.

## Errors and compatibility

Host operations use typed errors for unsupported, disabled, connection
required, insufficient permission, rate limited, stale, and provider
unavailable. These distinguish an absent operation, an operation switched
off, missing authentication, an authenticated denial, a known provider
limit, evidence tied to an outdated checkout, and transport or response
failure. The legacy GitHub CLI transport reports failed API reads as
provider unavailable where it lacks a reliable structured reason.

The core translates errors at the existing boundaries. The overview keeps
its existing `not_github`, `connect_github`, and `unavailable` results.
Missing fresh exact-commit evidence stays unavailable and cannot satisfy a
required task check. Overview runs never substitute for exact-commit
evidence. Task policy and historical GitHub receipts retain their current
rules. Existing clients use the same IPC and event schemas.

The Stage A regression check uses a fake second adapter to verify dispatch
by binding and a typed rejection for an unsupported operation. Existing
GitHub fixture assertions continue to cover the same provider responses.
