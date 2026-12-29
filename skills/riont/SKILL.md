---
name: riont
description: "Inspect live FRC NetworkTables (NT4/NT4.1) telemetry using the read-only headless `riont` CLI. Use whenever checking a running roboRIO (2026 & prior), Systemcore (2027+), WPILib simulation, or System Server (:6810) diagnostics (brownouts, faults, IMU); SmartDashboard, Shuffleboard, /Telemetry, /Tunables, AdvantageKit, Limelight, or PhotonVision topics; Pose2d/Pose3d odometry, swerve states, DriverStation/ControlWord or FMSInfo (alliance, enabled/auto/test/utility/e-stop), Selectable or SendableChooser selections, live PID gains, update rates (Hz), struct schemas, or NT4 connectivity — even if the user only says \"check the robot\", \"what's on NT\", or \"is sim publishing\". Always prefer this over launching the interactive TUI or ad-hoc Python NT4 scripts. Do not use for offline .wpilog/.hoot log analysis or pure robot-code edits unrelated to live NT4 topics or schemas."
---

# RIONT — Headless NT4 Inspection

Use the read-only headless `riont` subcommands to inspect live FRC NetworkTables data as compact JSON (or NDJSON for `watch`).

## Read-only v1 contract

- **Strictly read-only:** Headless `riont` v1 cannot mutate NetworkTables. Mutating verbs (`set`, `put`, `publish`, `write`, `delete`, `unset`) are rejected with exit code `2` and `read_only` error JSON on stderr. Never invent write subcommands; if asked to change a value, read and report the current value and direct the user to the interactive `riont` TUI or robot code.
- **Never launch bare `riont` or `riont <target>`:** That starts the raw-mode interactive TUI (exits `2` on non-TTY stdin, hangs interactive shells).
- **Never set `RIONT_HEADLESS=1`:** That is an internal TUI test-harness bypass, not an agent mode.
- **Zero side effects:** Headless NT4 subcommands do not modify `config.json` or write debug logs to the working directory. (`skill install` creates missing parent directories and writes `SKILL.md`; `skill uninstall` removes `SKILL.md` and an empty `riont/` directory.)

## Target selection & cross-platform quoting

Always pass `-t`/`--target` explicitly instead of relying on saved state. Resolution order is `-t`/`--target` -> `RIONT_TARGET` -> `config.json` `last_target` -> `172.22.11.2`.

| Scenario | `-t` value | Resolved address |
| --- | --- | --- |
| WPILib simulation (roboRIO & Systemcore) | `127.0.0.1` | `127.0.0.1:5810` |
| Robot radio (both, teams `1`–`25599`) | `<team>` (e.g. `9986`) | `10.TE.AM.2:5810` (e.g. `10.99.86.2:5810`) |
| Systemcore USB-C (Windows) | `172.26.0.1` | `172.26.0.1:5810` |
| Systemcore USB-C (macOS / Linux) | `172.27.0.1` | `172.27.0.1:5810` |
| Systemcore Wi-Fi AP | `172.30.0.1` | `172.30.0.1:5810` (auto-disabled on FMS) |
| Systemcore mDNS | `robot.local` | `robot.local:5810` |
| Systemcore System Server (HW/OS diagnostics) | `<host>:6810` or `<team>:6810` | `<host>:6810` or `10.TE.AM.2:6810` |
| roboRIO USB tether | `172.22.11.2` | `172.22.11.2:5810` |
| Custom port / host | `host:port` (e.g. `127.0.0.1:5814`) | `host:port` |

- **`:5810` vs. `:6810`:** Systemcore runs a **separate** NT4 System Server on `:6810` for hardware/OS diagnostics (brownouts, voltage/faults, CAN, IMU), independent from robot code on `:5810`. Pass `<host>:6810` or `<team>:6810` explicitly to inspect it.

- **Prefer slashless topic paths** (`SmartDashboard/kP`, `Swerve/**`). RIONT strips leading/trailing `/` automatically, and omitting the leading `/` stops Windows Git Bash / MSYS2 from rewriting paths like `/SmartDashboard/kP` into Windows filesystem paths.
- **Quote spaces and globs:** Always single-quote patterns such as `'Swerve/**'` or `'SmartDashboard/Auto Chooser/*'`. Globs support `*` (non-`/` chars), `**` (recursive across `/`), and `?` (single non-`/` char); `***` fails with exit code `2` everywhere, and empty/root-only patterns fail with exit code `2` on `get`/`watch` (`ls` treats them as unfiltered).

## Progressive discovery funnel

Real AdvantageKit and Phoenix 6 robots commonly publish 1,000–3,000+ topics. Work top-down instead of dumping the whole tree:

