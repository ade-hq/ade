# Model picker in Replace agent

Each sheet stacks three windows at the named width. From top to bottom they show a current list, a stale list awaiting refresh, and the saved list after an offline refresh. Desktop windows show the left rail and the project list. All account names, times, models and prices are sample data.

| Window width | Russian | English |
| --- | --- | --- |
| 390 px | [390](ru-390.svg) | [390](en-390.svg) |
| 1024 px | [1024](ru-1024.svg) | [1024](en-1024.svg) |
| 1200 px | [1200](ru-1200.svg) | [1200](en-1200.svg) |
| 1440 px | [1440](ru-1440.svg) | [1440](en-1440.svg) |

The menu starts directly below Model. It never moves to the far side of the context card. Refresh sits beside the field label and stays reachable with the menu open. The date and status follow the menu in the open state and sit under the trigger when closed. A shipped implementation may place the menu above its trigger when the viewport has more usable space there. Keep its width aligned to the trigger and scroll the model rows within the available height.

When refresh starts, the action reads “Refreshing…” / «Обновляем…» and the displayed rows remain selectable. On first use with no list, show “Model list unavailable” / «Список моделей недоступен» and leave Default and Other model available. The exact contract is in [core IPC 14.3](../../contracts/core-ipc.md#143-account-model-lists-ade-290-draft).

To redraw these SVGs without a browser, run `node docs/mockups/ade-290/draw.mjs` from the repository root.
