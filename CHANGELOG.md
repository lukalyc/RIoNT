# Changelog

All notable changes to RIONT are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/). See `AGENTS.md` for the
release procedure: work lands in `[Unreleased]`; a version is cut from
it by `scripts/release.sh` when the batch is ready to ship.

## [Unreleased]

### Changed

- **Cleaner `[THEME]` picker without descriptions.** Removed the per-theme
  description column between each theme name and its color swatch preview, and
  tightened the picker modal width so names and swatches sit closer together
  with less empty space. Fuzzy filtering now matches theme names and IDs.

## [0.10.1] - 2026-12-29

### Added

- **Interactive `Success:` completion summaries for `riont skill install` and `uninstall`.**
  When run in a terminal, `riont skill install` and `uninstall` now print
  human-readable `Success:` (and `Dry run:` / `Not installed` / `Skipped` /
  `Refused` / `Error`) lines showing each label and target path after the
  JSON output, keeping `stdout` pure JSON with no extra summary lines in
  scripts or pipes.

### Changed

- **Restructured `README.md` for faster navigation.** Added a clickable top
  navigation bar, CI/version/license/Agent Skills/platforms/stars badges, a top-of-page Quick
  Start with one-command RIONT and AI Agent Skill installs, an architecture
  diagram, a project layout overview, and a health scorecard.

## [0.10.0] - 2026-12-29

### Added

- **Seamless dual roboRIO (WPILib 2026 & prior) and Systemcore (WPILib 2027+) support.**
  Zero mode switching: RIONT auto-detects the WPILib generation from
  `Robot/WPILibVersion` and unambiguous live NT4 signals (falling back to
  host/port hints), renders WPILib 2027+ field poses in the center-origin frame
  (keeping Limelight pose topics untransformed and showing native coordinates
  in `FieldView`), supports 1-element `Pose2d[]`
  `Field2d/Robot` trails, swerve vectors, and readouts, and tints field
  alliances from `DriverStation/AllianceStationID`.
- **WPILib 2027 `Selectable` choosers, robust `/Tunables`, and read-only protection.**
  `Selectable` folders show a root-only `[chooser]` badge, treat
  `selected/value` as active, and write `selected/tune` as `retained: true`.
  Robust `/Tunables` entries let you edit `<path>/value` while transparently
  publishing to `<path>/tune` as `retained: true` using `value`'s type hint.
  Topics marked `mutable: false` are protected from edits with a `read-only`
  inspector flag, dim tree tag, and warning toast.
- **Systemcore connection presets, `:6810` port support, auto SSH restart, and 2027 structs.**
  New configs seed the Connection Picker with `robot.local`, OS-aware USB-C
  (`172.26.0.1` on Windows, `172.27.0.1` on macOS/Linux), and Wi-Fi AP
  (`172.30.0.1`) presets (existing `config.json` files keep their saved targets
  untouched), plus `<team>:<port>` targets (for example `9986:6810`) with
  `:6810` displayed in the HUD for System Server. Both the Connection Picker
  and Remove Target picker are scrollable and aligned with `g`/`G` jumps, and
  `SettingsView` adds a quiet `robot:` row. SSH restart automatically adapts to
  `systemcore` and `sudo systemctl restart robot` on Systemcore targets
  (preserving custom overrides and blocking loopback sim targets). Added 11
  WPILib 2027 built-in struct schemas (`ControlWord`, `ChassisVelocities`,
  `SwerveModuleVelocity`, accelerations, and samples).
- **Dual headless CLI & updated `SKILL.md` for Systemcore and roboRIO.**
  `status` adds `control_system`, `wpilib_version`, and `/DriverStation` +
  `ControlWord` normalization (including `utility` mode, `op_mode`,
  `alliance_station_id`, and `game_data`). `choosers` adds
  `kind: "string_chooser" | "selectable"`; `ls`, `get`, and `watch` expose
  `mutable`/`robust` when set; disconnect hints cover Systemcore (`:6810`,
  Windows/Unix USB IP, Wi-Fi AP, `robot.local`); and the embedded `SKILL.md`
  documents Systemcore vs roboRIO differences and raw coordinate origins.
- **Built-in AI Agent Skill & installer (`riont skill`).** Print, install,
  check, or remove the embedded `SKILL.md` (`print`, `install`, `status`,
  `uninstall`) so coding agents can use the read-only headless CLI.
  `install` prompts for the current directory (warning and confirming if
  `.agents` is missing), global agent directories (`agents`, `claude`,
  `codex`, `cursor`, `gemini`, `antigravity`), or a custom `--dir`. Tracks
  integrity (`installed`/`outdated`/`modified`), refuses to overwrite local
  edits without `--force`, and uninstalls cleanly.
- **Read-only headless CLI (v1).** Run `status`, `tree`, `ls`, `get`, `watch`,
  `choosers`, or `schema` from scripts or AI agents to inspect live
  NetworkTables data without launching the TUI. Emits compact JSON (NDJSON for
  `watch`) with decoded WPILib structs, FMS/chooser state, and explicit
  `NaN`/`Infinity` floats; it is read-only (no writes), non-TTY-safe, and has
  zero side effects (does not modify `config.json` or write debug logs to the
  working directory).