1. **Check link and FMS state** (`status`):
   ```bash
   riont status -t 127.0.0.1
   ```
   Verify `connected`, `protocol` (`NT4.1`/`NT4.0`), `control_system`, `wpilib_version`, `topic_count`, `internal_topic_count`, `schema_count`, and `fms` (`is_red_alliance`, `mode`, `control`, match/op-mode fields).

2. **Map the hierarchy** (`tree`, uses `topicsonly`, BFS-capped so large subtrees cannot starve siblings, hides internal topics):
   ```bash
   riont tree -t 127.0.0.1 --depth 2
   riont tree -t 127.0.0.1 AdvantageKit --depth 2
   ```

3. **Filter to candidate topics** (`ls`, uses `topicsonly`, hides internal topics by default):
   ```bash
   riont ls -t 127.0.0.1 'Drive/**' --search pose --type Pose2d
   ```
   `--search` matches case-insensitive substring or fuzzy score (ranked highest first); `--type` matches wire `type` or `nt_type` case-insensitive substring.

4. **Read values or stream updates** (`get` / `watch`):
   ```bash
   riont get -t 127.0.0.1 'Drive/Pose' 'SmartDashboard/kP'
   riont get -t 127.0.0.1 'Swerve/**' --sample 1s
   riont watch -t 127.0.0.1 'Drive/Pose' --duration 5s --changes-only
   ```
   `get` and `watch` use targeted NT4 subscriptions (automatically adding `/.schema/struct:` and parent `<dir>/.type` for struct and `Field2d` decoding). Always bound `watch` with `--duration` or `--count`; `--duration 0s` runs indefinitely.

### Choosers & schemas

- **Choosers (`Selectable` & `String Chooser`):** `riont choosers -t <target>` discovers both `Selectable` (2027) and `String Chooser` (2026) groups, tagged by `kind: "selectable" | "string_chooser"`. `effective` follows `active -> selected -> default` (robot truth); `mismatch` is `true` when `active` and `selected` are both present and disagree.
- **Struct schemas:** `riont schema [name] [-t <target> | --builtin-only]` inspects built-in and live `/.schema/struct:*` definitions (`name` accepts `Pose2d`, `struct:Pose2d`, or `struct:Pose2d[]`). `source` reports `server`, `builtin`, or `unknown`. Use `--builtin-only` offline without connecting.

## roboRIO (2026 & prior) vs. Systemcore (2027+)

- **Control system & FMS (`status`):** Reports `control_system` (`systemcore` | `roborio` | `unknown`), auto-detected from live NT4 metadata with host/port inference fallback when NT4 generation signals are absent, plus `wpilib_version` and unified `fms`:
  - **2027+:** Auto-decoded from `DriverStation/*` + `ControlWord` (`utility` mode replaces `test`, while `fms.control.test` remains `true` when `mode` is `"utility"` / `robot_mode == 3` for backwards compatibility; `fms.control.op_mode_hash` is nested inside `fms.control`, while `op_mode`, `alliance_station_id`, and `game_data` sit at top-level `fms`).
  - **2026 & prior:** Auto-decoded from `FMSInfo/*` (`fms.game_data` also populates from `FMSInfo/GameSpecificMessage` when present).
- **Topic layout & tunable truth:** 2027 replaces `SmartDashboard/**` with `Telemetry/**` (read-only, `mutable: false`) and `Tunables/**` (`mutable: true`). Robust tunables split `<path>/value` (robot-confirmed truth, `robust: true`) from `<path>/tune` (retained dashboard request) — always trust `<path>/value` for live state and compare it to `<path>/tune` to catch clamped or rejected edits.
- **Choosers (`choosers`):** `Selectable` (2027: `active` ← `selected/value`, `selected` ← `selected/tune`) and `String Chooser` (2026) are both returned with `kind: "selectable" | "string_chooser"`.
- **Struct renames & additions:** 2027 renames `ChassisSpeeds` → `ChassisVelocities` and `SwerveModuleState` → `SwerveModuleVelocity`, and adds `ControlWord` (8 B), `ChassisAccelerations`, `SwerveModuleAcceleration`, `DifferentialDriveWheel*` (`Velocities`/`Accelerations`), `MecanumDriveWheel*` (`Velocities`/`Accelerations`), `HolonomicSample`, and `DifferentialSample`.
- **WARNING — raw coordinate origin:** Headless CLI emits **raw NT4 coordinates untouched**! WPILib **2026 & prior** uses blue-corner origin `[0, L] × [0, W]` (`+X` toward Red), whereas WPILib **2027+** uses **field-center origin** `[-L/2, +L/2] × [-W/2, +W/2]` (`+X` toward Blue; `x_2027 = L/2 - x_2026`, `y_2027 = W/2 - y_2026`, `θ_2027 = θ_2026 + 180°`). Always check `status` (`control_system` / `wpilib_version`) before reasoning about pose coordinates. (all Limelight pose topics stay untransformed; the interactive TUI auto-transforms WPILib 2027 poses on its Field canvas.)

