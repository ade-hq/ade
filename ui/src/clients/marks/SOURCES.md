# Client marks shipped with ADE

ADE shows a small mark before each agent client's name (`ui/src/clients/`). The public tree carries only the files below. Each is the vendor's own file, byte for byte as downloaded on 2026-12-10, and is used only beside the name of that vendor's product, smaller than ADE's own mark. All three are trademarks of their owners: OpenAI and Codex of OpenAI, GitHub and Copilot of GitHub, Cursor of Anysphere.

Claude (Anthropic), Gemini and Antigravity (Google) and Qwen have no file here. ADE draws a neutral letter for them (`ClientMark.tsx`) until their owners agree in writing. A machine can show the real icons from its own icon folder, which never enters the repository (core-ipc 14).

| File                           | Client             | Source                                                                                                                                                          | SHA-256                                                            |
| ------------------------------ | ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------ |
| `OAI_OpenAI-Blossom_White.svg` | Codex              | `OpenAI-logos/SVGs/` in https://cdn.openai.com/brand/openai-logos.zip, linked as "Download logos" from https://openai.com/brand/                                | `01d158767c4eec0e47bd617e67759c33da0accd1438be1a8d29dfdb99ce87285` |
| `GitHub_Invertocat_White.svg`  | GitHub Copilot CLI | `GitHub Logos/SVG/` in https://brand.github.com/GitHub_Logos.zip, from https://brand.github.com/foundations/logo                                                | `ccd84c89b1056345608fc3489357f8acc7397e49a3cdc2d418b6c8016911d47b` |
| `CUBE_2D_DARK.svg`             | Cursor             | `General Logos/Cube/SVG/` in https://ptht05hbb1ssoooe.public.blob.vercel-storage.com/assets/brand/cursor-brand-assets.zip, linked from https://cursor.com/brand | `cd0e3e5d8991a4cdd4577f8896cd063105207665165c73e25a1ff918dd367eb7` |

The white and dark-background variants match ADE's dark theme. A new theme picks the vendor's other official file, never a recoloured copy.

## Terms read on 2026-12-10

- OpenAI, https://openai.com/brand/: "Use the logo only when it directly relates to OpenAI services." "Use the logo exactly as provided and acknowledge that it belongs to OpenAI." Not allowed: "Use the logo more prominently than your own or in unrelated contexts."
- GitHub, https://brand.github.com/foundations/logo: "Use a permitted GitHub logo to inform others that your project integrates with GitHub." "Use the permitted GitHub logos less prominently than your own company or product name or logo." "Do not modify the permitted GitHub logos, including changing the color, dimensions, or combining with other words or design elements." Copilot has no logo of its own, so the Invertocat stands beside the words GitHub Copilot.
- Cursor, https://cursor.com/brand: publishes the kit to represent Cursor and asks: "Refer to us as Cursor. Not Cursor AI or Cursor Code." Its terms of service say nothing on logos either way.

None of the three kits carries a file licence. The marks are used as the terms above allow, not under an open licence, and any vendor may withdraw that permission.
