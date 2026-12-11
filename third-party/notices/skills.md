# Notice: skills

Skills are separate files with their own licences. ADE's licence does not restrict anyone's rights in them. The ship list is exact: the skills named here and in the inventory. A skill folder that ADE ships keeps its licence file (`LICENSE`), whose text must be the approved one, and an attribution line, and a changed copy says so. The list of skills and their status is in `third-party/inventory.json` and in `THIRD-PARTY.md`.

## Trail of Bits skills: CC-BY-SA-4.0

`differential-review`, `sharp-edges`, `property-based-testing`, `agentic-actions-auditor`.

- Source: https://github.com/trailofbits/skills, [pinned commit](https://github.com/trailofbits/skills/tree/c8b882174a4a67ef0ff56ea9eb1f02fd62e764e5).
- Creator: Trail of Bits ("Made by Trail of Bits").
- Licence: Creative Commons Attribution-ShareAlike 4.0 International, https://creativecommons.org/licenses/by-sa/4.0/.
- ADE ships them unmodified as separate files. A modified copy must be released under CC-BY-SA-4.0 or a compatible licence and say that it was changed. The licence's disclaimer of warranties applies.

## MIT skills

The MIT text and the holder's copyright line travel with each skill as its `LICENSE`.

| Skill | Source and commit | Holder |
| --- | --- | --- |
| `supabase-postgres-best-practices` | https://github.com/supabase/agent-skills ([pinned commit](https://github.com/supabase/agent-skills/tree/c9be0e931b7930f7d02126d04774d904c381e7d7)) | Copyright (c) 2026 Supabase |
| `accessibility` | https://github.com/addyosmani/web-quality-skills ([pinned commit](https://github.com/addyosmani/web-quality-skills/tree/afa8da942115f2961fdbfa80807ea0b232ff6c00)) | Copyright (c) 2026 Addy Osmani |
| `agent-reach` | https://github.com/Panniantong/Agent-Reach ([pinned commit](https://github.com/Panniantong/Agent-Reach/tree/8d9ecc1f5521fe7d223cde782aaa4005695e2671)) | Copyright (c) 2025 Agent Eyes |

## Apache-2.0 skills

The Apache-2.0 text travels with each skill as its `LICENSE`. Apache-2.0 grants no trademark licence: the company names stay as attribution only. Changed files carry a note that they were changed.

| Skill | Source and commit |
| --- | --- |
| `frontend-design` | https://github.com/anthropics/skills, folder `skills/frontend-design` ([pinned commit](https://github.com/anthropics/skills/tree/c82f95bc9d46711013adb11f692bcd915f559ce0)) |
| `hyperframes`, and `hyperframes skill 2 of 4 (by hash)`, `hyperframes skill 3 of 4 (by hash)`, `hyperframes skill 4 of 4 (by hash)` (the other three approved skills of the same upstream folder, named in the inventory by the SHA-256 of the folder name) | https://github.com/heygen-com/hyperframes, folder `skills/` ([pinned commit](https://github.com/heygen-com/hyperframes/tree/2d4e0195934deb46324444862b3433f9550ba47c)) |
| `chrome-devtools-cli` | https://github.com/ChromeDevTools/chrome-devtools-mcp, folder `skills/` ([pinned commit](https://github.com/ChromeDevTools/chrome-devtools-mcp/tree/8581652e14b9a69bf55d46e06c637c53846d6d64)) |

## Not shipped

- Install link only, until the upstream repository carries a licence text and a holder: `web-design-guidelines`, `vercel-react-best-practices` (vercel-labs/agent-skills), and the OpenAI game-studio skills.
- Install link only, by Figma's own route (the official server at https://mcp.figma.com/mcp and its guide): the Figma skills. Their licence is none, or the Figma Developer Terms, so no Figma file ships.
- Left out: every skill whose public source could not be established, including ADE's own team skills.
