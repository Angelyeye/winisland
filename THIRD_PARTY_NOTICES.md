# Third-party notices

WinIsland itself is released under the [MIT License](./LICENSE)
(Copyright (c) 2026 WinIsland contributors).

WinIsland is an independent project. It is not affiliated with, endorsed by,
or sponsored by OpenAI, Google, DeepSeek, or the authors of Vibe Island,
Open Island or Daozai. Agent names and marks belong to their respective owners.

## Projects consulted for behaviour and protocol research

### 岛仔 Daozai (MIT)

- Source: <https://github.com/Renly1994/xiaotang-daozai> (v0.6.x, inspected 2026-12)
- License: MIT — Copyright (c) 2026 小唐的Token and Daozai contributors
- Use in WinIsland: research on the DeepSeek Harness Cordis plugin surface
  (`session/event`, `approval/request`, `user-questions/request`,
  `userQuestions.continued`, the navigation client pattern and the loopback
  local-transport approach). `packages/dsh-plugin` is an independent
  implementation written for WinIsland's own HTTP protocol, with attribution in
  its file headers and README. No Daozai source file is vendored verbatim.

MIT License text for Daozai:

```
MIT License

Copyright (c) 2026 小唐的Token and Daozai contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Open Island (GPL-3.0) — ideas only

- Source: <https://github.com/Octane0411/open-vibe-island> (v1.4.0)
- License: GPL-3.0
- Use in WinIsland: read-only study of product behaviour and public agent hook
  event shapes (for example Antigravity's `hooks.json` named-definition
  structure and pass-through output). **No Open Island source code is copied,
  vendored, linked, or derived into WinIsland.** WinIsland remains MIT.

### Vibe Island (proprietary) — behaviour and visual-style reference

- Public website consulted: <https://vibeisland.app/zh/> (and its public docs
  and changelog pages), together with the MIT-licensed Daozai reference for
  protocol research. The public site was used as the visual/motion style
  target requested for WinIsland: warm charcoal dotted canvas, near-black
  capsule island, terminal-window panels with traffic-light dots, pixel /
  monospace typography and the green / blue / orange / cyan / purple status
  palette.
- No Vibe Island application code, brand icons, logos, sounds or screenshots
  are copied or bundled. WinIsland's own pixel-island icon, SVG logo, CSS and
  WebAudio cues are original (see `scripts/gen_icons.py`,
  `web/src/components/Icons.tsx`, `web/src/vibe-theme.css`, `web/src/sound.ts`).
  No reverse engineering of the proprietary app is performed.

### Bundled fonts (self-hosted under `web/public/fonts/`)

The Vibe Island style layer uses these open-source fonts; each is bundled with
its license text next to the font files and shipped in the portable archive.

- **JetBrains Mono** — SIL Open Font License 1.1, Copyright 2020 The JetBrains
  Mono Project Authors (<https://github.com/JetBrains/JetBrainsMono>). Files:
  `JetBrainsMono-Regular.woff2`, `JetBrainsMono-Bold.woff2`,
  `LICENSE-JetBrainsMono.txt`.
- **Departure Mono** — MIT License, Copyright (c) 2024 Helena Zhang & Tobias
  Fried (<https://github.com/rektdeckard/departure-mono>). File:
  `DepartureMono-Regular.woff2`, `LICENSE-DepartureMono.txt`.
- **Geist Pixel Square** — SIL Open Font License 1.1, Copyright (c) 2023
  Vercel, in collaboration with basement.studio. File:
  `GeistPixel-Square.woff2`, `LICENSE-GeistPixel.txt`.

## Agent documentation

- Codex Hooks reference: <https://developers.openai.com/codex/hooks> (fetched
  2026-12, redirecting to learn.chatgpt.com/docs/hooks). Used for the
  `hooks.json` schema, event payload fields and the `PermissionRequest`
  allow/deny stdout contract.
- DeepSeek Harness documentation and the installed 0.3.0-rc.2 package sources
  were consulted for the Cordis plugin API used by `packages/dsh-plugin`.

## Runtime dependencies

WinIsland binary distributions include the following open-source components
(exact versions pinned in `Cargo.lock` and `web/package-lock.json`):

- **Rust crates**: Tauri 2, tao, wry, webview2-com, tokio, axum/hyper, serde,
  rusqlite (SQLite is in the public domain), uuid, tracing, tracing-appender,
  windows-rs, tauri-plugin-single-instance and their transitive dependencies —
  predominantly MIT / Apache-2.0 licensed. Tauri is MIT/Apache-2.0.
- **Web**: React (MIT), React DOM (MIT), zustand (MIT), react-markdown (MIT),
  remark-gfm (MIT), rehype-sanitize (MIT), Vite (MIT) and their transitive
  dependencies. Build tooling is not shipped in the app bundle.

The full license texts of bundled dependencies are available in the respective
packages; `cargo deny` / `cargo about` can generate a consolidated report from
`Cargo.lock` for redistribution.