- **Interactive Settings Table (`,`, `Settings: Open Settings Table`).** Press
  `,` from the dashboard, `e` from `Settings: View Settings`, or run
  `Settings: Open Settings Table` from the command palette to adjust theme
  (with live preview swatches or `Enter` for the Theme Picker), pane splits,
  mouse capture, field alliance/map, robot footprint, pose trail and
  internal-topic visibility (session-only), external editor, SSH user, restart
  command, and open `config.json` in one grouped table (`j`/`k` move, `h`/`l`
  adjust, `Enter` edit/toggle, `r` reset to default, `Esc` close; clicks and
  mouse wheel supported).
- **Live-preview theme picker (`Theme: Select Theme`).** Open
  `Theme: Select Theme` from the command palette (`:` / `Ctrl-P`) to
  fuzzy-filter and live-preview full-surface themes across the dashboard
  with background-tinted color swatch pills before saving (`Enter` applies to
  `config.json`; `Esc`, `Ctrl+C`, or clicking outside reverts cleanly). Supports
  arrow keys, `Tab`/`Shift+Tab`, `Ctrl+N`/`Ctrl+P`, and mouse wheel scrolling.
- **Fourteen new built-in color themes (16 total).** Added `gruvbox`, `nord`,
  `dracula`, `catppuccin`, `catppuccin-latte` (light), `tokyo-night`,
  `monokai`, `solarized`, `solarized-light` (light), `rose-pine`, `cyberpunk`,
  `matrix`, `amber-crt`, and `high-contrast` alongside `default` and
  `colorblind` (Okabe-Ito) — spanning dark, colorblind-safe, retro/neon
  (Cyberpunk, Matrix, Amber CRT), and light (Catppuccin Latte, Solarized Light)
  palettes, all available in `Theme: Select Theme` and via `ui.theme` in
  `config.json`.
- **Automatic README screenshots on release and CI.** Every new release
  regenerates `docs/screenshot-*.png` from the built binary (skipping older or
  backport tags safely and opening a PR if `master` is protected), passing CI
  runs upload `readme-screenshots-preview` artifacts, and `scripts/release.sh`
  updates them locally on a best-effort basis when `pyntcore`, `pyte`, and
  Pillow are installed.
- **Linux ARM64 release binaries.** Prebuilt `aarch64-linux-gnu` (glibc 2.35+)
  release archives and `scripts/install.sh` support for coprocessors like
  Raspberry Pi OS Bookworm (64-bit) and Jetson Orin JetPack 6.
- **NT 4.1 negotiation and active dead-link detection.** RIONT now negotiates
  the `v4.1.networktables.first.wpi.edu` subprotocol (falling back cleanly to
  NT 4.0) and actively probes idle links (WebSocket ping on 4.1, RTT echo
  timeout on 4.0) so silently dropped robot connections transition to
  `DISCONNECTED` promptly.
- **Reconnect stale-topic reconciliation.** After reconnecting to a restarted
  robot program, topics left over from the previous session are cleared once
  the new session finishes announcing — and disconnecting mid-window cancels
  the cleanup so live views are never wiped unexpectedly.
- **Manual terminal repaint (`Ctrl+L`).** Press `Ctrl+L` in normal mode to
  force a full terminal clear and redraw if output is ever corrupted, replacing
  the old unconditional 500 ms reset.
- **WPILib struct schema registry and dynamic `INSPECT` decoding.** Struct
  definitions advertised on `/.schema/struct:*` topics now decode binary payloads
  into named `field = value` rows in the `INSPECT` dock, falling back to schema
  leaves and hex when a schema is missing or undecodable.
- **More WPILib struct and `Field2d` pose types.** Decodes `struct:Pose3d`
  (showing elevation `z` in `INSPECT`, cards, and the enlarged field view),
  `struct:Pose2d[]` (rendered as compact dots when >8 poses, without swerve
  vectors), `struct:SwerveModuleState[]` / `struct:SwerveModuleVelocity[]`,
  `struct:ChassisVelocities`, and conservative `Field2d` poses (only when
  `.type = "Field2d"` is advertised).
- **Proportional enlarged field view.** Pressing `f` on a field card scales the
  popup to fit your terminal size and pins the `v card  f/Esc close` hint on
  the bottom row even on compact windows.
- **Field fetcher `--spec` and dimension validation (`scripts/fetch_field.py`).**
  Accepts local or URL Choreo spec JSON via `--spec` and rejects SVGs whose wall
  extents deviate from the expected field dimensions unless `--force` is
  passed.
- **Configurable pane splits, themes, and hex UI color overrides (`ui` in `config.json`).**
  Tune topic-tree split percentages (`tree_width_pct` `20–60%`,
  `tree_height_pct` `30–85%`), switch to the built-in `"colorblind"`
  (Okabe-Ito) palette, or override individual semantic UI colors with `#RRGGBB`
  hex values — live-reloaded when you save from `$EDITOR`, with a single
  wrapped warning toast showing all invalid keys if any entry is rejected.
