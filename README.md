<div align="center">

<!-- readme-gen:start:hero -->
<img src="https://capsule-render.vercel.app/api?type=waving&color=gradient&customColorList=0,1&height=200&text=RIoNT&fontSize=64&fontAlignY=35&desc=Robot%20Inspection%20Over%20Network%20Tables%20%E2%80%94%20Fast%20NT4%20TUI%20%26%20CLI%20for%20FRC&descAlignY=58&fontColor=ffffff" alt="RIoNT — Robot Inspection Over Network Tables" width="100%" />
<!-- readme-gen:end:hero -->

<!-- readme-gen:start:badges -->

[![CI](https://img.shields.io/github/actions/workflow/status/lukalyc/RIoNT/ci.yml?branch=master&style=flat-square&label=CI)](https://github.com/lukalyc/RIoNT/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/lukalyc/RIoNT?style=flat-square&label=version&color=3B82F6)](https://github.com/lukalyc/RIoNT/releases/latest)
[![License: MIT](https://img.shields.io/github/license/lukalyc/RIoNT?style=flat-square)](#license)
[![Agent Skills](https://img.shields.io/badge/Agent_Skills-compatible-1b1b19?style=flat-square)](#install-the-ai-agent-skill)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux%20x86__64%2FARM64-4B5563?style=flat-square)](#quick-start)
[![Stars](https://img.shields.io/github/stars/lukalyc/RIoNT?style=flat-square)](https://github.com/lukalyc/RIoNT/stargazers)

<!-- readme-gen:end:badges -->

<!-- readme-gen:start:tech-stack -->
<img src="https://skillicons.dev/icons?i=rust,py&theme=dark" alt="Built with Rust and Python" />
<!-- readme-gen:end:tech-stack -->

**[Install](#quick-start)** · **[AI Agent Skill](#install-the-ai-agent-skill)** · **[Usage](#usage)** · **[Keymap](#keymap)** · **[Field View](#field-visualization)** · **[Settings](#settings--persistence)** · **[Headless CLI](#headless-cli)** · **[Architecture](#architecture)** · **[Releases](https://github.com/lukalyc/RIoNT/releases/latest)** · **[Changelog](CHANGELOG.md)** · **[License](#license)**

</div>

<!-- readme-gen:start:hook -->
RIONT (pronounced "RINT") is a keyboard-first NetworkTables (NT4/NT4.1) terminal dashboard and read-only headless CLI for FRC, built in Rust with `ratatui` (with optional additive mouse support). It connects to both **roboRIO (WPILib 2026 & prior)** and **Systemcore (WPILib 2027+)** with zero mode switching, giving pit crews instant topic inspection and AI coding agents structured JSON telemetry.

![RIONT connected to a robot](docs/screenshot-main.png)

<img src="https://capsule-render.vercel.app/api?type=rect&color=gradient&customColorList=0,1&height=2" alt="" width="100%" />
<!-- readme-gen:end:hook -->

<!-- readme-gen:start:quick-start -->
## Quick Start

Install the binary, connect to your robot or sim, and optionally wire up the built-in AI Agent Skill — no Rust toolchain required.

### 1. Install RIONT

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/lukalyc/RIoNT/master/scripts/install.ps1 | iex
```

**macOS / Linux:**

```sh
curl -fsSL https://raw.githubusercontent.com/lukalyc/RIoNT/master/scripts/install.sh | sh
```

The installer downloads the latest release from [GitHub Releases](https://github.com/lukalyc/RIoNT/releases/latest), verifies its SHA256 checksum, installs `riont` (`%LOCALAPPDATA%\riont\bin` on Windows; `~/.local/bin` on macOS/Linux), and adds it to your `PATH` (no admin/sudo required).

Open a **new** terminal and verify:

```sh
riont --version
riont
```

<details>
<summary>Manual install from GitHub Releases (Windows, macOS, Linux x86_64 &amp; ARM64)</summary>

Download the matching archive from [GitHub Releases](https://github.com/lukalyc/RIoNT/releases/latest):

- **Windows** (`riont-<version>-x86_64-pc-windows-msvc.zip`):
  1. Right-click the `.zip` file → **Extract All...**.
  2. Move `riont.exe` into `%LOCALAPPDATA%\riont\bin` (create the folder if needed).
  3. Press `Win`, search **Edit environment variables for your account**, select **Path** under *User variables* → **Edit** → **New**, and add `%LOCALAPPDATA%\riont\bin` → **OK**.
  4. Open a **new** terminal (Windows Terminal, PowerShell, or Command Prompt) and run `riont`.
- **macOS** (`riont-<version>-aarch64-apple-darwin.tar.gz` for Apple Silicon, or `riont-<version>-x86_64-apple-darwin.tar.gz` for Intel):
  ```sh
  tar -xzf ~/Downloads/riont-*-apple-darwin.tar.gz
  mkdir -p ~/.local/bin
  mv riont-*/riont ~/.local/bin/riont
  chmod +x ~/.local/bin/riont
  xattr -d com.apple.quarantine ~/.local/bin/riont 2>/dev/null || true
  grep -qF '$HOME/.local/bin' ~/.zshrc 2>/dev/null || echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
  ```
  Open a **new** Terminal window and run `riont`.
- **Linux x86_64** (`riont-<version>-x86_64-linux-gnu.tar.gz`):
  ```sh
  tar -xzf ~/Downloads/riont-*-x86_64-linux-gnu.tar.gz
  install -Dm755 riont-*/riont ~/.local/bin/riont
  ```
- **Linux ARM64** (`riont-<version>-aarch64-linux-gnu.tar.gz`, glibc 2.35+ — Raspberry Pi OS Bookworm 64-bit, Jetson Orin JetPack 6, ARM laptops):
  ```sh
  tar -xzf ~/Downloads/riont-*-aarch64-linux-gnu.tar.gz
  install -Dm755 riont-*/riont ~/.local/bin/riont
  ```
  `install.sh` auto-detects `aarch64`/`arm64` (prebuilt ARM64 binaries begin after `v0.9.2`). For either Linux archive, if `~/.local/bin` is not already on your `PATH`, add `export PATH="$HOME/.local/bin:$PATH"` to `~/.bashrc` (or your shell profile), then open a **new** terminal and run `riont`.

</details>

<details>
<summary>Update, uninstall &amp; build from source</summary>

- **Update:** re-run the quick install command above.
- **Uninstall:** delete `%LOCALAPPDATA%\riont\bin\riont.exe` (Windows) or `~/.local/bin/riont` (macOS/Linux).
- **From source (requires Rust):** `cargo install --git https://github.com/lukalyc/RIoNT.git` (or see [CONTRIBUTING.md](CONTRIBUTING.md)).

</details>

### 2. Connect to a robot or simulation

```sh
riont 9986            # roboRIO team number -> 10.99.86.2 (TCP 5810)
riont robot.local     # Systemcore mDNS hostname
riont 172.22.11.2     # roboRIO USB tether
riont 127.0.0.1       # robot simulation
```

See [Usage](#usage) for Systemcore USB-C, Wi-Fi AP, and `:6810` System Server targets.

### Install the AI Agent Skill

RIONT embeds [`skills/riont/SKILL.md`](skills/riont/SKILL.md), teaching AI coding agents how to use the read-only headless CLI across both roboRIO (WPILib 2026 & prior) and Systemcore (WPILib 2027+), including `Telemetry`/`Tunables`/`DriverStation`/`Selectable` conventions and raw coordinate origins:

```sh
riont skill install                                # interactive: current dir, global, or custom
riont skill install --project -y                   # install into current directory
riont skill install --global --agent claude -y     # agents|claude|codex|cursor|gemini|antigravity|all
riont skill install --dir <path> --dry-run         # preview custom-directory install
riont skill print                                  # print embedded SKILL.md
riont skill status                                 # check installed / outdated / modified state
riont skill uninstall                              # cleanly remove installed skill
```

Interactive `riont skill install` walks through choosing the current directory (warning and asking for confirmation if `.agents` does not exist), global agent directories, or a custom directory path. RIONT tracks file integrity (`installed` / `outdated` / `modified`) and refuses to overwrite local edits unless `--force` is passed.
<!-- readme-gen:end:quick-start -->

<!-- readme-gen:start:features -->
## Features

Built for fast topic inspection in the pit and structured telemetry in scripts.

<table>
<tr>
<td width="50%" valign="top">

**Topic Tree & Inspector**<br />
Live NT4 tree with folder counts, glob-pin markers, optional hiding of internal topics (`/.schema/*`, `.type`), `INSPECT` dock, dynamic `/.schema/struct:*` decoding, and `i` full-value/JSON/hex modal with `y` copy.

</td>
<td width="50%" valign="top">

**Watchlist & Presets**<br />
Pin topics or subtrees, reorder (`J`/`K`), reveal in tree (`r`), persist `last_view`, and switch numbered workspace slots (`1`–`9`) with undo (`u`).

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Field Visualization & Swerve**<br />
Braille maps for `Pose2d`, `Pose3d` (with `z`), `Pose2d[]`, Limelight, `.type`-gated `Field2d` (incl. 1-element `Pose2d[]`), swerve vectors, overlays (`o`), and alliance tinting.

</td>
<td width="50%" valign="top">

**Dual roboRIO & Systemcore**<br />
Zero-mode-switch support for WPILib 2026 & prior and 2027+ (`:6810`, `<team>:<port>`, `Telemetry`/`Tunables`/`DriverStation`/`Selectable`, 11 built-in 2027 schemas, auto SSH restart).

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Inline Editing & Choosers**<br />
Full-precision pre-fill (untouched `Enter` is a no-op), boolean shorthands, cursor editing in modals, `String Chooser` & `Selectable` pickers, robust `/Tunables` edits, and `mutable: false` read-only guards.

</td>
<td width="50%" valign="top">

**Headless CLI & Agent Skill**<br />
Strictly read-only JSON/NDJSON CLI (`status`, `tree`, `ls`, `get`, `watch`, `choosers`, `schema`) plus embedded `SKILL.md` (`riont skill`) for AI coding agents.

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Settings Table & 16 Themes**<br />
Interactive Settings Table (`,`), live-preview Theme Picker (`Theme: Select Theme`), 16 built-in themes (dark, colorblind-safe, retro/neon, light) with OSC 11/111 sync, `#RRGGBB` overrides, and opt-out mouse (`ui.mouse: false`).

</td>
<td width="50%" valign="top">

**Resilient NT4.1 Networking**<br />
NT 4.1 negotiation with NT 4.0 fallback, active dead-link detection, reconnect stale-topic reconciliation, ANSI/control-character sanitization, and 5 prebuilt platform archives.

</td>
</tr>
</table>
<!-- readme-gen:end:features -->

## Usage

```sh
riont 9986            # roboRIO team number -> 10.99.86.2 (TCP 5810)
riont 9986:6810       # Systemcore team target on System Server port (TCP 6810)
riont 172.22.11.2     # roboRIO USB tether (TCP 5810)
riont robot.local     # Systemcore mDNS hostname (TCP 5810; :6810 for System Server)
riont 172.26.0.1      # Systemcore USB-C on Windows (172.27.0.1 on macOS/Linux)
riont 172.30.0.1      # Systemcore Wi-Fi AP
riont 127.0.0.1:5810  # explicit host:port (e.g. robot simulation)
riont                 # last successfully connected target, else 172.22.11.2
```

Connects on TCP `5810` by default (NT4 WebSocket; or TCP `6810` for Systemcore
System Server, shown as `:6810` in the HUD) and auto-reconnects forever. The
last successfully connected target is remembered and reused by a bare `riont`
launch. Retarget mid-session with `c` — new configs seed `saved_targets` with
Systemcore presets (`robot.local`, OS-aware USB-C `172.26.0.1` on Windows /
`172.27.0.1` on macOS/Linux, and Wi-Fi AP `172.30.0.1`) alongside `Simulation`
and `roboRIO USB` (existing `config.json` files keep their saved targets untouched),
and both the Connection Picker and Remove Target picker scroll with `g`/`G`
jumps.

On WPILib 2027+ (Systemcore), RIONT automatically handles `Telemetry`,
`Tunables` (editing `<path>/value` writes `<path>/tune` as `retained: true`
using `value`'s type hint), `DriverStation` / `ControlWord`, and `Selectable`
choosers (root-only `[chooser]` badge; `selected/value` active, `selected/tune`
retained write) with no mode flag required.

## Keymap

| Key | Tree | Watchlist |
| --- | --- | --- |
| `j` `k` / up-down | move | move row |
| `h` `l` / left-right | toggle folder fold | move card |
| `g` / `G` | top / bottom | first / last card |
| `Space` | pin topic to watchlist (dir = whole subtree) | unpin active card |
| `x` | — | dismiss active card |
| `i` | full-value inspector modal (scroll, `y` copy, `i`/`Esc`/`q`/`Ctrl-C` close) | same |
| `J` / `K` | — | reorder pinned cards / groups |
| `r` | — | reveal active card's topic in tree |
| `f` | — | enlarged field view (toggle) on a hovered field card |
| `v` | — | toggle pose card between field map and compact numeric card |
| `o` | — | overlay: merge field cards into one composite field |
| `e` / `Enter` | edit value (bool/int/double/string, or robust `/Tunables` `<path>/value` → `<path>/tune`) or open `SendableChooser` / `Selectable` picker (`e` also works on chooser folders; `Enter` on folders still folds) | edit active card or open `SendableChooser` / `Selectable` picker |
| `Tab` | → watchlist | → tree |
| `/` | fuzzy search; `Space` pins a match, `Enter` jumps to it | |
| `c` | connection picker | |
| `,` | settings table (theme, splits, mouse, field, navigation, system) | |
| `:` / `Ctrl-P` | command palette | |
| `1`-`9` | load workspace preset slot `1`–`9` | |
| `p` | focus top-right preset bar (`h`/`j`/`Left` and `l`/`k`/`Right` move, `Space` save/overwrite, `Enter` load or save if empty, `r` rename, `x` clear, `Esc` back) | |
| `u` | restore previous watchlist (undo a preset load / clear) | same |
| `Ctrl-L` | force full terminal clear/redraw (normal mode) | same |
| `q` | quit | |
| `Ctrl-C` | closes active modal/overlay (only quits from main normal mode) | same |

Inline edits pre-fill the topic's full precision (pressing `Enter` untouched is a no-op) and accept boolean shorthands (`t`/`f`, `1`/`0`, `on`/`off`, `yes`/`no`). Robust `/Tunables` `<path>/value` entries transparently publish to `<path>/tune` as `retained: true` using `value`'s type hint, and topics flagged `mutable: false` refuse edits with a `read-only` inspector flag, dim tree tag, and warning toast. All modal text inputs support cursor editing (`Left`/`Right`/`Home`/`End`, `Delete`, `Ctrl-A`/`E`/`U`/`K`/`W`), and `Ctrl-C` cancels any modal without quitting. In the `i` full-value inspector, scroll with `j`/`k`, `PgUp`/`PgDn`, or `g`/`G`, press `y` to copy the raw value, and close with `i`, `Esc`, `q`, or `Ctrl-C`.

Mouse support is additive and enabled by default: click the tree or watchlist panes, topic rows (or `[+]` / focused directories to fold), watchlist cards, and top-right `[1]`–`[9]` preset pills; scroll with the wheel; and click outside any modal to dismiss it. Hold `Shift` (or `Option` on macOS) and drag to copy text in your terminal — or set `"mouse": false` under `"ui"` in `config.json` to disable mouse capture completely.

## Screenshots

Enlarged field view (`f` on a field card) — the robot's live pose over the
season map:

![RIONT enlarged field view](docs/screenshot-field.png)

Command palette (`:`) — a fuzzy action runner over every command:

![RIONT command palette](docs/screenshot-palette.png)

## Field Visualization

A pinned topic whose value is a robot pose renders as a braille top-down
field with a live robot marker and a pose trail. The robot is drawn as a
rectangle footprint with a center orientation arrow (inside the frame);
the footprint size comes from `config.json` (`field.robot_length_m` /
`field.robot_width_m`, meters, defaults 0.9 × 0.9).

- **Auto-detected, conservatively:** exact Limelight pose topics
  (`botpose`, `botpose_wpiblue`, `botpose_wpired`, `botpose_orb_*`, any
  camera prefix), WPILib `struct:Pose2d`, `struct:Pose3d` (also showing
  elevation `z` in `INSPECT`, collapsed numeric cards, and the enlarged field view),
  `struct:Pose2d[]` (rendered as compact dots when more than 8 poses, without
  swerve vectors), and `Field2d` `<prefix>/Robot` poses **only** when
  `<prefix>/.type == "Field2d"` is advertised (including 1-element `Pose2d[]`
  `Field2d/Robot` trails, swerve vectors, and readouts). Lookalikes — target
  poses, arbitrary `double[6]` arrays — stay ordinary value cards.
- **Swerve, chassis & WPILib 2027 structs:** decodes `struct:SwerveModuleState[]`
  and `struct:SwerveModuleVelocity[]` in WPILib's speed-first `(speed, angle)`
  order and renders signed wheel vectors (flipped 180° for negative speeds in
  both blue- and red-alliance views), alongside `struct:ChassisSpeeds` /
  `struct:ChassisVelocities`, `struct:Twist2d`, and 11 built-in WPILib 2027
  struct schemas (`ControlWord`, `ChassisVelocities`, `SwerveModuleVelocity`,
  accelerations, and samples).
- **Dynamic WPILib struct decoding:** schemas advertised on
  `/.schema/struct:*` topics decode binary payloads into named `field = value`
  rows in `INSPECT` (and the `i` modal, with extended hex dumps up to 4,096
  bytes), falling back to schema leaves and raw hex when a schema is missing
  or undecodable.
- **Manual toggle (`v` / palette):** press `v` on any hovered pose card (or
  inside the enlarged `f` field view) to collapse it into a compact
  numeric card — and press `v` again to expand it back. The palette command
  `Field: Toggle Pose View on Active Card` also collapses auto-detected pose
  cards or forces a field card on a lookalike topic (saved in
  `field.disable_pose_topics` / `field.force_pose_topics`).
- **Overlay groups:** `o` on a field card merges it with other overlaid
  field cards into ONE composite card — compare odometry against a vision
  estimate on a single field, with a per-topic legend. `o` again unmerges.
- **Coordinate origin (2026 vs 2027+):** RIONT auto-detects the WPILib
  generation from `Robot/WPILibVersion` and unambiguous live NT4 signals
  (falling back to host/port hints) with zero mode switching. WPILib 2026 &
  prior topics use the blue-corner origin `(0, 0)`; WPILib 2027+ (Systemcore)
  renders in the center-origin `(0, 0)` frame while showing native coordinates
  in `FieldView`. Limelight pose topics are left untransformed.
- **Alliance color** follows `FMSInfo/IsRedAlliance` (roboRIO / 2026 & prior)
  or `DriverStation/AllianceStationID` (Systemcore / 2027+), falling back to
  neutral cyan if absent. Flipping the field geometry is done via user setting
  (`Field: Set Alliance Blue` / `Field: Set Alliance Red`).
- **Built-in `2026-rebuilt` map & `scripts/fetch_field.py`:** the embedded
  `2026-rebuilt` map uses `16.541 × 8.069 m` field extents
  (`fields/2026-rebuilt.json`, derived from the Choreo SVG whose outer wall
  bounding box spans `16.941 × 8.120 m`). Generate or update maps with
  `scripts/fetch_field.py --svg <file.svg> --spec <spec.json>` (local path or
  URL providing `field-size`); dimension mismatches are rejected unless
  `--force` is passed.

## Settings & Persistence

Everything lives in `~/.config/riont/config.json` (override the path with
the `RIONT_CONFIG` environment variable):

```json
{
  "last_target": "10.1.18.2",
  "saved_targets": [
    {"name": "Simulation", "ip": "127.0.0.1:5810"},
    {"name": "USB Tether", "ip": "172.22.11.2"},
    {"name": "Team 118",   "ip": "10.1.18.2"}
  ],
  "preset_slots": {
    "1": {"name": "swerve", "topics": ["Swerve/*", "SmartDashboard/Battery Voltage"]},
    "2": {"name": "vision", "topics": ["limelight-front/*"]}
  },
  "system": {
    "ssh_user": "admin",
    "restart_cmd": "/usr/local/frc/bin/frcRunRobot.sh restart",
    "editor": "code --wait"
  },
  "ui": {
    "tree_width_pct": 35,
    "tree_height_pct": 70,
    "theme": "default",
    "colors": {
      "field_perimeter": "#B0A89C"
    },
    "mouse": true
  }
}
```

Presets are saved in numbered slots (`1`–`9`) via the top-right preset bar
(`p`, then `j`/`k` and `Space`) or the palette (`Watchlist: Save Active as
Preset`), and load with `1`–`9`. Legacy name-keyed `"presets"` entries remain
supported and migrate automatically when saved. Commit `config.json` to your
team repo so everyone gets the same views. The live watchlist persists to
`last_view` after every change and is restored on the next launch.

SSH robot-code restart automatically adapts to the connected platform:
roboRIO targets keep the `admin` / `/usr/local/frc/bin/frcRunRobot.sh restart`
defaults shown above, while Systemcore targets automatically use `systemcore`
and `sudo systemctl restart robot`. Any custom `system.ssh_user` or
`system.restart_cmd` override in `config.json` is preserved, and loopback
simulation targets (`127.0.0.1`, `::1`, `localhost`) are blocked from SSH
restart.

The `ui` block controls pane sizing, themes, colors, and mouse input (theme,
pane splits, and mouse capture are editable in-app via the Settings Table `,` /
`Settings: Open Settings Table` and `Theme: Select Theme`, while `ui.colors`
hex overrides stay in `config.json`; all entries are live-reloaded when you save
from your external editor, with a warning toast if any key is invalid or out of
range):

- `tree_width_pct` (`20`–`60`, default `35`) and `tree_height_pct` (`30`–`85`,
  default `70`): topic-tree split percentages (editable in-app via `,` or in `config.json`).
- `theme`: built-in preset — `"default"`, `"colorblind"` (Okabe-Ito colorblind-safe), `"gruvbox"`, `"nord"`, `"dracula"`, `"catppuccin"`, `"catppuccin-latte"` (light), `"tokyo-night"`, `"monokai"`, `"solarized"`, `"solarized-light"` (light), `"rose-pine"`, `"cyberpunk"`, `"matrix"`, `"amber-crt"`, or `"high-contrast"`. Every preset except `"default"` and `"colorblind"` applies full-surface theming (canvas background, card/modal surfaces, HUD/status ribbon, and selection highlights), and full-surface themes (as well as custom `ui.colors.bg` overrides) sync the terminal's outer margin/padding background via OSC 11 and restore it via OSC 111 on exit, crash, suspending to an external editor, or switching back to `"default"`/`"colorblind"` (host window chrome/scrollbars and terminals without OSC 11/111 support keep their native frame; GNU Screen and legacy Windows `conhost.exe` are skipped automatically). Selectable in-app with live preview via `Theme: Select Theme`.
- `colors`: optional per-slot `"#RRGGBB"` hex overrides (for example
  `bg`, `surface`, `hud_bg`, `fg`, `selection_bg`, `selection_fg`,
  `muted`, `border_grey`, `mark_grey`, `field_perimeter`, `field_blue`,
  `field_red`, `robot_blue`, `robot_red`, `amber`, `cyan`, `ok`, `err`,
  `warn`, `bool_false`).
- `mouse` (default `true`): enables additive mouse support (click-to-focus,
  preset pills, scroll wheel, tree `[+]`/re-click fold, and click-outside
  modal dismiss). Because terminal mouse capture intercepts plain click-drag
  selection, hold `Shift` (or `Option` on macOS) to copy text — or set
  `"mouse": false` to disable mouse capture completely.

### Palette & Settings View

Recent command palette (`:` / `Ctrl-P`) additions include:

- `Copy Active Topic Value` — copies the active topic's raw value to your clipboard.
- `Tree: Collapse All` / `Tree: Expand All` — folds or expands every folder in the topic tree.
- `Tree: Toggle Internal Topics` — hides or shows internal metadata topics (`/.schema/*`, `.type`, etc.) in the tree, search, and glob expansion while still ingesting them for struct decoding and choosers (session-only, off by default); when enabled, the tree header reads `TOPIC TREE (internal hidden)`.
- `Theme: Select Theme` — opens a live-preview theme picker with background-tinted color swatch pills across all 16 built-in presets (`default`, `colorblind`, `gruvbox`, `nord`, `dracula`, `catppuccin`, `catppuccin-latte`, `tokyo-night`, `monokai`, `solarized`, `solarized-light`, `rose-pine`, `cyberpunk`, `matrix`, `amber-crt`, `high-contrast`); arrow keys, `Tab`/`Shift+Tab`, `Ctrl+N`/`Ctrl+P`, or the mouse wheel preview full-surface changes (background, card/modal surfaces, HUD/status ribbon, and selection highlights) immediately over the dashboard, `Enter` saves to `config.json`, and `Esc`, `Ctrl+C`, or clicking outside reverts cleanly.
- `Settings: Open Settings Table` (`,`) — opens an interactive, grouped table for editing theme (cycles live or `Enter` for the Theme Picker), pane splits (`tree_width_pct`, `tree_height_pct`), mouse capture, field alliance, built-in field map, robot footprint, pose trail and internal-topic visibility (session-only), external editor, SSH user, restart command, and opening `config.json` (`j`/`k` move, `h`/`l` adjust, `Enter` edit/toggle, `r` reset to default, `Esc` close; mouse clicks and wheel supported).
- `Settings: Set External Editor` — sets `system.editor` in `config.json` (accepts a path or command with arguments; leave blank to reset to the system default `$VISUAL`, then `$EDITOR`).
- `Settings: Open Configuration` — opens `config.json` with `system.editor` (or `$VISUAL` / `$EDITOR` when unset). Before launching, RIONT shows a warning confirmation modal explaining that opening the editor will suspend RIONT until it closes (`y`/`Enter` opens, `e` changes the editor, `n`/`Esc` cancels). If no editor is configured and neither `$VISUAL` nor `$EDITOR` is set, RIONT stays open and reports an error toast.

`Settings: View Settings` opens a scrollable popup (`j`/`k` scroll, `g`/`G` jump, `e` open Settings Table, `Esc`/`q`/`Enter`/`Ctrl-C` close) showing the config file path, active link state alongside the latest disconnect diagnostic (with age), a quiet `robot:` row showing the detected control system / WPILib generation, resolved UI summary (`theme`, `split`, `mouse`, and color override counts), and active external editor setting (or `none`).

## Headless CLI

RIONT includes a strictly read-only headless CLI (v1) for scripts and AI
agents covering both roboRIO (WPILib 2026 & prior) and Systemcore (WPILib
2027+). Subcommands emit compact single-line JSON (NDJSON for `watch`; pass
`--pretty` on snapshot commands for indented JSON), work without a TTY, and
have zero side effects — `config.json` is read-only, no debug logs are
written to the current directory, and running them alongside an open `riont`
TUI is safe.

```sh
riont status -t 127.0.0.1               # control_system, wpilib_version, FMSInfo / DriverStation + ControlWord
riont status -t 9986:6810               # Systemcore System Server on TCP 6810
riont tree --depth 2 -t 9986            # topic hierarchy (optional prefix)
riont ls 'Swerve/*' --type double       # glob / --search / --type filter (exposes mutable/robust when set)
riont get 'Telemetry/*'                 # current values (decoded structs, explicit NaN/Infinity; mutable/robust)
riont watch 'DriverStation/*' --count 5 # NDJSON stream (default --duration 5s; mutable/robust)
riont choosers -t 172.22.11.2           # SendableChooser and Selectable states (kind: string_chooser | selectable)
riont schema --builtin-only             # built-in WPILib 2026/2027 struct schemas (omit flag for live)
```

- **Target selection (`-t` / `--target`):** accepts a sim IP or host:port
  (`127.0.0.1`), roboRIO USB tether (`172.22.11.2`), Systemcore mDNS
  (`robot.local`), Systemcore USB-C (`172.26.0.1` on Windows / `172.27.0.1` on
  macOS/Linux), Systemcore Wi-Fi AP (`172.30.0.1`), team number (`<team>` →
  `10.TE.AM.2`), or `<team>:<port>` (e.g. `9986:6810` for System Server).
  Fallback order: `--target` → `RIONT_TARGET` → `config.json` `last_target` →
  `172.22.11.2`. On connection failures, disconnect hints call out Systemcore
  endpoints (`:6810`, Windows/Unix USB IP, Wi-Fi AP, `robot.local`).
- **Dual WPILib metadata:** `status` reports `control_system` and
  `wpilib_version` and normalizes `/DriverStation` + `ControlWord` (including
  `utility` mode, `op_mode`, `alliance_station_id`, and `game_data`) alongside
  legacy `/FMSInfo`. `choosers` handles both `SendableChooser` and 2027
  `Selectable` (`kind: "string_chooser" | "selectable"`). `ls`, `get`, and
  `watch` include `mutable` and `robust` flags when set (such as read-only
  topics or `/Tunables` entries).
- **Raw coordinate origins:** headless `get` and `watch` return raw pose
  coordinates directly from NetworkTables without transforming them — WPILib
  2026 & prior topics use the blue-corner origin `(0, 0)`, WPILib 2027+ topics
  use center-origin `(0, 0)`, and Limelight pose topics stay untransformed.
- **Exit codes:** `0` ok, `1` local I/O error, `2` usage or read-only error
  (mutating verbs such as `set`, `put`, `publish`, `write`, `delete`, and
  `unset` are rejected), `3` connection or timeout failure, `4` topic or
  schema not found.

To teach coding agents these commands and conventions automatically, see [Install the AI Agent Skill](#install-the-ai-agent-skill).

<!-- readme-gen:start:architecture -->
## Architecture

RIONT is organized as a Rust Cargo workspace with clear boundaries between networking, state/decoding, field geometry, and the TUI/CLI binary.

```mermaid
graph LR
  TUI["riont (src/)<br/>TUI &amp; headless CLI"] --> NT4["riont-nt4<br/>NT4/NT4.1 client"]
  TUI --> STORE["riont-store<br/>topics, structs &amp; choosers"]
  TUI --> FIELD["riont-field<br/>field maps &amp; geometry"]
  NT4 --> STORE
  FIELD --> STORE
  TUI -.->|embeds| SKILL["skills/riont/SKILL.md<br/>embedded via include_str!"]
```

| Component | Path | Responsibility |
| --- | --- | --- |
| `riont` | `src/` | Interactive `ratatui` TUI (`app/`, `ui/`), config/themes, reconnect stale-topic reconciliation, and read-only headless CLI (`cli/`). |
| `riont-nt4` | `crates/riont-nt4/` | NT4/NT4.1 WebSocket client, reconnect loop, clock sync, active dead-link probing, and publish retransmission. |
| `riont-store` | `crates/riont-store/` | Topic store, dynamic `/.schema/struct:*` registry, WPILib 2026/2027 structs, and choosers. |
| `riont-field` | `crates/riont-field/` | Embedded season field maps, wall classification, fit bounds, forced-pose parsing, and 2027→blue coordinate-origin transform. |
| Agent Skill | `skills/riont/SKILL.md` | Embedded agent guide installed, checked, and removed by `riont skill`. |
| E2E Harness | `test/harness.py` | Real binary contract tests against an `ntcore` NT4 server via `pyntcore` and `pyte`. |
<!-- readme-gen:end:architecture -->

<!-- readme-gen:start:tree -->
## Project Layout

Core workspace directories and entry points:

```text
.
├── src/                  # Main binary crate (TUI, config, terminal theming, CLI)
│   ├── app/              # Input, palette, presets, search, settings, watchlist
│   ├── cli/              # Read-only headless CLI & riont skill installer
│   └── ui/               # Ratatui views, field widget, inspector, themes, sanitizer
├── crates/
│   ├── riont-nt4/        # NT4/NT4.1 WebSocket client
│   ├── riont-store/      # Topic store, struct decoder, choosers
│   └── riont-field/      # Field maps, wall classification & 2027→blue transform
├── fields/               # Embedded season field JSONs (2024, 2025, 2026)
├── skills/riont/SKILL.md # Embedded AI Agent Skill guide
├── scripts/              # Installers, packaging, release, field & screenshot tools
├── test/                 # End-to-end ntcore contract harness & probes
├── docs/                 # README screenshots
├── Cargo.toml            # Workspace manifest
├── CHANGELOG.md          # Release history & [Unreleased] notes
├── CONTRIBUTING.md       # Build, test, protocol & release guide
├── ROADMAP.md            # Mission, non-goals & roadmap
└── LICENSE               # MIT license
```
<!-- readme-gen:end:tree -->

## Scope & Limits

RIONT owns fast NetworkTables navigation and topic inspection — see [ROADMAP.md](ROADMAP.md) for the full mission and non-goals:

- No graphs, plots, sparklines, data recording, or log replay (use AdvantageScope).
- No driver/pit layout designer or alerting/threshold watches (use Elastic).
- **No robot control beyond lightweight value writes** — full actuation and command frameworks stay in robot code.
- Headless CLI v1 is strictly read-only (writes happen in the interactive TUI or robot code).
- Team-agnostic — no team-specific logic.

<!-- readme-gen:start:health -->
## Project Health

Repository automation and documentation status (boolean checks, not coverage metrics):

| Signal | Status | Bar |
| --- | --- | --- |
| CI (`.github/workflows/ci.yml` + `release.yml`, 3 OSes + 5 release targets) | Present | `██████████ 100%` |
| Tests (`cargo test --workspace` + `test/harness.py` E2E) | Present | `██████████ 100%` |
| Lint (`cargo fmt --check` + `cargo clippy --workspace --all-targets -- -D warnings`) | Present | `██████████ 100%` |
| Docs (`README.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, `ROADMAP.md`, `skills/riont/SKILL.md`) | Present | `██████████ 100%` |
| License (`MIT`) | Present | `██████████ 100%` |
<!-- readme-gen:end:health -->

## Development & Contributing

- **Tests:** `cargo test --workspace` (in-process) and `python test/harness.py` (end-to-end contract harness).
- **Changelog:** user-visible changes add a bullet under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md) in the same commit. Versions move only at release time.
- **Cutting a release:** `scripts/release.sh <patch|minor|major> "summary"`, then `git push --follow-tags` — CI builds and attaches Windows, Linux (x86_64 & ARM64), and macOS (Intel & Apple Silicon) binaries to the GitHub release.

Contributions are welcome — bug reports with screenshots (the HUD version identifies your exact release) and focused PRs. See [CONTRIBUTING.md](CONTRIBUTING.md) for building from source, protocol notes, and the testing/release walkthrough, and [ROADMAP.md](ROADMAP.md) for what RIONT is and is deliberately not.

## License

MIT. Copyright (c) 2026 Luke Yamokoski. See [LICENSE](LICENSE).

<!-- readme-gen:start:footer -->
<img src="https://capsule-render.vercel.app/api?type=waving&color=gradient&customColorList=0,1&height=100&section=footer" alt="" width="100%" />
<!-- readme-gen:end:footer -->
