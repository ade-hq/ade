# Model picker in Replace agent

Each sheet stacks six windows at the named width. Desktop windows show the left rail and the project list. Account names, dates, models and prices are sample data.

| Window width | Russian | English |
| --- | --- | --- |
| 390 px | [390](ru-390.svg) | [390](en-390.svg) |
| 1024 px | [1024](ru-1024.svg) | [1024](en-1024.svg) |
| 1200 px | [1200](ru-1200.svg) | [1200](en-1200.svg) |
| 1440 px | [1440](ru-1440.svg) | [1440](en-1440.svg) |

The Replace agent popover is anchored to the role action as proposed in ADE-289. The shell and the role header stay behind it. Model opens directly below its field at the same width. The footer stays outside the scrolling rows. Each field label has its own gap from the field above it.

From top to bottom, the sheets show the following states.

1. Current subscription list with relative price hints. The newest row has no S4 match, so it shows only its name.
2. Stale list refreshing automatically after opening. The footer reads “Refreshing…” / «Обновляем…» while the saved rows remain selectable.
3. Offline refresh with saved rows and an offline warning in the footer.
4. API-key account with dollar rates per output token.
5. Claude subscription with a dated adehq list while native discovery is pending. Its footer shows the publication date and has no refresh action.
6. Closed Model field with the same timestamp and refresh action directly below it.

On first use with no list, show “Model list unavailable” / «Список моделей недоступен» and leave Default and Other model available. See [core IPC 14.3](../../contracts/core-ipc.md#143-account-model-lists-ade-290-draft).

To redraw these SVGs without a browser, run `node docs/mockups/ade-290/draw.mjs` from the repository root.