- **Scrollable Settings view with link diagnostic and UI summary.**
  `Settings: View Settings` now scales to fit your terminal with a pinned
  `j/k scroll  [Esc] close` footer (and `g`/`G` jumps) and shows the current
  link state, latest disconnect diagnostic (with age preserved on narrow
  screens), and resolved theme, split, mouse, and color-override summary.
- **Additive mouse support (opt-out via `ui.mouse: false`).** Click a pane to
  focus, click topic rows (or `[+]` / focused directory) to select and fold,
  click watchlist cards or top-right `[1]`–`[9]` preset pills, scroll with the
  wheel in the tree, watchlist, and overlays, and click outside any modal popup
  to dismiss it without disturbing panes behind it. Hold `Shift` (or `Option`
  on macOS) to drag-select text, or set `ui.mouse: false` in `config.json` to
  disable mouse capture completely.
- **Full-featured modal text editing, pre-filled values, and boolean shorthand.**
  All input prompts (search, value edit, connect, target/preset prompts, and
  palette) now support cursor movement (`Left`/`Right`/`Home`/`End`),
  `Delete`, `Ctrl+A`/`E`/`U`/`K`/`W`, and full-selection replacement on edit
  (press `Enter` untouched on `e` to leave the value unchanged). `Ctrl+C` now
  closes any modal popup, picker, or Settings view like `Esc` instead of
  quitting. Editing pre-fills the topic's full precision (no rounding on
  doubles) and boolean topics accept `t`/`f`, `1`/`0`, `on`/`off`, and
  `yes`/`no`.
- **Interactive `SendableChooser` picker (`e`).** Press `e` on a WPILib
  `String Chooser` folder (marked `[chooser]` in the tree, with an `INSPECT`
  hint) or its `selected`/`active`/`default`/`options` topic to open a
  scrollable option picker highlighting the active choice and publish straight
  to `<dir>/selected`.
- **Full-value inspector modal (`i`).** Press `i` on any topic in the tree or
  watchlist to open a scrollable popup showing full scalar/array values,
  2-space pretty-printed JSON, or decoded struct fields with an extended hex
  dump (up to 4,096 bytes for all raw payloads); press `y` to copy the raw
  value or `i`/`Esc`/`q` to close.
- **Tree and clipboard palette commands.** Added `Copy Active Topic Value`,
  `Tree: Collapse All`, `Tree: Expand All`, and `Tree: Toggle Internal Topics`
  (off by default; when enabled, the tree title shows `(internal hidden)` and
  internal metadata topics such as `/.schema/*` and `.type` are hidden from the
  tree, search, and glob expansion while remaining ingested for decoding and
  choosers).
- **Watchlist reordering (`J`/`K`) and reveal-in-tree (`r`).** Press `J`/`K`
  in the watchlist to reorder pinned cards/groups (skipping empty globs and
  collapsed overlays) and press `r` to jump straight to the active card's topic
  in the tree (with a warning toast if unannounced or filtered).
- **Configurable external editor (`system.editor` and `Settings: Set External Editor`).**
  Set a custom editor path or command (for example `code --wait` or `nvim`) from
  the command palette or `config.json`, or leave it blank to use the system
  default (`$VISUAL`, then `$EDITOR`). `Settings: View Settings` now shows the
  active editor setting (or `none`).

### Changed

- **Full-surface theming and six new `ui.colors` slots.** Every preset except
  `default` and `colorblind` now paints the dashboard canvas background,
  card/modal surfaces, HUD/status ribbon, and selection highlights — and
  `config.json` accepts optional `#RRGGBB` overrides for `bg`, `surface`,
  `hud_bg`, `fg`, `selection_bg`, and `selection_fg`. Styled themes (and custom
  `ui.colors.bg` overrides) also sync the terminal window's outer background
  color via OSC 11 (eliminating dark margins/padding around the dashboard in
  Windows Terminal, Windows 11 Default Terminal sessions, iTerm2, Kitty,
  Alacritty, WezTerm, Ghostty, Konsole, VTE, etc.) and restore it cleanly via
  OSC 111 on exit, crash, suspending to an external editor, or switching back
  to `default`/`colorblind`. `default`, `colorblind`, and standalone legacy
  Command Prompt windows (even when launched from a modern terminal) keep
  terminal-default backgrounds.
- **Lower CPU usage and snappier rendering.** RIONT now redraws only when input
  or data changes with buffered terminal writes, caches static field-map
  geometry and topic/watchlist layouts, and formats only the visible prefix of
  very large strings, JSON, and watchlist array cards.
- **Atomic, coalesced `config.json` saves.** Configuration writes now flush to
  a temporary file and atomically rename it into place (falling back to a
  direct write if the destination is transiently locked on Windows); routine
  pin/toggle saves coalesce in the background and flush before suspending to
  `$EDITOR` or exiting.
- **Scroll-into-view topic tree.** Navigating the topic tree now shifts the
  viewport only when the cursor reaches the top or bottom edge instead of
  recentering on every step.
- **Inspector `Value:` line keeps the start visible.** Long values (structs,
  arrays, JSON) now right-ellipsize instead of left-ellipsizing in the
  `INSPECT` dock.
