# ADE-229 News module proposal

## Where it lives

News is an app-wide module, off on fresh and upgraded installs. Enable it under Settings → News. The News entry then appears in the left rail, its drawer, and the command palette. A count on News reflects unread items matching the saved topics and sources. An enabled user can open a small News row in the global Overview, below the work that needs their attention. The row shows the unread count and opens the feed. Project Overview keeps its project-specific content.

The News page shows the newest publication first, with the original source and publication date visible on each item. It has All and Unread views, topic and source filters, and a settings shortcut. Opening a story marks it read, and the detail view can mark it unread. The list also offers Mark all as read for the current filter. The unread count comes from the enabled subscriptions regardless of the current temporary filter. An edit or a translated version keeps the same read state. Empty states tell the user whether the feed is empty, their filters match nothing, or all matching stories are read. When offline, the page shows saved stories and the last successful check. Without a cache, it offers Retry when the connection returns.

| Preview | State shown |
| --- | --- |
| [390 px](mockups/ade-229/news-390.png) | Phone feed with unread view and filters within thumb reach |
| [1024 px](mockups/ade-229/news-1024.png) | Feed with the existing navigation drawer open |
| [1024 px, drawer closed](mockups/ade-229/news-1024-closed.png) | Full feed at tablet width |
| [1200 px](mockups/ade-229/news-1200.png) | Feed at the first width with persistent rail |
| [1440 px](mockups/ade-229/news-1440.png) | Feed with rail open |
| [Settings](mockups/ade-229/news-settings-390.png) | Module off before the first enable |
| [Global Overview](mockups/ade-229/news-overview-1440.png) | News row beneath Waiting for you |

These are rasterized design mockups with sample content. News and global Overview use the app shell without the Projects column. The 1024 px mockup opens the drawer because the persistent rail starts at 1200 px in the current shell. Text wraps at word boundaries. The implementation card calls for hosted CI captures in English and Russian in the built shell and phone view, including long titles, two-digit unread counts, drawer open below 1200 px, and the compact and offline states. The four widths are 390, 1024, 1200 and 1440 px. [Shell breakpoints](../ui/src/styles.css) · [Section registry](../ui/src/shell/section-list.ts) · [Product Overview and navigation](product.md)

## Delivery and trust

Serve a complete versioned JSON snapshot at a fixed public HTTPS URL on the adehq website. Proposed path `https://adehq.ai/news/v1/feed.json`. Use the existing site's static publishing path if it supports an atomic artifact replacement, reliable revalidation and cache invalidation. Confirm those capabilities in staging. A static host under adehq control is the fallback. Clients need no publishing account, feed credentials, or connection to the private collector. The site root answered HTTP 200 and the proposed feed path returned 404 during research.

ADE's host core owns the fetch, validated snapshot, read state, and app-wide preferences. Reuse the existing Rust HTTP stack and publish the core state through a versioned IPC feature to the shared Solid UI. Paired phones read from the host through the established connection. The owner can change subscriptions and notification settings. Phone read-state writes follow the existing per-session grants. Independent ADE hosts keep independent settings and read state. An older core without the feature leaves News unavailable.

On enable and first open, fetch if a check is due. While ADE is active, check roughly every six hours with jitter. Use one in-flight request per host, with a cooldown for repeated manual refreshes and bounded backoff on failure. A timeout, disconnected host, unsupported schema, or invalid response leaves the last good snapshot available. Show the refresh result separately from the age of the last successful check. A conditional GET sends the public snapshot's shared ETag as `If-None-Match`. A 304 confirms the existing content and advances the successful-check timestamp. Ship an initial cap of 100 current items and 512 KiB decoded, then tune against sample bilingual snapshots in staging. [RFC 9110 conditional requests](https://www.rfc-editor.org/rfc/rfc9110.html#name-if-none-match) · [RFC 9111 cache validation](https://www.rfc-editor.org/rfc/rfc9111.html#name-validation)

Keep the URL, request headers and payload independent of a person's setup. Send an ordinary GET with a generic client identifier if needed and the shared cache validator when available. Send no cookies, credentials, ADE build version, install identifier, account, project, locale, filters, read state, or analytics. The CDN still receives normal connection metadata such as the host's IP and request time. The publishing card verifies CDN request logging and retention before launch. ADE loads no remote images, tracking pixels, or previews. A user-initiated source link opens in the system browser, where that source receives ordinary browser traffic.