## Subcommands & flags

Shared connection/timing flags on every NT4 subcommand (all except `schema --builtin-only` and `skill`): `-t`/`--target <target>`, `--timeout <dur>` (default `3s`), `--settle <dur>` (default `200ms`).

All single-shot NT4 commands emit compact single-line JSON by default; pass `--pretty` only for human inspection. `watch` is always compact NDJSON (no `--pretty`).

| Subcommand | Positional args | Key flags & defaults |
| --- | --- | --- |
| `status` | — | `--pretty` (failure JSON printed to stdout with exit `3`) |
| `tree` | `[prefix]` | `--depth 2`, `--limit 200` (`0` = unlimited for both), `--include-internal`, `--pretty` |
| `ls` | `[pattern]` | `--search <q>`, `--type <t>`, `--limit 200` (`0` = unlimited), `--include-internal`, `--pretty` |
| `get` | `<patterns>...` (req.) | `--sample <dur>`, `--max-array 32` (`0` = unlimited), `--full`, `--raw`, `--include-internal`, `--pretty` |
| `watch` | `<patterns>...` (req.) | `--duration 5s` (`0s` = unbounded), `--count <n>`, `--no-initial`, `--changes-only`, `--interval 20ms`, `--max-array 32`, `--full`, `--raw`, `--include-internal` |
| `choosers` | — | `--pretty` |
| `schema` | `[name]` | `--builtin-only` (offline), `--pretty` |
| `skill` | `print` \| `install` \| `status` \| `uninstall` | Local/offline `SKILL.md` management: `print` (no flags); `status` (`--pretty`); `install`/`uninstall` (`--project`, `--global`, `--agent <agents\|claude\|codex\|cursor\|gemini\|antigravity\|all>` which implies `--global`, `--dir <path>`, `-y`/`--yes`, `--force`, `--dry-run`; `-y`/`--yes` on `uninstall` does not bypass `--force`) |

- **Durations** (`--timeout`, `--settle`, `--duration`, `--sample`, `--interval`) require an explicit unit: `ms`, `s`, or `m` (e.g. `250ms`, `1.5s`, `1m`). Bare numbers fail with exit `2`. `--timeout`, `--settle`, `--duration`, and `--sample` are capped at 1 year (365 days). `--timeout`, `--sample`, and `--interval` must be `> 0`; `--settle` and `--sample` cannot exceed `--timeout`.
- **Internal topics** have any path segment starting with `.` or `$` (e.g. `.schema/...`, `.type`, `$meta`). Hidden by default on `tree`, `ls`, and glob patterns; pass `--include-internal` to include them. Exact topic paths in `get`/`watch` always return internal topics.

## JSON output contracts

- **Non-finite floats:** Encoded as `"NaN"`, `"Infinity"`, or `"-Infinity"` (never `null`).
- **Unit-suffixed decoded structs:**
  - `Pose2d` / `Pose2d[]` items: `x_m`, `y_m`, `heading_rad`, `heading_deg` (`source: "struct:Pose2d"` on scalar).
  - `Pose3d`: `x_m`, `y_m`, `z_m`, `qw`, `qx`, `qy`, `qz`, `yaw_rad`, `yaw_deg`, `source: "struct:Pose3d"`.
  - `Field2d` `DoubleArray`: keeps `value` array and adds `decoded_pose` (`x_m`, `y_m`, `heading_rad`, `heading_deg`, `source: "field2d"`).
  - `SwerveModuleState[]` / `SwerveModuleVelocity[]`: `speed_mps`, `angle_rad`, `angle_deg`.
  - `ChassisSpeeds` / `ChassisVelocities`: `vx_mps`, `vy_mps`, `omega_radps`.
  - `Twist2d`: `dx_m`, `dy_m`, `dtheta_rad`.
- **Truncation & raw bytes:** Array values include `value_len` and `value_truncated` (default cap `--max-array 32`; `0` = unlimited). Undecoded `Raw` values and `--raw` `raw_hex` attachments on dynamically decoded structs emit `{"encoding":"hex","byte_len":...,"hex":"...","truncated":...}`, capped at **256 bytes** unless `--full` (or `--max-array 0`) is passed. Dynamic decodes also set `decoded: {struct_name, is_array, byte_len, value}` with nested arrays using `{items, total_len, truncated}`.
- **`hz`:** Omitted from topic JSON unless `get --sample <dur>` is passed (`null` if never updated, `0.0` after 1 sample, measured rate after 2+ samples). `watch` omits `hz`.
- **`watch` NDJSON events:** Each line carries `event` (`snapshot`, `update`, `removed`), `seq`, `recv_ms`, and `topic`, followed by a final `{"event":"done","reason":"duration|count|signal|disconnected","events":<n>}`.