- **Tree directory child counts and glob-pin stars.** Folder rows now show a
  dim `(count)` suffix and display the amber/dim `* ` pin marker before
  `[+]`/`[-]` when subtree-pinned.
- **Responsive priority-ordered status bar and compact modal layouts.** The
  bottom hint bar now drops lower-priority hints cleanly on narrower terminals
  instead of clipping mid-token, collapses card hints (`hjkl move`,
  `x/spc unpin`), and surfaces `i view`, `J/K order`, and `r tree`. Long
  topic paths in `e` edit mode left-ellipsize so the input box and publish hint
  stay visible, and the Add Robot Target prompt stacks input and errors cleanly
  on separate rows.
- **Capped array inline display summaries.** Large `BooleanArray`,
  `StringArray`, `DoubleArray`, and `IntArray` values now display up to 8
  elements with a `… (+N)` tail so giant NT arrays stay snappy to inspect
  (press `i` for the full array).
- **Warning confirmation before launching the external editor.** Running
  `Settings: Open Configuration` now shows a warning modal explaining that the
  editor will suspend RIONT until it closes (`y`/`Enter` to open, `e` to change
  the editor, `n`/`Esc` to cancel). The previous hardcoded `notepad`/`vi`
  fallback has been removed; if neither `system.editor` nor `$VISUAL`/`$EDITOR`
  is set, RIONT stays open and shows an error toast.

### Fixed

- **IPv6 bracket handling, picker ordering, NT4 state cleanup, and 2027 struct decoding.**
  Fixed IPv6 bracket handling in the HUD and SSH restart host extraction
  (`[::1]:5810` → `::1`), port-normalized MRU ordering in the Connection
  Picker, clearing stale `mutable`/`robust` flags on `announce` across
  reconnects, `unpublish` before redeclaring publishers whose type or retention
  changes, 64-bit `bool:1` bitfield packing (needed for `struct:ControlWord`),
  UTF-8 struct IDL identifiers, and fitting 5 targets in `SettingsView` at
  `90x20`.
- **Team-number and IPv6 target resolution.** Fixed team numbers like `105`
  and `1008` resolving with invalid leading zeros (`10.1.05.2` / `10.10.08.2`),
  expanded support to 5-digit FRC teams (`1`–`25599`), and added IPv6 host
  handling (for example `::1` and `[::1]:5810`).
- **Stricter `Pose2d`, `ChassisSpeeds`, and `Twist2d` decoding.** Rejected
  payloads with trailing bytes or infinite (`Inf`/`-Inf`) components, matching
  `Pose3d` and `Pose2d[]` validation.
- **Invalid `config.json` after `$EDITOR` no longer wipes active settings.**
  If you save invalid JSON in the editor, RIONT keeps your previous valid
  configuration in memory and shows an error toast reminding you to fix the
  file before restarting.
- **Panic logs fall back to the config directory.** If the launch directory is
  read-only, crash diagnostics are written to `~/.config/riont/riont-debug.log`
  instead of being discarded.
- **Swerve module field order and reversed-wheel vector direction.** Fixed
  `struct:SwerveModuleState[]` to decode in WPILib's `(speed, angle)` order and
  flip drawn swerve vectors 180° for negative wheel speeds in both blue- and
  red-alliance views (the newly added `struct:SwerveModuleVelocity[]` uses the
  same decoding and rendering).
- **Narrow field-card legend overflow.** Multi-member overlay card legends now
  ellipsize to the card width instead of overflowing on `90x20` terminals.
- **ANSI escape and control-character sanitization.** Rendered NT topic names,
  values, schemas, diagnostics, and toasts now strip terminal escape sequences
  and control characters so malformed strings cannot corrupt your display.

## [0.9.2] - 2026-11-21

### Added

- **One-command installation & `PATH` setup (`scripts/install.ps1`, `scripts/install.sh`).**
  Pit laptops on Windows, macOS, and Linux can install the latest release
  with a single PowerShell or `curl | sh` command, verify `SHA256SUMS.txt`,
  and immediately run `riont` from any new terminal. See `README.md` for
  both quick and manual install steps.
- **Standalone field geometry.** Built-in season maps (`2026-rebuilt`, etc.)
  are now embedded in the binary so globally installed `riont` renders full
  field obstacles regardless of the current working directory.

### Fixed

- **Windows release `.zip` archive is now a real ZIP.** Previously, the
  Windows release workflow invoked MSYS2 GNU `tar -a`, which emitted an
  uncompressed `.tar` file named `.zip` that Windows Explorer reported as
  empty and could not extract. Release archives are now built and verified
  cross-platform via `scripts/package.py` (including Windows
  `Expand-Archive` extraction checks).
- **Windows release `riont.exe` statically links the C runtime.** Clean
  Windows machines no longer require the Microsoft Visual C++
  Redistributable to run `riont`.

## [0.9.1] - 2026-11-19

### Added