Use standard HTTPS without a detached signature for v1. The conventional threats are wire tampering, an accidental publication or stale CDN copy, and a misleading external link. Use a fixed first-party HTTPS endpoint with redirects disabled, reviewed versioned output, plain-text rendering, click-only HTTPS links with a visible source domain, and prompt cache invalidation after withdrawal. A signature made in the same publishing job would still authenticate an approved bad edit or a compromised job. Revisit separately controlled signing if a mirror or intermediary becomes untrusted, or if feed content gains the ability to trigger privileged ADE actions. [RFC 9421, where message signatures add protection](https://www.rfc-editor.org/rfc/rfc9421.html#section-1)

## Snapshot and item format

Use a small dedicated JSON contract. JSON Feed 1.1 supplies useful patterns for stable IDs, dates, tags and text. ADE needs paired translations, source attribution distinct from the story's origin, and explicit withdrawals in the same snapshot. A reader-facing JSON Feed export can be generated later if there is demand. [JSON Feed 1.1](https://www.jsonfeed.org/version/1.1/)

| Field | Proposed meaning |
| --- | --- |
| `schemaVersion`, `revision`, `generatedAt` | Format version, increasing publication revision, UTC timestamp |
| `items[].id`, `revision` | Stable public ID and increasing per-story edit revision |
| `publishedAt`, `updatedAt`, optional `expiresAt` | RFC 3339 UTC times. Use expiry for time-limited claims. An edit leaves the original publication date in place. |
| `kind`, `topicIds` | `team` or `collector`; stable topic IDs such as `models`, `client-releases`, `ade-updates`, `tips` |
| `source` | Public publisher ID, name and canonical HTTPS URL, for source filters and attribution. A team item can also link to an external primary source. |
| `content.en`, `content.ru` | Approved title, plain-text body and labelled HTTPS links per language. Pick the app language and fall back to English if a translation was deferred. |
| `withdrawn[]` | Stable ID, withdrawal time and removal revision. No withdrawn body in the public snapshot. |

Use EN and RU for launch content. For a time-sensitive item the editor can approve an EN-first publication explicitly and add the reviewed Russian version as an edit. Render tags and dates in the UI language. Unknown optional fields permit additive evolution. Incompatible envelopes, ambiguous IDs or partially invalid snapshots fail as a unit and leave the last good snapshot intact. Store the accepted revision with the snapshot. A rollback of content is a higher revision and carries current withdrawals forward. Expired items disappear locally even offline.

On 200, validate and replace the visible set atomically, so aged-out or withdrawn items disappear when the new snapshot arrives. A withdrawal also clears an open story, badge contribution, and pending local notification for that ID. Keep withdrawal markers through at least the snapshot's retention period. Proposed retention is 90 days, subject to the latest-100 cap. A cache older than seven days remains readable with a visible last-sync date. An offline client learns of a withdrawal at its next successful refresh. Origin rollback alone cannot retract copies already opened or sent to a device's notification center.

## Editorial ownership

| Step | Team item | Collector item |
| --- | --- | --- |
| Draft | PM or delegated editor writes the item and attaches primary evidence for factual claims. | Keep the daily harness watch private. Start with a manual shortlist from its existing triage or radar output. A draft agent may suggest EN/RU text from public evidence with publishing tools unavailable. |
| Review | A human editor other than the writer checks usefulness, wording, translations, source and expiry. Proposed approval owner is the PM or a named delegate. | Same human gate. Check usefulness to ADE users, deduplicate by canonical link or upstream event, and verify model/version, regional or plan limits and claimed expiry against a primary source. Ignore private-only discoveries until a public primary source is available. |
| Publish | The authorized release maintainer merges the exact approved revision in a private editorial repository. Reviewed automation builds the public snapshot from a field allowlist and updates the static host. | Same review record and publisher. `act`, `watch` and radar decisions are editorial inputs. |
| Correct or withdraw | Amend the same ID and review the edited revision. For an urgent takedown, a publisher can withdraw immediately, record the reason privately, replace the snapshot and invalidate CDN cache. | Same path. An expired item stops showing at its reviewed expiry even when the editor is unavailable. |

Start with private Markdown or structured records reviewed by PR. Keep an audit of draft, approval, publication, corrected revision and withdrawal, including the accountable roles and revision reviewed. The generator emits approved public fields only and rejects malformed links, duplicates, missing required review metadata, and invalid dates before deployment. The public projection drops collector inputs, internal evidence, queue data and private source IDs. Candidate text stays data throughout review. Collectors and draft agents receive no publish permission. Start with a manually curated shortlist so publishing can launch even if the collector's output changes or the collector misses a run. The private collector boundary is recorded in section 3 of the ADE-225 plan.

Suggested remit for the pilot is useful releases, model availability, and tested tips, with factual language and publication when useful. No quota. If public voice or publishing authority needs the owner's decision, the PM can submit a single card naming who can approve and publish in the adehq voice, the editorial remit, and whether any scheduled digest is desired. The transport, cache, and choice of editorial tools stay with development.

## User controls

| Control | Default and behavior |
| --- | --- |
| News module | Off. Off cancels refreshes and pending news alerts, hides the page, badge and Overview row, and sends zero feed requests. Keep local preferences and read state for re-enable. |
| Topics and sources | All supported topics and both origins at enable. Allow multiple topics, Team or Collector, and individual publishers observed in the feed. An explicit empty selection pauses matching stories. Show removable choices and a Reset filters action. |
| Read state | New stories start unread. Retain it locally by stable ID across app restarts and content revisions. Keep the stored set bounded alongside retained snapshots. |
| Notifications | Off independently. Opt in to an occasional local desktop summary for newly published matching unread stories. Seed the baseline on first enable and on notification re-enable, suppress backfill and edits, and emit at most one summary per day on the owner host. Keep the in-app unread count available with desktop alerts off. |
| Offline | After a successful fetch, local read/write actions still work on cached stories. Reconnect to the host to use News from a paired phone. Keep agent waiting and limit notifications independent of News. |

Reuse ADE's local desktop notification transport where supported. The rollout card covers OS permission denied and platforms without a working local transport. Web push, email and Telegram would require different permission and privacy decisions. [Existing notification contract](contracts/core-ipc.md#49-agent-notifications-sessionschemajson)

## Work cards around ADE-225

ADE-225 wave 1 puts the migration contracts and display captures first. Wave 2 finishes the display fixes and migration implementations. Wave 3 carries the remaining ports and lower-priority display work. News is independent of the Orca move and shares the navigation shell with the display pass. Wave slots below are a proposal from the ADE-225 plan, whose windows are Dec 16–18, Dec 18–21 and Dec 20–24. They are sequencing windows, not delivery promises.

| Order | Card to file | Fits around | Acceptance |
| --- | --- | --- | --- |
| 1 | News contract and editorial pilot | After wave 1 planning. Can proceed alongside wave 2 as documentation and sample content. | Agree the v1 fields, IPC and host ownership, off defaults, publisher and approval rules, and two bilingual sample items. Resolve host availability with development. |
| 2 | Editorial workflow and static snapshot | After 1. Can run parallel to 3 after wave 2 priorities have a lane. | Demonstrate team and collector drafts through approval, publish, correct and withdraw in staging. Verify unauthenticated GET, ETag/304, atomic replacement and withdrawal propagation. Confirm request log handling. No private data in the served artifact. |
| 3 | Optional News module, shell and local controls | After 1 and the ADE-227 display fixes, at the tail of wave 3 or the following slot. | Through the installed desktop and paired phone, prove off means zero requests, cache survives restart and offline, both sources display, edits keep read state, withdrawals clear the view, and the Overview and rail counts agree. Capture both languages at the four widths in hosted CI. Name the protected test paths in this implementation task before changing them. |
| 4 | Desktop notifications and opt-in pilot | After 2 and 3, outside the migration-critical lane. | Explicit local opt-in, first-fetch suppression, one summary per day, dedupe across restarts, and toggle-off and withdrawal behavior. Run a private editorial and application pilot before proposing a public launch. |
| Conditional | Public publishing mandate | Before a public pilot only if the PM needs owner approval for who speaks publicly, tone or a fixed cadence. | Record the business decision in one card. |

The first useful slice is card 2 plus card 3 with notifications off. An unpublished staging feed can prove the chain before the team publishes anything publicly. Hosting, editorial staffing and the installed app’s accessibility and visual behavior remain implementation acceptance items.
