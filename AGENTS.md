# Project Instructions

## Product boundary

- This repository implements a remote message console for humans using Herdr. One Rust `agent-talk` binary serves an embedded Svelte browser app and a small HTTP API.
- What a person can do with Herdr over ssh, the console offers too. Base designs on Herdr's documentation and measured API behavior, not on earlier limits of this repository. Do not refuse a destination by CLI kind, native session registration, or state; report Herdr's own refusals (for example `agent_blocked`) as Herdr's reasons.
- Herdr owns live destinations, lifecycle state, and input delivery. Messages go verbatim into the selected Herdr agent. Replies are read from the CLI's native transcript when Herdr reports one for Codex or Claude Code; every other agent's replies are read from Herdr's rendered terminal output.
- Peer communication, MCP, broker RPC, mailboxes, delivery journals, acknowledgements, reminders, and worker orchestration are removed. Do not reintroduce parallel message storage or interpret a person's instruction with another AI.
- HTTP listens on `0.0.0.0` using `PORT` (default `5002`, digits in `1..=65535`; invalid values fail startup). The operator owns the Tailscale/proxy access boundary. Same-privilege processes can also invoke the API; this process does not guarantee human-only access.

## Architecture

- `src/main.rs` owns daemon/update command dispatch. `src/config.rs` owns environment discovery, including the Herdr socket (`HERDR_SOCKET_PATH`, then `HERDR_SESSION`, then the default session).
- `src/daemon.rs` owns HTTP input validation, origin checks, embedded assets, and connection handling.
- `src/herdr.rs` owns bounded calls to the Herdr socket API (newline-delimited JSON, one request per connection). The opaque session token comes from Herdr's terminal ID and agent kind and is checked immediately before `agent.prompt`; a changed occupant receives no input. Input acknowledgement is not work completion; lost acknowledgements are indeterminate and must not be automatically retried.
- `/api/screen` reads Herdr's visible text (with `format=ansi`, the colours that show a selected choice), checks terminal identity, and marks stale display in the UI. `/api/keys` (`pane.send_keys`) and `/api/input` (`pane.send_text`, or `pane.send_input` with Enter) write to the terminal in any agent state after the same identity check.
- `/api/agents` lists every pane of `session.snapshot` (panes without an agent have an empty `harness`) with workspace and tab headings. `/api/panes` makes a pane (`workspace.create`, `tab.create`, or `pane.split`) and runs `agent.start`; `/api/panes/close`, `/api/workspaces/close`, and `/api/rename` map to Herdr's close and rename methods after identity checks.
- A letter goes through `agent.prompt`; a pane without an agent receives it as typed input with Enter. When Herdr refuses a blocked agent (it writes nothing then), the letter is typed with Enter through `pane.send_input` instead.
- `/api/terminal` reads rendered rows for agents without a native transcript: the latest 1000 rows from `pane.read` `recent`, older rows by moving the pane viewport (`pane.scroll` + `visible`) and restoring it. Polling reads only the changing tail.
- `src/images.rs` owns letter images: signature-checked PNG/JPEG/WebP up to 20 MiB, server-named private files under `~/.cache/agent-talk/images`, removed 24 hours after saving. Only that directory's own `image-*` files are swept. Uploading never sends input; the browser inserts the returned absolute path into the draft.
- `src/history.rs` reads bounded native Codex/Claude transcripts that Herdr reports. Do not accept arbitrary user-supplied file paths.
- `src/update.rs` verifies release checksums and replaces the executable. The operator restarts the managed service.
- `DESIGN.md` owns browser interaction and visual design. Preserve draft text and keep it bound to the selected CLI session. Mobile users must not need terminal modifier keys.

## Verification

Run from the repository root:

```sh
npm --prefix client ci
npm --prefix client run format:check
npm --prefix client run check
npm --prefix client test
npm --prefix client run build
cargo fmt -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
cargo test --locked --test remote
cargo build --locked --release
```

Build the frontend before Rust so `client/dist` is embedded. Cargo itself does not invoke npm; builds without client assets serve API routes but return 503 for the UI.

Use Chromium + Playwright for browser E2E.
Integration tests use isolated HTTP and an in-process Herdr socket fixture (`tests/support`).

Changes to live input or reply adapters also require dedicated real agents in a separate Herdr session (`herdr --session <name> server`): a native-transcript CLI (Codex or Claude Code) and one read from terminal output (such as Antigravity CLI). Select in the browser, submit original text, verify actual CLI receipt and visible reply. Never use another person's pane or session for tests.