- **Collapse any field card into a compact numeric card (`v`).** Press `v`
  on a hovered field card (or inside the enlarged `f` field view) to switch
  between the braille field map and a regular compact numeric card showing its
  coordinates — and press `v` again to expand it back. `Field: Toggle Pose
  View on Active Card` in the command palette now works both ways too, and
  collapsed topics persist in `config.json` (`field.disable_pose_topics`).

### Fixed

- **Field visualization robot heading now matches WPILib / AdvantageScope.**
  Previously, headings were rotated 90° clockwise (`0°` pointed north, `90°`
  pointed east, `180°` pointed south) because `(sin θ, cos θ)` was used
  instead of `(cos θ, sin θ)`. Headings now point east at `0°` (toward the red
  alliance wall), north at `90°`, west at `180°`, and south at `-90°`, with
  matching swerve module vectors and red-alliance mirroring (`π − θ`).

## [0.9.0] - 2026-11-19

### Added

- **Top-right HUD preset bar (`[1]`–`[9]`).** Numbered preset slots now
  live directly in the top-right HUD, hiding inactive slot names to stay
  compact while expanding `[N:name]` when loaded or hovered (`*` marks a
  modified watchlist). Press `p` to focus the preset bar (`j`/`k` move,
  `Space` saves or overwrites on a single screen with an optional name and
  dynamic screen-width length indicator, `Enter` loads, `r` renames, `x`
  clears, `Esc`/`p`/`Tab` returns).
- **Bottom hint bar now advertises `u restore`** (plus `1-9/p presets`)
  alongside focused preset-bar controls when `p` is active.

### Changed

- **HUD title is wrapped in dimmed brackets (`[RIONT vX.Y.Z]`)** aligned at
  column 0 with the topic tree's left border, matching the bracketed status
  and runtime pills to its right.
- **HUD link state: `CONNECTED`, no `COMM` label, animated `DISCONNECTED`.**
  The connected status pill now reads `CONNECTED (address)` (replacing
  `ONLINE`), and offline links show a red `DISCONNECTED` whose dots march
  0→3 and repeat while RIONT retries — every offline frame is an attempt in
  flight, so the header never sits frozen on an unreachable robot. The
  `(attempt N — cause)` detail is gone: the attempt count and the failure
  cause were noise at HUD scale, leaving the address RIONT is hammering as
  the only detail.
- **Inspector dock title shortened from `INSPECTOR` to `INSPECT`.**
- **Release asset names drop the rustc `unknown` vendor field:**
  `riont-<version>-x86_64-linux-gnu.tar.gz` instead of
  `x86_64-unknown-linux-gnu`. Windows (`pc-windows-msvc`) and macOS
  (`apple-darwin`) names are unchanged.
- **`riont-nt4`'s `NtUpdate` no longer carries display payloads** (see
  Removed). Anything else pinned to the engine crate by tag needs the
  matching bump.

### Removed

- **The HUD's robot-code indicator (`CODE: RUNNING/STOPPED`).** The link
  state and RUNTIME are the HUD's job; the code-alive heuristic needed two
  freshness windows (value frames + RTT echo) and a red alarm that never
  changed an operator's action. The header is now `CONNECTED`/`DISCONNECTED`
  plus `RUNTIME`. The dead plumbing went with it: `NtUpdate::Connecting`
  drops its `target`/`attempt` fields, `NtUpdate::Disconnected` drops its
  reason, and `NtUpdate::Rtt` is gone (the RTT still feeds the internal
  clock offset for clock-synced publishes).
- **The disconnect toast.** A dropped link is routine for a tool that
  auto-reconnects forever, so an `[ERROR] disconnected (…)` toast fired on
  every blip and evicted useful toasts. The animated `DISCONNECTED` is the
  whole operator-facing signal. The cause is no longer reported to the UI
  at all — it is written to the client's debug log (`RIONT_DEBUG=1`), so a
  "why won't it connect" investigation needs that switch.

### Fixed

- **Topic Hz rates are now continuous (0.1 Hz resolution) and drop to `0.0 Hz`
  when updates stop.** Previously, rates counted samples in a fixed 2 s window
  (`n / 2.0`) and only pruned on new updates — locking readouts to coarse
  `0.5 Hz` steps and leaving static topics stuck at `0.5 Hz` (or active streams
  frozen at their last rate) indefinitely. Rates now measure actual update
  intervals (using NT4 server timestamps when consistent with arrival time),
  track slow topics down to `0.1 Hz`, decay smoothly to `0.0 Hz` when updates
  stop, and no longer double-count live-edit read-back confirmations.
- **RUNTIME no longer creeps forward while a link is down.** Freezing the
  counter at the value the session reached is now idempotent. Repeated
  offline reports (a retry loop, or a second failure reason after a live
  session) used to recompute the freeze, walking the counter forward and
  showing a session longer than it ever lasted.

## [0.8.0] - 2026-09-10

### Added

- **Swerve module vectors on the field card.** When the robot publishes
  a `struct:SwerveModuleStates` topic, field cards draw each module's
  vector from the footprint corner: direction = steer angle relative to
  the robot heading, length proportional to wheel speed. Drawn when
  exactly one such topic exists — zero or several, and nothing is drawn
  (RIONT never guesses which to trust). Skipped on cards too small to
  read.
