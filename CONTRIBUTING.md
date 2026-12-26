# Contributing to RIONT

Thanks for contributing. RIONT has a narrow mission — see `ROADMAP.md`
for what it is and what it deliberately is not; feature proposals should
fit it.

## Building from source

```
cargo build --release
target/release/riont 9986
```

(Windows, if `cargo` isn't on PATH: `$env:PATH += ";$HOME\.cargo\bin"`.)

## Code layout

RIONT is a Cargo workspace: the product binary plus reusable engine crates
(also consumed by other applications via git-tag dependencies — see
"Reusing the engine" below).

```
crates/riont-nt4/    Async NT4 client task: reconnect-forever sessions, clock sync,
                     publish retransmission. NtUpdate / ClientCommand channels.
                     Product-agnostic — no app logic, no SSH.
crates/riont-store/  Topic store: values, metadata, interval Hz estimation, pose trails;
                     conservative pose classification + WPILib struct decoding.
crates/riont-field/  Field geometry: built-in + PathPlanner JSON maps, wall
                     classification, braille-card math.
src/main.rs          CLI (team/IP resolve), terminal setup, event loop, editor suspend/resume
src/app/             App state, input routing, palette, presets, search, watchlist (pure logic, no rendering):
  mod.rs             App state, mode/focus definitions, NT update & housekeeping methods
  helpers.rs         Stateless value parsing, clipboard, and target resolution helpers
  input.rs           Keyboard and mouse routing for normal mode, panes, and overlays
  palette.rs         Command palette action dispatch
  presets.rs         Numbered workspace preset slots (1-9) and legacy .nt-views.json fallback
  search.rs          Fuzzy topic search and command palette matching/input
  text_input.rs      Reusable single-line text input (cursor nav, kill/word-delete, select-all)
  watchlist.rs       Watchlist management, pin/unpin, overlay grouping, pose-card toggling
src/config.rs        ~/.config/riont/config.json: targets, presets, field/UI/SSH settings.
src/field.rs         Product-side facade over the riont-field engine crate.
src/ops.rs           Product-side background ops (SSH robot-code restart, coalesced config saves).
src/ui/              Ratatui rendering modules:
  mod.rs             Root layout, pane splits, overlay dispatch
  theme.rs           Color palette (default / colorblind / hex overrides) and Span helpers
  hud.rs             One-line driver-station HUD with top-right [1]-[9] preset bar
  tree.rs            Collapsible topic tree model
  tree_view.rs       Topic tree pane rendering
  inspector.rs       Passive INSPECT dock (metadata, schema leaves, hex view)
  watchlist.rs       Watchlist card matrix layout and scalar/array card rendering
  field.rs           Braille field-card canvas, robot glyphs, swerve vectors, enlarged view
  overlays.rs        Bottom status bar and modal overlays (search, edit, connect, prompts, pickers, Settings, value view, palette)
  toasts.rs          Bottom-right transient toast notifications
  sanitize.rs        ANSI escape and control-character sanitization for rendered NT data
scripts/             release.sh, package.py, install.ps1, install.sh, screenshot.py, fetch_field.py
test/                E2E contract harness + fake-robot NT4 server
```

The WebSocket client identifies itself as `riont` (connect path
`/nt/riont`).

Threading model: RIONT runs a 2-thread Tokio runtime plus a dedicated OS
thread reading crossterm key/mouse/resize events into an unbounded channel.
All socket IO lives in the `riont-nt4` client task and reaches the UI
through unbounded MPSC channels (`NtUpdate` downstream, batched at 50 ms
with overflow coalescing above 32 in-flight value batches; `ClientCommand`
upstream). The event loop is dirty-driven: input and resize events redraw
immediately, isolated network updates and toasts coalesce on a 16 ms frame
interval (~60 fps), housekeeping runs every 200 ms (5 Hz) for toast
pruning, stale-topic reconciliation, and liveness heartbeats, and terminal
output writes through a 64 KiB `BufWriter`. Ratatui's diffing ensures only
changed cells hit the terminal.

Per-topic telemetry: continuous interval-based publish rate (Hz; 2 s active
window, up to 10 s for slow topics down to 0.1 Hz, decaying to 0.0 Hz when
updates stop) and Δ since last change. The client measures RTT/clock offset
internally — used only for clock-synced publishes, never shown as a headline
metric.

## NT4 protocol notes

The client speaks NT4 over WebSocket (path `/nt/<client-name>`,
`TCP_NODELAY` enabled), negotiating NT 4.1
(`v4.1.networktables.first.wpi.edu`) with fallback to NT 4.0
(`networktables.first.wpi.edu`): JSON control messages as text frames,
MessagePack value frames `[pubuid, timestamp_us, type, value]` as binary
frames (validated against ntcore 2026.2.2 source and a real ntcore server).
Subscribe-all with fast periodic, clock sync via `-1` timestamp echo,
active dead-link detection (WebSocket ping/pong every 500 ms with a 4 s
inactivity timeout on NT 4.1; 4.5 s RTT echo timeout on NT 4.0), publish
with automatic retransmission, auto-reconnect forever with a 1.5 s backoff,
and a 5 s connect timeout. Disconnect causes are logged under
`RIONT_DEBUG=1` and forwarded via `NtUpdate::LinkDiagnostic` to
`SettingsView` for on-demand inspection rather than shown on the HUD or as
disconnect toasts.

## Testing

Two tiers, run the fast one first:

```
cargo test --workspace                           # tier 1: in-process, milliseconds
conda run -n nt-tui-test python test/harness.py  # tier 2: end-to-end contract harness
```

**Tier 1 (`cargo test --workspace`)** — logic and rendering, fully hermetic:
`src/tests_tui.rs` drives keystrokes through `App::handle_key`, feeds NT
values through `App::apply_values`, renders into a ratatui `TestBackend`,
and asserts on the buffer — publish commands, toasts, tree/palette/picker
behavior, field cards. Tests never touch your `~/.config/riont`.

**Tier 2 (`test/harness.py`)** — the real binary against a real ntcore
server (`test/server.py`). It verifies only cross-process CONTRACTS:
values the fake robot receives after an edit round-trip, HUD state
transitions, watchlist counts, config-file side effects. It synchronizes
by polling for expected state (never fixed sleeps), fails fast on the
first failure with a full-screen dump, and runs in ~15 s. Set
`RIONT_HARNESS_CONTINUE=1` to collect all failures instead of stopping at
the first.

Environment setup for tier 2 and screenshot generation (Python 3.11):

```
conda create -n nt-tui-test python=3.11
conda run -n nt-tui-test pip install pyntcore pyte pillow
```

(`test/harness.py` needs `pyntcore` and `pyte`; `scripts/screenshot.py`
additionally uses `pillow`.)

`test/probe_echo.py` and `test/probe_echo2.py` are standalone
diagnostics (not part of the harness) that establish the publish
verification premises: an ntcore server never echoes a client's own
publish back to it (probe_echo.py), and a read-back requires a second,
separate client connection (probe_echo2.py). They additionally need
`websocket-client` and `msgpack` in the same environment
(`pip install websocket-client msgpack`).

Rule of thumb: if a change only rewords UI copy or adjusts geometry,
`cargo test` is the arbiter — the harness must not need editing for that.

### Regenerating the README screenshots

`scripts/screenshot.py` runs a compiled RIONT binary headless against
`test/server.py` inside a hermetic temporary workspace with a pre-seeded
showcase config, discovers monospace/braille fonts across Linux, macOS,
and Windows, and validates and atomically stages the PNGs before replacing
them in `--out-dir`:

```
conda run -n nt-tui-test python scripts/screenshot.py --binary target/debug/riont --out-dir docs
```

Passing CI `e2e` runs automatically upload a `readme-screenshots-preview`
artifact (7-day retention) so UI changes can be previewed on PRs. Releases
also regenerate `docs/screenshot-*.png` automatically: best-effort locally
in `scripts/release.sh` (when `pyntcore`, `pyte`, and Pillow are
installed) and authoritatively in `.github/workflows/release.yml`'s
`screenshots` job on `v*` tags.

## Reusing the engine

The engine crates are MIT-licensed and product-agnostic. An application in
another repository (e.g. a team-private tool) can depend on them by git
tag — the public repo needs no auth:

```toml
[dependencies]
riont-nt4    = { git = "https://github.com/lukalyc/riont.git", tag = "v0.6.0" }
riont-store  = { git = "https://github.com/lukalyc/riont.git", tag = "v0.6.0" }
riont-field  = { git = "https://github.com/lukalyc/riont.git", tag = "v0.6.0" }
```

Pin to release tags (never track `master`), and bump deliberately — the
engine's semver signals breaking changes. Crates stay in lockstep with the
repo version; `scripts/release.sh` bumps them together.

## Releases

Versions identify releases, not commits:

- Every user-visible change adds a bullet under `## [Unreleased]` in
  `CHANGELOG.md` **in the same commit** as the change. Never bump the
  version yourself.
- Cut a release with `scripts/release.sh <patch|minor|major> "summary"` —
  it rotates `[Unreleased]` into the new version, bumps `Cargo.toml`, and
  tags `vX.Y.Z`.
- `git push --follow-tags` makes CI build, package, and verify five
  platform archives — Windows x86_64 (static CRT), Linux x86_64 + ARM64
  (`aarch64-linux-gnu`), and macOS Intel + Apple Silicon — via
  `scripts/package.py`, generate `SHA256SUMS.txt`, and attach them to the
  GitHub release. Its `screenshots` job then regenerates
  `docs/screenshot-*.png` from the built Linux release binary and commits
  them to `master` with `[skip ci]` (opening a `chore/screenshots-vX.Y.Z`
  PR if pushing to `master` is rejected, and skipping older/backport tags).
  If the release workflow doesn't appear within a minute, re-push the tag
  alone (`git push origin vX.Y.Z`) — a combined branch+tag push can drop
  the tag event.

CI (`.github/workflows/ci.yml`) runs rustfmt + clippy (warnings denied),
`cargo test --workspace` and archive verification on three OSes, and the
E2E harness (plus `readme-screenshots-preview` artifact upload) on every
push/PR. Run `cargo fmt` and `cargo clippy --workspace --all-targets`
before pushing.

**Zero-warning rule: RIONT must not be committed if the build has
warnings.** A `cargo build` that emits warnings (unused variables,
unreachable patterns, dead code, …) is not done — fix them or `#[allow]`
with a comment explaining why, and verify with `cargo build 2>&1 | grep
warning` before committing. CI enforces the same bar for clippy.

## Agent-facing rules

`.agents/AGENTS.md` holds the working rules for coding agents (testing
order, changelog discipline, release procedure) — keep it in sync with
this document when workflows change.
