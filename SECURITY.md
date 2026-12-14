# Security policy

WinIsland runs locally, on the user's own computer, and handles agent events
and approvals. We take reports seriously.

## Reporting a vulnerability

Please **do not open a public issue** for security problems. Use GitHub's
private vulnerability reporting ("Report a vulnerability" on the Security tab
of the repository) or contact the maintainers privately. Include:

- the affected version and component (core, helper, desktop app, DSH plugin),
- reproduction steps or a proof of concept,
- the impact you believe it has.

We aim to acknowledge reports within 72 hours and to ship a fix or mitigation
for confirmed high-severity issues as soon as practical. Please allow a
reasonable disclosure window before publishing details.

## Design boundaries

- **Loopback only**: plugin HTTP binds `127.0.0.1` on a random port. It never
  listens on a LAN interface.
- **Token**: each launch generates a fresh 64-hex-character token, published
  in `%LOCALAPPDATA%\WinIslandData\connection.json` and compared in constant time.
  Protected routes reject requests without it.
- **Browsers**: cross-origin requests are only answered for loopback and Tauri
  origins; other origins are rejected. Arbitrary websites cannot read the
  token or reach protected routes.
- **Named pipe**: the helper-to-core pipe is created with the current user's
  default security descriptor; only the same user (and administrators/system)
  can connect. Frames are capped at 256 KiB; HTTP bodies at 128 KiB; stdin
  payloads at 2 MiB.
- **No remote content**: the WebView CSP only allows bundled assets and Tauri
  IPC. Markdown is rendered without raw HTML and additionally sanitized with
  `rehype-sanitize`; links never navigate the WebView.
- **Minimal data**: no accounts, no telemetry enabled by default, no dialogue
  content uploaded. Logs avoid message bodies and tokens.
- **Hook configs**: WinIsland only adds/removes handlers whose command
  references `winisland-hook`. Other hooks are preserved; the previous file is
  backed up as `*.winisland.bak`; files with comments or trailing commas are
  refused rather than rewritten.

## Out of scope until addressed otherwise

- Attacks that require an already-compromised local user account or
  administrator privileges.
- Code execution by agents that the user has approved in an agent client.
- Unsigned preview binaries being flagged by reputation systems.

## Supported versions

Only the latest release of WinIsland receives security fixes during the
preview period.

