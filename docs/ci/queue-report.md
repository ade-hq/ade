# Hosted gate queues on 20 December 2026

Across 11 full pushes, the median result took **38 min 34 s**. The first job started in 3–4 s and the longest individual queue wait was 8 s. Six runs passed and five failed. This sample after ADE-298 shows little time spent waiting for runners. It cannot establish how much the earlier changes saved.

```sh
node scripts/ci/queue-report.mjs --full --from 2026-12-20T00:00:00Z --to 2026-12-20T23:59:59Z
```

Use Node and an authenticated GitHub CLI with read access to Actions. The default covers all gate.yml events over the last seven days. The bounds are inclusive UTC seconds and `--full` selects pushes to `full/` branches. Narrow the window if the run search reaches 1,000 results.

## Where the time went

The final attempts contained 180 non-skipped jobs with **166 valid waits and 180 valid runtimes**. In [run 50663841990](https://github.com/ade-hq/ade/actions/runs/50663841990), GitHub carried 14 jobs into the partial rerun with new creation times after their original starts. Their runtimes count once. Their negative waits are excluded.

Mean runtime was 35 min 11 s on macOS, 17 min 51 s on Windows and 14 min 48 s for the Linux phone job. These run in parallel. In [run 50680234930](https://github.com/ade-hq/ade/actions/runs/50680234930), 1 s elapsed before GitHub created the planning job. Planning waited 3 s and ran for 175 s, macOS waited 4 s and ran for 2,118 s, then gate waited 3 s and ran for 10 s. The 2,314 s total comprises 1 s before job creation, 10 s in queues and 2,303 s of execution on this path.

| Three longest waits (ties in API order) | Run | Wait | Runtime |
| --- | ---: | ---: | ---: |
| Chromium shard 2/3 | 50564173923 | 8 s | 288 s |
| macOS check and unit tests | 50680234930 | 4 s | 2,118 s |
| Plan and quick checks | 50680150226 | 4 s | 205 s |

GitHub run creation approximates push time and the completed run's last update approximates result time. This includes retries and excludes delays before run creation. First start uses the earliest assigned runner start across all attempts. Job counts, means, failure shares and ranked waits use only the final attempt (latest for active runs), so a retry can replace an earlier failure. Wait measures job creation to start, runtime measures start to completion. Skips are excluded. Missing runner assignments and unfinished intervals supply no timing for those intervals.

## Proposals

- Compare cold and warm Rust build caches on macOS with the same checks. A 10% runtime reduction would save about 211 s when macOS finishes last with that much margin.
- Profile repeated setup in the Linux planning job. Cutting its mean 200.5 s by 10% would save about 20 s before parallel jobs can start. Even eliminating all three waits on the example path would save at most 10 s (0.43%).

These are estimates. Linux, Windows and macOS keep the same jobs and scheduling. The existing hosted Vitest suite exercises the report with a subset of job fields recorded from runs 50680234930 and 50663841990, without API access.
