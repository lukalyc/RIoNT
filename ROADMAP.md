# RIONT Roadmap

## Mission

RIONT fills a specific gap in the FRC NetworkTables tooling landscape:

- **AdvantageScope** owns data analysis — graphs, logging, replay.
- **Elastic** owns the pit-side and driver display.
- **RIONT** owns fast NetworkTables **navigation and topic viewing**:
  find a topic quickly, see its value clearly, right now, without
  configuring anything.

RIONT should do that one job excellently. It should never try to become
the next AdvantageScope or the next Elastic. Features below are filtered
through that identity; anything that drifts toward analysis or
dashboards belongs in another tool.

## Non-goals

RIONT deliberately does not do these. Revisit only with a strong,
season-tested reason:

- Graphs, plots, sparklines of any kind (AdvantageScope's domain)
- Data recording, log export, log replay (AdvantageScope's domain)
- Driver/pit display layouts, match-viewing dashboards (Elastic's
  domain)
- Alerting, monitoring, threshold watches
- Robot control beyond lightweight value writes
- Anything team-specific — RIONT is team-agnostic

## On the roadmap

### Viewing fidelity — the core investment

1. **Struct decoding expansion.** ✅ **Done** — `ChassisSpeeds`,
   `Twist2d`, and `SwerveModuleStates` decode to named fields (v0.8.0).
2. **Raw/struct inspector.** ✅ **Done** — the inspector dock shows the
   parsed `structSchema` leaves plus a hex view of raw bytes for
   undecoded structs (v0.8.0).

### Viewing — field

3. **Swerve module vectors on the field card.** ✅ **Done** — drawn
   around the robot rectangle when `SwerveModuleStates` are available
   (v0.8.0).

### Connection

4. **Connection quality detail.** ✅ **Done** (pending release in
   `[Unreleased]`) — NT 4.1 negotiation (with NT 4.0 fallback), active
   dead-link detection (WebSocket ping on 4.1, RTT echo timeout on 4.0), and
   timestamped latest disconnect diagnostics surfaced in `SettingsView`
   while keeping the HUD minimal.

### UX / configuration

Pane splits, built-in themes, mouse capture, and common field/navigation/system
settings are editable in-app via the Settings Table (`,`,
`Settings: Open Settings Table`) and `Theme: Select Theme`; `ui.colors` hex
overrides remain in `config.json`.

5. **Tree/watchlist split sizing.** ✅ **Done** (pending release in
   `[Unreleased]`) — `ui.tree_width_pct` (`20`–`60`, default `35`) and
   `ui.tree_height_pct` (`30`–`85`, default `70`) are editable in-app via the
   Settings Table (`,`) or directly in `config.json` (live-reloaded from
   `$EDITOR`).
6. **Customizable color themes.** ✅ **Done** (pending release in
   `[Unreleased]`) — 16 built-in presets are selectable in-app via
   `Theme: Select Theme` with live preview, while `ui.colors` semantic
   `"#RRGGBB"` hex overrides remain in `config.json` (live-reloaded with a
   warning toast on invalid keys).
7. **Colorblind-safe theme & built-in presets.** ✅ **Done** (pending release
   in `[Unreleased]`) — built-in Okabe-Ito `"colorblind"` palette plus 14
   additional full-surface themes (`gruvbox`, `nord`, `dracula`, `catppuccin`,
   `catppuccin-latte`, `tokyo-night`, `monokai`, `solarized`, `solarized-light`,
   `rose-pine`, `cyberpunk`, `matrix`, `amber-crt`, `high-contrast`), all
   selectable in-app via `Theme: Select Theme` with live preview or via
   `ui.theme` in `config.json`.

### Mouse tolerance

8. **Mouse support.** ✅ **Done** (pending release in `[Unreleased]`) —
   additive click-to-focus, row/card/preset-pill clicks, wheel scrolling, and
   click-outside modal dismiss, opt-out via `ui.mouse: false`. Keyboard
   remains the primary interaction.

### Infrastructure

9. **CI + release binaries.** ✅ **Done** — `.github/workflows/ci.yml`
   (fmt/clippy/tests on Windows/Linux/macOS + the contract harness on
   Linux) and `.github/workflows/release.yml` (5 platform archives —
   Windows, Linux x86_64 + ARM64, macOS Intel + Apple Silicon — attached to
   the GitHub release on `v*` tag push, plus automatic README screenshot
   regeneration via `release.yml` and `scripts/release.sh`).
10. **Wide-viewport harness coverage.** ✅ **Done** — the harness runs
    wide (200x50) and short (90x20) scenarios alongside 120x36.
11. **Agent-first read-only headless CLI & built-in skill.** ✅ **Done**
    (pending release in `[Unreleased]`) — `status`, `tree`, `ls`, `get`,
    `watch`, `choosers`, and `schema` emit compact JSON/NDJSON with zero side
    effects, alongside `riont skill` (`print`, `install`, `status`,
    `uninstall`) for the embedded `SKILL.md`. v1 stays strictly read-only in
    line with the Mission and Non-goals above (fast topic inspection, no
    logging/analysis or remote robot control).
12. **Dual roboRIO (2026) & Systemcore (2027+) support.** ✅ **Done** (pending
    release in `[Unreleased]`) — zero-mode-switch auto-detection of WPILib
    generation, 2027 field coordinates (excluding Limelight), `/DriverStation`
    + `ControlWord`, `Selectable`, robust `/Tunables`, Systemcore
    presets/`:6810`/auto SSH restart, dual headless CLI, and updated `SKILL.md`.

## Parked — revisit after a full season of use

These are not committed. Real usage over a season decides whether they
earn a place:

- **Per-card view options** (precision, units, compact/expanded).
  Leans AdvantageScope; if it ever happens it must be a hover +
  keybinding menu on a watchlist card — never persistent UI.
- **Recently-changed view** (topics mutated in the last N seconds).
  Leans monitoring; may prove its worth as navigation with reps.

## Rejected

Recorded so they are not re-proposed every few months:

- **Type-scoped search** (`/double kP`). Collides with Space-to-pin;
  search stays simple.
- **Quick-jump slots.** Overlaps presets; the same "needs season reps"
  question applies, and the answer today is no.
- **Target auto-discovery.** Team-agnostic tool; the Connection Picker
  is sufficient.