- **Struct decoding expansion.** `struct:ChassisSpeeds` (vx, vy, omega),
  `struct:Twist2d` (dx, dy, dtheta) and `struct:SwerveModuleStates`
  (per-module angle + speed) now render as named fields instead of
  `<N bytes>`, alongside the existing `struct:Pose2d` decoder. Malformed
  payloads degrade to the raw-bytes display.
- **Undecoded struct topics are readable in the inspector dock.** Topics
  typed `struct:…` that RIONT cannot decode (a custom WPILib struct, not
  Pose2d) used to show only `<N bytes>`. The dock now also lists the
  robot's advertised `structSchema` flattened to its leaf fields (name
  + type, in declaration order) and a hex view of the raw bytes — 8 per
  row with byte offsets, first 64 bytes — so a payload can be checked
  against the robot's struct definition on the bench. A malformed or
  missing schema falls back to the raw string; decoded structs keep
  their plain value display.

- **Watchlist groups folder pins into their own columns.** Pinning two
  folders (e.g. `LeftShooterHead` and `RightShooterHead`) no longer
  jumbles their cards together: each folder's cards live in their own
  column under a muted `─ Folder (n) ─` header, where n is the live
  topic count (grows as the robot publishes new topics under the
  folder). A folder bigger than one column continues in the next with
  its header repeated. Columns beyond the pane width — long loose-pin
  lists too — scroll horizontally with h/l (the old hard 3-column cap
  with its clipped tail is gone). Explicitly pinned single topics keep
  the fill-to-brim packing (no header).

### Fixed

- **Red-alliance field view mirrors the robot heading.** The mirrored
  view flipped the robot's POSITION but not its heading, so red-view
  operators saw the robot facing the wrong way. Red view at heading θ
  now renders exactly like blue view at −θ.

- **Crashes leave evidence behind instead of vanishing.** When RIONT
  panicked on a double-clicked Windows launch, the console closed with
  the panic message and the crash was undiagnosable. Panics are now
  appended to `riont-debug.log` (next to the session logs the NT4
  engine already writes) with the message, source location and a
  backtrace, then still printed to stderr as before.
- **Watchlist folder columns no longer overflow with long array
  values.** A folder whose cards hold long arrays (values that wrap at
  narrow widths) had its cards height-measured at a wider width than
  the columns actually render at, so more cards were packed into a
  column than fit and the bottom cards were cut off. Card heights are
  now measured at the width the columns really render at (the packing
  iterates until the column count and the measurement agree), so every
  card in a column fits.
- **The watchlist scrolls vertically to follow the cursor.** With more
  pinned cards than fit in three columns, the overflow was appended to
  the last column and silently clipped while j/k kept moving the cursor
  down into the invisible region — pinned cards were never visible
  again. The cursor's column now scrolls so the active card is always
  on screen (the vertical counterpart of the existing column scroll);
  entering a different column with h/l restarts from its top.

### Changed

- **The robot on field cards is now drawn as a rectangle with a center
  orientation arrow** (was: a triangle). The arrow stays inside the
  footprint — center to the front-edge midpoint with a small folding
  head. The footprint size is configurable — `field.robot_length_m` /
  `field.robot_width_m` in `~/.config/riont/config.json` (defaults
  0.9 × 0.9 m; include bumpers if you want the true footprint). Small
  cards draw an adaptive compact glyph: the full rectangle+arrow needs
  ~8 braille dots of footprint to read; below that RIONT steps down to
  rect+tick, then to a chevron, always keeping position and heading
  accurate.

### Fixed

- **CODE no longer reads STOPPED while the robot code is running.** The
  old heuristic called code "stopped" whenever no topic value changed
  for 500 ms — but NT4 pushes only CHANGED values, so a running robot
  with static telemetry (parked arm, idle on the bench) was reported
  STOPPED against a green Driver Station. CODE now also treats the
  robot's ntcore server answering RIONT's 1-second RTT ping as proof
  the robot program is alive; STOPPED now requires both quiet frames
  AND a dead ping. Field-verified failure: connected over USB tether,
  Driver Station green, RIONT insisting CODE: STOPPED for the whole
  session.
- **The last-connected target is persisted, not the launch target.**
  Every successful connect wrote the CLI launch target to config.json,
  so after using the connection picker the next launch silently went
  back to a stale address (observed: RIONT re-trying a closed
  simulation after the operator had moved to the robot over USB).
- **The HUD names the target it is retrying while offline.**
  DISCONNECTED / RECONNECTING now show the address, so a stale target
  is visible at a glance instead of reading like a ghost connection.
- **RUNTIME counter no longer freezes after a reconnect.** The old
  uptime (derived from a monotonic maximum of robot timestamps) could
  never recover once a reconnecting robot's clock restarted below it.
  The HUD now measures RUNTIME locally — how long the current connection
  has been up. It freezes on disconnect and restarts from zero on
  reconnect, including after a robot-code restart.
- **Edits now update the displayed value.** The NT4 server never sends a
  client's own publish back to it, so the tree and inspector kept showing
  the pre-edit value even though the write landed on the robot. RIONT now
  applies the edit locally (local echo) the moment it publishes.
