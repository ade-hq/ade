# Local speech for finished replies

Cut A adds manual playback for English and Russian with one Supertonic 3 M1 pack. The desktop and paired phone both play audio made by the host. Later cuts cover Russian Vosk 3, automatic playback and an OpenAI-compatible endpoint.

## Reply evidence

Dialogue already reads a verified vendor session, ordered by byte offset and item index. Speech adds a reply reference only when the adapter can associate a successful turn with the exact root assistant text. The reference belongs to the terminal ID, session, generation and transcript position. The core resolves it again on Listen. A closed terminal, replaced or unverified binding, invalid reference, or changed transcript denies a new playback. Reasoning, tool calls, errors, aborted turns and subagent output have no reply reference. A block clipped by the Dialogue display can still play the full verified reply within the speech bounds.

| Client | Evidence required |
| --- | --- |
| Codex | A root `task_started` / `task_complete` pair with the same turn ID, no intervening failure or abort, and a unique final assistant message whose text equals `last_agent_message`. The rollout belongs to the verified thread. A missing completion, ambiguous match or completion following a tool without a final message yields no reference. |
| Managed Claude | A successful stream-JSON result accepted for the bound session and submitted user UUID. The sole terminal `end_turn` message in that user's root transcript chain supplies the prose. The existing queue provides the UUID and completion state. |
| Interactive Claude | The Stop hook supplies the session, transcript path and last assistant text. The core binds the transcript through the confirmed launch or clear transition. The transcript may lag the hook, and another Stop hook can continue the turn after ADE receives Stop. There is no confirmed terminal reply reference on this path. Prove the continuation boundary and exact transcript association before enabling it, ahead of Vosk. |

The interactive trace at the base starts with `agents/claude/launch.rs` (installs Stop), `agents.rs` (`hook_main`, `hook_output` and `Service::adapter_report`), `pty/mod.rs` (`adapter_report` and `take_report`), `agents/claude.rs` (`report_after_profile_check` and `hook`), and `agents/claude/usage.rs` (`Generation::transcript`). ADE suppresses a Stop when its own context response continues the turn. A different hook's outcome is outside that decision. A truncated Stop can still end ADE's state machine. The dialogue decoder in `dialogue/claude.rs` emits assistant text and tool blocks from individual rows and has no Stop-to-row association. [Claude Code Stop input and continuation](https://code.claude.com/docs/en/hooks#stop).

## Settings and install

Settings shows separate Russian and English rows with the same model in Cut A. Each row shows the publisher voice preview, total download size, model terms and the pack's state. Both rows become available from the same verified cache. Preview uses fixed synthetic vendor speech and needs no model. The owner accepts the pinned terms, downloads, cancels and deletes on the desktop. A phone may see the model state and play replies within its existing terminal grant.

Only the core fetches voice or engine assets. The Supertonic 3 INT8 archive is [publisher asset 418881054](https://api.github.com/repos/k2-fsa/sherpa-onnx/releases/assets/418881054), 128,774,318 bytes, SHA-256 `82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427`. M1 is speaker 5. Show the [pinned BigScience Open RAIL-M terms and restrictions](https://huggingface.co/supertone-oss-archive/supertonic-3/blob/aafc6e32416a594460b32413efc49d7fe4ce6d46/LICENSE) at download and retain required notices. A pack is usable only after exact size and full checksum verification and atomic publication. Retry can resume verified-pin staging bytes after an interrupted transfer. Cancel leaves no active pack from that attempt. A delete retires an installed pack and stops jobs using it. Nothing downloads at launch.

The runtime release is sherpa-onnx 2.0.4. The pinned CPU archive for the host is included in the displayed size. Hosted qualification checks the binary, linked libraries and notices. The model and engine stay out of the installer.

## Job and transport

`contracts/core-ipc/speech.schema.json` defines the IPC additions under the negotiated `speech` feature. The core uses the Dialogue terminal lookup and existing authenticated desktop, LAN WebSocket and paired relay connections. Settings mutations require the owner. A request carries a reply reference or a fixed voice preview ID.

The core normalizes and bounds reply text before dispatch. It skips code and links, routes each sentence by language, and expands numbers, percentages, times, versions, file names and Latin words in Russian speech. If a required language has no installed selection, return its missing pack and download size before playing. The player sets speed locally and releases its audio buffers on Stop or view cleanup.

The core starts a CPU-only helper under the process supervisor. The helper entry point contains no download client or account handling. Its environment starts empty and Linux adds the pinned runtime library directory. The arguments name the helper and runtime library and its working directory is the verified model folder. The helper accepts one prepared sentence through standard input, gives back bounded PCM WAV through standard output, and exits at EOF or when the job ends. Stop kills an in-flight request. Stderr is discarded. Reply text and audio live in memory and are excluded from ADE's logs, event journal, operation receipts and persistent files.

`speech.speak` returns a connection-owned job and stream. Each `speech.next` pulls one complete sentence. A `speech.job` streaming event announces its byte count and then existing output frames carry the contiguous bytes on that stream. Job state is live only. The client begins playing the sentence and requests one ahead. Starting another reply replaces the window's current player. Stop, a terminal generation change, device revoke and disconnection cut pending playback. Completed replies may be played again with an explicit click.

## Proof before enablement

Use completed and failed turn fixtures with identical progress and final text, mixed tool and assistant output, child output, and an appended completion arriving after the initial page. Verify a stale or foreign reply and a revoked paired connection receive no audio. Use a unique synthetic privacy sentinel and scan the core data and log directories after playback and restart, outside the original vendor transcript. Check the helper's environment and arguments, cancelled and interrupted download recovery, non-silent bounded WAV, Stop, idle exit and phone playback. Retain three synthetic WAVs from the pinned helper and Settings and Dialogue frames in both locales at 390, 800×600, 1024, 1200 and 1440 widths, including the states after a press.