## Exit codes

| Code | Meaning | Output contract |
| --- | --- | --- |
| `0` | Success (or clean broken pipe when piped) | JSON / NDJSON on stdout |
| `1` | Local I/O or destination-is-directory error (on `skill` or stdout write failure) | Per-target `skill install`/`uninstall` errors emit `results` JSON (`action: "error"`) on stdout; I/O/runtime errors emit `{error:{...}}` JSON on stderr |
| `2` | Usage error, invalid glob/duration, rejected write verb, or refused `skill install`/`uninstall` target | Refused `skill install`/`uninstall` targets emit `results` JSON on stdout with `Warning:`/`Hint:` on stderr; other usage errors emit `{error:{...}}` JSON on stderr |
| `3` | Connection failure, timeout, or mid-watch disconnect | `status` writes `{connected:false,error:{...}}` to stdout; `watch` writes `{error:{...}}` to stderr on initial connect failure and emits `done` (`reason:"disconnected"`) on stdout only on mid-watch disconnect; other commands write `{error:{...}}` to stderr |
| `4` | Requested topic/pattern or schema not found | `get` still writes stdout JSON with `topics` and `missing`; `schema <name>` writes `{error:{...}}` to stderr |

## Common FRC recipes

```bash
# Alliance, enabled/auto/test/utility/e-stop mode, control system, and link health
riont status -t 9986

# Systemcore System Server (:6810) hardware/OS diagnostics (brownouts, faults, CAN, IMU)
riont tree -t robot.local:6810 --depth 2
riont ls -t 9986:6810 --search brownout

# Systemcore (2027+) telemetry, robust tunables (compare /value vs /tune), and ControlWord
riont ls -t robot.local 'Telemetry/**' --type Pose2d
riont get -t robot.local 'Tunables/**'
riont get -t robot.local 'DriverStation/ControlWord'

# Find vision topics (Limelight or PhotonVision) and inspect rates
riont ls -t 9986 --search limelight
riont get -t 9986 'photonvision/**' --sample 1s

# Verify auto chooser robot truth (`effective`) vs dashboard (`selected`)
riont choosers -t 9986

# Read live PID gains (read-only; edit via TUI or robot code)
riont ls -t 127.0.0.1 --search kP
riont get -t 127.0.0.1 'SmartDashboard/kP' 'SmartDashboard/kI' 'SmartDashboard/kD'

# Inspect a custom struct value with raw hex alongside its advertised schema
riont get -t 127.0.0.1 'Drive/CustomState' --raw
riont schema CustomState -t 127.0.0.1

# Stream pose changes for 3s (bounded; stops cleanly if piped to head)
riont watch -t 127.0.0.1 'Drive/Pose' --duration 3s --changes-only --count 10
```

## Troubleshooting common FRC errors

- **Sim connection refused (`127.0.0.1:5810`):** Start WPILib simulation (`./gradlew simulateJava`) or pass the sim's custom `-t 127.0.0.1:<port>`.
- **Unexpected timeout from `target_source: "config"`:** A stale `last_target` in `config.json` was used — pass `-t` explicitly (`127.0.0.1` for sim, `<team>` for radio, `172.22.11.2` for roboRIO USB, or `172.26.0.1`/`172.27.0.1`/`robot.local` for Systemcore).
- **Systemcore USB-C timeout (OS IP mismatch):** USB-C uses **`172.26.0.1` on Windows** vs. **`172.27.0.1` on macOS/Linux** — verify you are using your host OS's address.
- **Systemcore Wi-Fi AP timeout (`172.30.0.1:5810`):** The Systemcore AP auto-disables when connected to FMS; switch to `-t <team>` (robot radio), USB-C, or `robot.local`.
- **`robot.local` mDNS lookup failure:** mDNS can fail across VLANs or Windows/Linux configs — pass the direct IP (`172.26.0.1`, `172.27.0.1`, `172.30.0.1`) or `-t <team>`.
- **`:6810` connection refused or timed out:** The System Server only runs on Systemcore hardware — roboRIO and standard WPILib simulation do not expose `:6810`, so retry on `:5810`.
- **Radio timeout/unreachable (`10.TE.AM.2:5810`):** Verify Driver Station/robot radio link and team number, or fall back to USB tether or `-t 127.0.0.1`; raise `--timeout` on sluggish Wi-Fi.
- **roboRIO USB tether timeout (`172.22.11.2:5810`):** Check the USB cable and roboRIO power, or pass `-t 127.0.0.1` for simulation.