- **Edits are verified by read-back.** After every publish RIONT opens a
  short-lived second NT4 connection and reads the topic back — the
  robot's ntcore instance IS the server, so a matching read-back proves
  the robot accepted the write. A confirmed edit stays silent; if the
  robot reads back a different value or nothing at all within 3 s, a
  `[WARN]` toast says the edit was not confirmed. A disconnect during
  the window reports nothing.

### Changed

- Zero-warning policy documented: RIONT must not be committed if the
  build emits warnings (see CONTRIBUTING.md / AGENTS.md). Two latent
  warnings in the nt4 engine fixed.

## [0.7.4] - 2026-09-07

### Fixed

- **NT4 engine: publish-during-connect livelock.** A write arriving
  during the connect handshake aborted it and was re-queued — and the
  re-queued write interrupted the next handshake too, an infinite
  reconnect churn in which no write ever landed. Connect-phase writes
  are now buffered and flushed once the session is up.
- **Pubuids no longer reset per session.** The server keys publishers
  by (client name, pubuid): a reconnecting client re-publishing
  pubuid 1 was ignored as a duplicate.
- The debug log appends across sessions and records each session's end
  reason (reconnect churn was invisible before).

## [0.7.3] - 2026-09-07

### Fixed

- **NT4 engine: publishes are now robust against connect-time races.**
  Includes: the debug log now appends across sessions (reconnects no
  longer wipe the log) and the session end reason is recorded.
  A lost publish *declare* was never re-sent, so every value frame from
  an undeclared publisher was dropped by the server regardless of
  timestamp. Retransmissions now re-declare the publisher alongside
  each re-encoded value frame.

## [0.7.2] - 2026-09-07

### Fixed

- **NT4 engine: publishes are now robust against connect-time races.**
  Includes: the debug log now appends across sessions (reconnects no
  longer wipe the log) and the session end reason is recorded.
  Three compounding drop causes fixed: publishes before clock sync
  carried timestamp 0 (servers drop those); retransmissions resent the
  same frozen frame forever; and a lost publish *declare* was never
  re-sent, so every value frame from an undeclared publisher was
  dropped. Retransmissions now re-declare the publisher and re-encode
  the value with the current timestamp — writes land within ~300 ms of
  connect regardless of timing.

## [0.7.1] - 2026-09-07

### Fixed

- **NT4 engine: writes within the first second after connecting were
  silently dropped.** A publish before clock sync carries timestamp 0,
  which ntcore servers ignore — the client then reported "no
  round-trip; robot did not confirm". The engine now requests clock
  sync immediately at connect, so every publish carries a real
  timestamp. — the client then reported "no
  round-trip; robot did not confirm". The engine now requests clock
  sync immediately at connect, so every publish carries a real
  timestamp.

## [0.7.0] - 2026-09-06

### Added

- **Engine crates**: RIONT restructured as a Cargo workspace —
  `riont-nt4` (NT4 protocol client), `riont-store` (topic store + pose
  classification) and `riont-field` (field maps + geometry) are now
  reusable, product-agnostic crates. The SSH robot-code restart moved out
  of the client into the app (`src/ops.rs`). Other projects can depend on
  the engine by git tag (see CONTRIBUTING.md).
- MIT `LICENSE` (matching the licensing of other common FRC tools).
- Screenshots in the README (connected session, enlarged field view,
  command palette), with `scripts/screenshot.py` to regenerate them;
  `CONTRIBUTING.md` now holds the build/architecture/protocol/testing
  details.

### Changed

- **2026-rebuilt is the default field map** (was 2025-reefscape). Cycle
  order is unchanged: 2024 → 2025 → 2026 → wrap.
- README restructured: features + keymap up front, screenshots as the
  visual record, concise usage; build/testing/architecture details moved
  to CONTRIBUTING.md.

### Fixed

- A minimal `config.json` (e.g. the README example) no longer fails to
  parse: `field.length_m` / `width_m` now fall back to the season
  defaults instead of invalidating the whole config.

## [0.6.0] - 2026-09-06

### Added

- **CI**: GitHub Actions on every push/PR — rustfmt + clippy (warnings
  are errors), `cargo test` on Windows/Linux/macOS, and the end-to-end
  contract harness on Linux (`.github/workflows/ci.yml`).
- **Release binaries**: pushing a `v*` tag builds Windows/Linux/macOS
  packages (Intel + Apple Silicon) and attaches them to the GitHub
  release, so teammates don't need a Rust toolchain
  (`.github/workflows/release.yml`) — ROADMAP item 9.
- **`scripts/release.sh`**: cuts a release from the changelog's
  `## [Unreleased]` section (rotate, bump, tag) — one command.
- `RIONT_CONFIG` environment variable: run RIONT against an alternate
  `config.json` path — hermetic test runs and portable installs. The
  end-to-end harness uses it so tests never touch your real config.

### Changed

- Test pyramid overhaul (for agents and humans):
  - 42 new in-process Rust tests (`cargo test`, src/tests_tui.rs) render
    the real UI into a TestBackend and assert on keystrokes → state →
    buffer in milliseconds — no subprocess, no network, no sleeps.
  - `test/harness.py` rewritten as a contract harness: every check now
    synchronizes by polling for the expected state (no fixed sleeps),
    asserts on cross-process contracts (server-received values, HUD state
    transitions, config side effects) instead of exact UI wording, and
    fails fast with a full-screen dump on the first failure. A full run
    dropped from minutes to ~11 s and no longer breaks when UI copy is
    reworded.

### Changed

- **Versioning workflow**: versions identify releases, not commits.
  Per-commit version bumps are replaced by `[Unreleased]` changelog
  bullets; the version moves exactly once per release, via
  `scripts/release.sh`. Codebase is now rustfmt-clean and clippy-clean
  (warnings denied in CI).

## [0.5.5] - 2026-09-06

### Added

- `ROADMAP.md` — mission, non-goals, and prioritized features. Records
  what RIONT is (fast NT navigation and topic viewing) and what it
  deliberately is not, so scope creep is prevented rather than debated.

## [0.5.4] - 2026-09-05

### Added

- `version-release` agent skill (`.agents/skills/version-release/`) — a
  step-by-step walkthrough of the versioning procedure; AGENTS.md remains
  the policy source.

## [0.5.3] - 2026-09-05

### Changed

- README rewrite: the layout is described in plain terms (no panel
  percentage arithmetic); the ASCII mockup matches the real UI.

## [0.5.2] - 2026-09-05

### Added

- `CHANGELOG.md` — release history at a glance, maintained per the
  versioning procedure in `AGENTS.md`.

## [0.5.1] - 2026-09-05

### Fixed

- HUD disconnect reasons are humanized: raw OS error strings ("…d it.
  (os error 10061)") are mapped to short labels (connection refused,
  timed out, host unreachable, …). The full error still reaches toasts;
  the HUD renders the state keyword plus a quiet dim attempt/cause line.

## [0.5.0] - 2026-09-05

### Added

- Overlay groups: several pose topics can share ONE composite field card
  (`o` on a hovered field card toggles membership, persisted in config).
  Per-member marker colors + legend, per-member trails, and a full
  member legend with live x/y/theta in the enlarged view.
- Composite cards collapse into a single Tab stop; `x` unpins the whole
  group with the previous view stashed in the `u` undo slot.

## [0.4.1] - 2026-09-05

### Fixed

- Sticky pose cards: pose sources that publish empty arrays between
  estimates (Limelight with no target) no longer flicker the field card
  on/off. Empty estimates render the field without the robot marker;
  the enlarged view shows "no pose estimate".

## [0.4.0] - 2026-09-05

### Added

- A lone field card expands to the entire watchlist canvas (shrinks
  back when other topics are pinned).
- Enlarged field view: `f` on a hovered field card opens a
  near-fullscreen field popup with a live x/y/theta readout; the same
  key closes it.

## [0.3.2] - 2026-09-05

### Fixed

- Field card canvas is centered on the wall union bbox — the perimeter
  was invisible because wall rects overshoot the nominal field extents
  and Canvas drops segments with out-of-bounds endpoints.

## [0.3.1] - 2026-09-05

### Fixed

- Alliance half tinting (blue/red) on field cards; removed redundant
  side text labels. Robot color follows `FMSInfo/IsRedAlliance`
  (neutral cyan when absent).

## [0.3.0] - 2026-09-05

### Added

- Field visualization: pose topics render as braille field cards (walls,
  robot triangle, trail). Conservative auto-detection (exact Limelight
  pose names, exact `struct:Pose2d`); manual force-pose opt-in for
  ambiguous topics; `struct:Pose2d` decoding end to end.
- Programmatic field maps: `scripts/fetch_field.py` converts Choreo's
  official vector field SVGs to RIONT field JSON (2026 Rebuilt shipped);
  field maps load from `fields/<map>.json` or `config.json walls_file`.
- Watchlist persistence (`last_view`) and one-level undo (`u`) for
  preset loads / Clear All.
- HUD shows disconnect reason + retry attempt count.
- Config reload on `$EDITOR` exit; corrupt-config backup guard.

### Changed

- Input: `j`/`k` are typeable in Search/Palette/Connect; Ctrl-C cancels
  text entry like Esc; tree Enter edits topic rows.
- Honest feedback: offline publishes warn "queued" instead of claiming
  "published"; glob unpins and preset loads report true card counts.
- Severity-scaled toast TTLs; search matches stored by name (no stale
  indices); inspector dock mirrors the effective active topic.

### Fixed

- Removed bare-digit quick-connect in the Connection Picker (it
  hijacked the first keystroke of typed IPs).

## [0.2.0] - 2026-09-03

### Added

- Two-zone dashboard layout: Topic Tree + Inspector Dock (35%) and
  Watchlist Canvas (65%) with height-first card packing under a
  Driver-Station style HUD.
- Fuzzy search (`/`), command palette (`:`), connection picker (`c`),
  workspace presets (`1-9`), inline value editing (`e`).
- NT4 client: subscribe-all, clock-synced publishes, auto-reconnect,
  SSH robot-code restart.
