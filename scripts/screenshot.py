"""Generate README screenshots: real RIONT binary + real ntcore server.

Runs a RIONT binary headless against test/server.py in an isolated temporary
workspace with a pre-seeded showcase config, captures the pyte screen buffer
at deterministic moments, and renders crisp PNGs with Pillow (per-cell
fg/bg/bold/dim/reverse, including solid reversed spaces).

Usage:
    python3 scripts/screenshot.py [--binary PATH] [--out-dir PATH]

Output:
    <out-dir>/screenshot-main.png
    <out-dir>/screenshot-field.png
    <out-dir>/screenshot-palette.png
"""
import argparse
import codecs
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time

import pyte
from PIL import Image, ImageDraw, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_EXE = os.path.join(
    ROOT, "target", "debug", "riont.exe" if os.name == "nt" else "riont"
)
SERVER = os.path.join(ROOT, "test", "server.py")
DEFAULT_OUT = os.path.join(ROOT, "docs")
HOST = "127.0.0.1"
PORT = 5814
TARGET = f"{HOST}:{PORT}"
COLS, ROWS = 128, 36

# --- terminal palette (gruvbox-dark, matches the app's own constants) -----
BG = (0x1D, 0x20, 0x21)
FG = (0xEB, 0xDB, 0xB2)
NAMED = {
    "black": (0x28, 0x28, 0x28),
    "red": (0xFB, 0x49, 0x34),
    "green": (0xB8, 0xBB, 0x26),
    "yellow": (0xFA, 0xBD, 0x2F),
    "brown": (0xFA, 0xBD, 0x2F),
    "blue": (0x83, 0xA5, 0x98),
    "magenta": (0xD3, 0x86, 0x9B),
    "cyan": (0x8E, 0xC0, 0x7C),
    "white": (0xEB, 0xDB, 0xB2),
    "brightblack": (0x9A, 0x93, 0x86),
    "brightred": (0xFB, 0x49, 0x34),
    "brightgreen": (0xB8, 0xBB, 0x26),
    "brightyellow": (0xFA, 0xBD, 0x2F),
    "brightblue": (0x83, 0xA5, 0x98),
    "brightmagenta": (0xD3, 0x86, 0x9B),
    "brightcyan": (0x8E, 0xC0, 0x7C),
    "brightwhite": (0xFF, 0xFF, 0xFF),
}

# crossterm emits xterm-256 codes for the 8 base colors (pyte resolves them
# to the xterm hexes below); translate to the gruvbox palette the app was
# designed against.
XTERM256 = {
    "800000": NAMED["red"],
    "00cd00": NAMED["green"],
    "cdcd00": NAMED["yellow"],
    "0000ee": NAMED["blue"],
    "cd00cd": NAMED["magenta"],
    "00cdcd": NAMED["cyan"],
    "e5e5e5": NAMED["white"],
    "7f7f7f": NAMED["brightblack"],
    "ff0000": NAMED["brightred"],
    "00ff00": NAMED["brightgreen"],
    "ffff00": NAMED["brightyellow"],
    "5c5cff": NAMED["brightblue"],
    "ff00ff": NAMED["brightmagenta"],
    "00ffff": NAMED["brightcyan"],
}

FONT_SIZE = 20          # px; DejaVu Mono advance = 0.6 * size
CELL_W, CELL_H = 12, 24 # exact multiples -> crisp image
SCALE = 2               # supersample for hidpi crispness

MONO_CANDIDATES = (
    "DejaVuSansMono.ttf",
    "LiberationMono-Regular.ttf",
    "FreeMono.ttf",
)
BOLD_CANDIDATES = (
    "DejaVuSansMono-Bold.ttf",
    "LiberationMono-Bold.ttf",
    "FreeMonoBold.ttf",
)
BRAILLE_CANDIDATES = (
    "NotoSansSymbols2-Regular.ttf",
    "DejaVuSans.ttf",
    "FreeMono.ttf",
    "unifont.otf",
)
FONT_SEARCH_DIRS = (
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    os.path.expanduser("~/.local/share/fonts"),
    os.path.expanduser("~/.fonts"),
    "/System/Library/Fonts",
    "/Library/Fonts",
    os.path.expanduser("~/Library/Fonts"),
    os.path.join(os.environ.get("WINDIR", r"C:\Windows"), "Fonts"),
)

MONO_HINT = (
    "Install fonts-dejavu-core (Debian/Ubuntu) or dejavu-sans-mono-fonts "
    "(Fedora/RHEL)."
)
BRAILLE_HINT = (
    "Install fonts-noto-core or fonts-dejavu-core (Debian/Ubuntu)."
)

SHOWCASE_CONFIG = {
    "last_target": TARGET,
    "last_view": [
        "SmartDashboard/Battery Voltage",
        "SmartDashboard/Shooter RPM",
        "SmartDashboard/kP",
        "SmartDashboard/Compressor Enabled",
        "SmartDashboard/botpose_wpiblue",
    ],
    "saved_targets": [
        {"name": "Simulation", "ip": "127.0.0.1:5810"},
        {"name": "USB Tether", "ip": "172.22.11.2"},
    ],
    "preset_slots": {
        "1": {
            "name": "Match",
            "topics": [
                "SmartDashboard/Battery Voltage",
                "SmartDashboard/Shooter RPM",
                "SmartDashboard/kP",
                "SmartDashboard/Compressor Enabled",
                "SmartDashboard/botpose_wpiblue",
            ],
        },
        "2": {
            "name": "Swerve",
            "topics": ["Swerve/*"],
        },
    },
    "system": {
        "ssh_user": "admin",
        "restart_cmd": "/usr/local/frc/bin/frcRunRobot.sh restart",
    },
    "field": {
        "alliance": "blue",
        "map": "2026-rebuilt",
    },
    "ui": {
        "theme": "default",
        "mouse": False,
    },
}


class CaptureError(RuntimeError):
    """Raised when a deterministic capture assertion fails."""


def _index_fonts():
    """Walk standard system font directories once and map filename -> path."""
    found = {}
    found_ci = {}
    for root in FONT_SEARCH_DIRS:
        if not os.path.isdir(root):
            continue
        for dirpath, _dirnames, filenames in os.walk(root):
            for fname in filenames:
                full = os.path.join(dirpath, fname)
                found.setdefault(fname, full)
                found_ci.setdefault(fname.lower(), full)
    return found, found_ci


def find_font(candidates, label, install_hint, index=None):
    """Resolve the highest-priority font file from `candidates`."""
    if index is None:
        index = _index_fonts()
    found, found_ci = index
    for name in candidates:
        if name in found:
            return found[name]
        lower = name.lower()
        if lower in found_ci:
            return found_ci[lower]
    raise RuntimeError(
        f"missing {label} font (tried: {', '.join(candidates)}). {install_hint}"
    )


def _measure_braille_offset(font, cell_w, cell_h):
    """Measure the full 2x4 braille frame (\u28ff) once so every braille cell
    preserves dot positions while centering cleanly inside the cell."""
    pad_w, pad_h = cell_w * 3, cell_h * 3
    ox, oy = cell_w, cell_h
    scratch = Image.new("L", (pad_w, pad_h), 0)
    ImageDraw.Draw(scratch).text((ox, oy), "\u28ff", font=font, fill=255, anchor="la")
    bbox = scratch.getbbox()
    if bbox is None:
        return 0, 0, 0, 0
    bx0, by0, bx1, by1 = bbox[0] - ox, bbox[1] - oy, bbox[2] - ox, bbox[3] - oy
    bw, bh = bx1 - bx0, by1 - by0
    dx = (cell_w - bw) // 2 - bx0
    dy = (cell_h - bh) // 2 - by0
    return dx, dy, bw, bh


def load_fonts():
    """Discover and load regular mono, bold mono, and braille fonts."""
    index = _index_fonts()
    mono_path = find_font(MONO_CANDIDATES, "regular monospace", MONO_HINT, index)
    bold_path = find_font(BOLD_CANDIDATES, "bold monospace", MONO_HINT, index)
    braille_path = find_font(BRAILLE_CANDIDATES, "braille", BRAILLE_HINT, index)

    cell_w, cell_h = CELL_W * SCALE, CELL_H * SCALE
    regular = ImageFont.truetype(mono_path, FONT_SIZE * SCALE)
    bold = ImageFont.truetype(bold_path, FONT_SIZE * SCALE)

    braille_size = FONT_SIZE * SCALE
    braille = ImageFont.truetype(braille_path, braille_size)
    braille_dx, braille_dy, bw, bh = _measure_braille_offset(braille, cell_w, cell_h)
    if bw > cell_w or bh > cell_h:
        fit = min((cell_w - 2) / max(1, bw), (cell_h - 2) / max(1, bh))
        braille_size = max(8, int(braille_size * fit))
        braille = ImageFont.truetype(braille_path, braille_size)
        braille_dx, braille_dy, _, _ = _measure_braille_offset(braille, cell_w, cell_h)

    return {
        "regular": regular,
        "bold": bold,
        "braille": braille,
        "braille_dx": braille_dx,
        "braille_dy": braille_dy,
    }


def color(spec, is_bg=False):
    """pyte color spec -> RGB tuple. Unset bg = terminal dark, unset
    fg = light text — they must NOT share one default."""
    if spec in (None, "default"):
        return BG if is_bg else FG
    if isinstance(spec, str):
        spec = spec.lower()
    if spec in NAMED:
        return NAMED[spec]
    if isinstance(spec, str) and spec in XTERM256:
        return XTERM256[spec]
    if (
        isinstance(spec, str)
        and len(spec) in (3, 6)
        and all(c in "0123456789abcdef" for c in spec)
    ):
        n = int(spec, 16)
        if len(spec) == 3:
            n = int("".join(c * 2 for c in spec), 16)
        return ((n >> 16) & 255, (n >> 8) & 255, n & 255)
    return BG if is_bg else FG


def _snapshot_cells(screen, lock=None):
    def read():
        rows = []
        for y in range(ROWS):
            row_buf = screen.buffer[y]
            rows.append(
                [
                    (
                        cell.data,
                        cell.fg,
                        cell.bg,
                        cell.bold,
                        cell.reverse,
                        getattr(cell, "dim", False),
                    )
                    for cell in (row_buf[x] for x in range(COLS))
                ]
            )
        return rows

    if lock is not None:
        with lock:
            return read()
    return read()


def _snapshot_lines(screen, lock=None):
    if lock is not None:
        with lock:
            return list(screen.display)
    return list(screen.display)


def find_box_bounds(screen, title_substr, pad_x=2, pad_y=1, lock=None):
    """Locate the enclosing plain box-drawing rectangle containing `title_substr`
    on its top border, and return clamped inclusive-exclusive cell bounds
    `(x0, y0, x1, y1)`. Falls back to full screen with a warning if not found.
    """
    lines = _snapshot_lines(screen, lock)
    stop_left = frozenset(("┐", "│", "┘", "└"))
    stop_right = frozenset(("┌", "│", "┘", "└"))

    for row, line in enumerate(lines):
        start = 0
        while True:
            idx = line.find(title_substr, start)
            if idx == -1:
                break
            start = idx + 1

            x0 = None
            for col in range(idx - 1, -1, -1):
                ch = line[col]
                if ch == "┌":
                    x0 = col
                    break
                if ch in stop_left:
                    break
            if x0 is None:
                continue

            x1 = None
            end_title = idx + len(title_substr)
            for col in range(end_title, len(line)):
                ch = line[col]
                if ch == "┐":
                    x1 = col
                    break
                if ch in stop_right:
                    break
            if x1 is None:
                continue

            for by in range(row + 1, len(lines)):
                bline = lines[by]
                if x0 >= len(bline) or x1 >= len(bline):
                    break
                if bline[x0] == "└" and bline[x1] == "┘":
                    sides_ok = all(
                        x0 < len(lines[y])
                        and x1 < len(lines[y])
                        and lines[y][x0] == "│"
                        and lines[y][x1] == "│"
                        for y in range(row + 1, by)
                    )
                    if sides_ok:
                        cx0 = max(0, x0 - pad_x)
                        cy0 = max(0, row - pad_y)
                        cx1 = min(COLS, x1 + 1 + pad_x)
                        cy1 = min(ROWS, by + 1 + pad_y)
                        return (cx0, cy0, cx1, cy1)
                    break

    print(
        f"warning: box bounds not found for {title_substr!r}; using full screen",
        file=sys.stderr,
        flush=True,
    )
    return (0, 0, COLS, ROWS)


def render_png(screen, path, crop_cells=None, fonts=None, lock=None):
    """Render `screen` (optionally cropped to cell bounds) to a PNG file."""
    if fonts is None:
        fonts = load_fonts()
    cells = _snapshot_cells(screen, lock)

    cell_w, cell_h = CELL_W * SCALE, CELL_H * SCALE
    w, h = COLS * cell_w, ROWS * cell_h
    img = Image.new("RGB", (w, h), BG)
    draw = ImageDraw.Draw(img)

    f_reg = fonts["regular"]
    f_bold = fonts["bold"]
    f_braille = fonts["braille"]
    b_dx = fonts["braille_dx"]
    b_dy = fonts["braille_dy"]

    for y, row_cells in enumerate(cells):
        py = y * cell_h
        for x, (ch, raw_fg, raw_bg, is_bold, is_reverse, is_dim) in enumerate(row_cells):
            px = x * cell_w
            fg = color(raw_fg, is_bg=False)
            bg = color(raw_bg, is_bg=True)
            if is_reverse:
                fg, bg = bg, fg
            if is_dim:
                fg = tuple((fc * 2 + bc) // 3 for fc, bc in zip(fg, bg))

            # Always paint non-default cell backgrounds BEFORE skipping spaces
            # so reversed highlight bars render solid with zero gaps.
            if bg != BG:
                draw.rectangle([px, py, px + cell_w - 1, py + cell_h - 1], fill=bg)

            if ch in (" ", "", "\u2800"):
                continue

            if "\u2800" < ch <= "\u28ff":
                draw.text(
                    (px + b_dx, py + b_dy),
                    ch,
                    font=f_braille,
                    fill=fg,
                    anchor="la",
                )
            else:
                font = f_bold if is_bold else f_reg
                draw.text((px, py), ch, font=font, fill=fg, anchor="la")

    if crop_cells is not None:
        x0, y0, x1, y1 = crop_cells
        cx0 = max(0, min(COLS, int(x0)))
        cy0 = max(0, min(ROWS, int(y0)))
        cx1 = max(cx0, min(COLS, int(x1)))
        cy1 = max(cy0, min(ROWS, int(y1)))
        if cx1 <= cx0 or cy1 <= cy0:
            print(
                f"warning: degenerate crop_cells {crop_cells!r}; using full screen",
                file=sys.stderr,
                flush=True,
            )
        else:
            img = img.crop((cx0 * cell_w, cy0 * cell_h, cx1 * cell_w, cy1 * cell_h))

    img.save(path)
    out_w, out_h = img.size
    print(f"wrote {path} ({out_w}x{out_h})", flush=True)


def parse_args(argv=None):
    parser = argparse.ArgumentParser(
        description="Capture README screenshots from a headless RIONT binary."
    )
    parser.add_argument(
        "--binary",
        default=DEFAULT_EXE,
        help="Path to the compiled riont binary (default: %(default)s)",
    )
    parser.add_argument(
        "--out-dir",
        default=DEFAULT_OUT,
        help="Output directory for generated PNGs (default: %(default)s)",
    )
    return parser.parse_args(argv)


def validate_binary(binary_path):
    if not os.path.exists(binary_path):
        raise SystemExit(f"error: binary does not exist: {binary_path}")
    if not os.path.isfile(binary_path):
        raise SystemExit(f"error: binary path is not a file: {binary_path}")
    if os.name != "nt" and not os.access(binary_path, os.X_OK):
        raise SystemExit(f"error: binary is not executable: {binary_path}")


def wait_for_server(server, host, port, timeout=10.0):
    end = time.time() + timeout
    while time.time() < end:
        if server.poll() is not None:
            raise CaptureError(
                f"test server exited early with code {server.returncode}"
            )
        try:
            with socket.create_connection((host, port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.05)
    raise CaptureError(
        f"timed out waiting for NT4 server on {host}:{port} after {timeout:.1f}s"
    )


def _read_log_tail(path, max_lines=20):
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            lines = fh.read().splitlines()
        return lines[-max_lines:]
    except OSError:
        return []


def tree_pane_lines(lines):
    """Slice left TOPIC TREE rows (excluding INSPECT dock and Watchlist)."""
    right_bound = max(20, (COLS * 4) // 10)
    out = []
    for ln in lines[1:-1]:
        chunk = ln[:right_bound]
        if " INSPECT " in chunk:
            break
        out.append(chunk)
    return out


def tree_cursor_row(lines):
    for i, ln in enumerate(tree_pane_lines(lines)):
        if "> " in ln:
            return i
    return None


def verify_outputs(paths):
    for path in paths:
        if not os.path.isfile(path):
            raise CaptureError(f"expected screenshot missing: {path}")
        size = os.path.getsize(path)
        if size <= 1024:
            raise CaptureError(
                f"screenshot unexpectedly small ({size} bytes): {path}"
            )
        with Image.open(path) as img:
            dims = img.size
            img.verify()
        print(
            f"verified {path}: {dims[0]}x{dims[1]}, {size} bytes",
            flush=True,
        )


def _stop_process(proc, label, graceful_wait=2.0):
    if proc is None:
        return
    if proc.poll() is not None:
        return
    try:
        proc.terminate()
    except OSError:
        pass
    try:
        proc.wait(timeout=graceful_wait)
        return
    except subprocess.TimeoutExpired:
        pass
    except OSError:
        return
    try:
        proc.kill()
        proc.wait(timeout=5.0)
    except (OSError, subprocess.TimeoutExpired) as exc:
        print(f"warning: failed to stop {label}: {exc}", file=sys.stderr, flush=True)


def run_capture(binary, out_dir):
    if not os.path.isfile(SERVER):
        raise SystemExit(f"error: test server script not found: {SERVER}")

    fonts = load_fonts()
    os.makedirs(out_dir, exist_ok=True)

    main_png = os.path.join(out_dir, "screenshot-main.png")
    field_png = os.path.join(out_dir, "screenshot-field.png")
    palette_png = os.path.join(out_dir, "screenshot-palette.png")

    with tempfile.TemporaryDirectory(prefix="riont-screenshot-") as tmpdir:
        cfg_path = os.path.join(tmpdir, "config.json")
        server_log_path = os.path.join(tmpdir, "server.log")
        riont_log_path = os.path.join(tmpdir, "riont.log")

        with open(cfg_path, "w", encoding="utf-8") as fh:
            json.dump(SHOWCASE_CONFIG, fh, indent=2)

        server = None
        proc = None
        reader_thread = None
        recent_keys = []
        screen = pyte.Screen(COLS, ROWS)
        stream = pyte.Stream()
        stream.attach(screen)
        lock = threading.Lock()
        decoder = codecs.getincrementaldecoder("utf-8")()

        def get_lines():
            return _snapshot_lines(screen, lock)

        def get_text():
            return "\n".join(get_lines())

        def dump_failure(desc):
            print("\n" + "=" * 78, file=sys.stderr)
            print(f"SCREENSHOT CAPTURE FAILED: {desc}", file=sys.stderr)
            print(f"recent keys: {recent_keys[-20:]}", file=sys.stderr)
            print("---- screen buffer ----", file=sys.stderr)
            for ln in get_lines():
                print(f"|{ln}|", file=sys.stderr)
            for label, log_path in (
                ("riont stderr", riont_log_path),
                ("server stderr", server_log_path),
            ):
                tail = _read_log_tail(log_path)
                if tail:
                    print(f"---- {label} ----", file=sys.stderr)
                    for line in tail:
                        print(line, file=sys.stderr)
            print("=" * 78 + "\n", file=sys.stderr, flush=True)

        def wait(pred, timeout=15.0):
            end = time.time() + timeout
            while True:
                if pred():
                    return True
                if proc is not None and proc.poll() is not None:
                    return pred()
                if time.time() >= end:
                    return False
                time.sleep(0.05)

        def require(pred, desc, timeout=10.0):
            if wait(pred, timeout=timeout):
                return
            suffix = ""
            if proc is not None and proc.poll() is not None:
                suffix = f" (riont exited with code {proc.returncode})"
            dump_failure(f"{desc}{suffix}")
            raise CaptureError(f"{desc}{suffix}")

        def send(keys):
            recent_keys.append(keys)
            try:
                proc.stdin.write((keys + "\n").encode("utf-8"))
                proc.stdin.flush()
            except OSError as exc:
                dump_failure(f"failed sending key {keys!r}: {exc}")
                raise CaptureError(f"failed sending key {keys!r}: {exc}") from exc

        try:
            with open(server_log_path, "w", encoding="utf-8") as server_log, open(
                riont_log_path, "w", encoding="utf-8"
            ) as riont_log:
                server = subprocess.Popen(
                    [sys.executable, SERVER],
                    cwd=tmpdir,
                    stdout=subprocess.DEVNULL,
                    stderr=server_log,
                )
                try:
                    wait_for_server(server, HOST, PORT, timeout=10.0)
                except CaptureError as exc:
                    dump_failure(str(exc))
                    raise

                env = dict(
                    os.environ,
                    RIONT_HEADLESS="1",
                    RIONT_SIZE=f"{COLS}x{ROWS}",
                    RIONT_CONFIG=cfg_path,
                )
                proc = subprocess.Popen(
                    [binary, TARGET],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=riont_log,
                    env=env,
                    cwd=tmpdir,
                )

                def reader():
                    while True:
                        chunk = proc.stdout.read1(65536)
                        if not chunk:
                            break
                        decoded = decoder.decode(chunk)
                        if decoded:
                            with lock:
                                stream.feed(decoded)

                reader_thread = threading.Thread(target=reader, daemon=True)
                reader_thread.start()

                # 1. Connected with live telemetry and Hz samples.
                require(
                    lambda: (
                        "[CONNECTED (" in get_lines()[0]
                        and "SmartDashboard" in get_text()
                        and "Hz" in get_text()
                    ),
                    "connected with SmartDashboard telemetry and Hz",
                    timeout=20.0,
                )

                # 2. Activate preset slot 1 ([1:Match]).
                send("1")
                require(
                    lambda: (
                        "[1:Match]" in get_lines()[0] or "Match" in get_lines()[0]
                    ),
                    "preset slot 1 ([1:Match]) active in HUD",
                    timeout=5.0,
                )

                # 3. Position tree cursor on SmartDashboard, expand, and select a topic.
                def on_smart_dashboard():
                    return any(
                        "> " in ln and "SmartDashboard" in ln
                        for ln in tree_pane_lines(get_lines())
                    )

                for _ in range(10):
                    if on_smart_dashboard():
                        break
                    prev_row = tree_cursor_row(get_lines())
                    send("j")
                    wait(
                        lambda r=prev_row: (
                            on_smart_dashboard()
                            or tree_cursor_row(get_lines()) != r
                        ),
                        timeout=0.5,
                    )
                require(
                    on_smart_dashboard,
                    "tree cursor positioned on SmartDashboard",
                    timeout=3.0,
                )

                send("l")
                require(
                    lambda: any(
                        "Battery Voltage" in ln
                        for ln in tree_pane_lines(get_lines())
                    ),
                    "Battery Voltage visible in expanded SmartDashboard subtree",
                    timeout=5.0,
                )

                prev_row = tree_cursor_row(get_lines())
                send("j")
                wait(
                    lambda r=prev_row: tree_cursor_row(get_lines()) != r,
                    timeout=1.0,
                )
                require(
                    lambda: all(
                        label in get_text()
                        for label in ("Path:", "Type:", "Rate:", "Value:")
                    ),
                    "INSPECT dock populated with live topic metadata",
                    timeout=5.0,
                )

                # Let Hz rates and pose trail dots stabilize.
                time.sleep(2.5)
                require(
                    lambda: all(
                        tok in get_text()
                        for tok in ("SmartDashboard", "INSPECT", "WATCHLIST")
                    ),
                    "main dashboard panes visible",
                    timeout=5.0,
                )
                render_png(screen, main_png, fonts=fonts, lock=lock)

                # 4. Enlarged field view: focus Watchlist, jump to pose card, press f.
                send("TAB")
                time.sleep(0.2)
                send("G")
                time.sleep(0.2)
                send("f")
                require(
                    lambda: "FIELD VIEW" in get_text(),
                    "FIELD VIEW overlay opened",
                    timeout=8.0,
                )
                time.sleep(0.6)
                field_bounds = find_box_bounds(
                    screen, "FIELD VIEW", pad_x=1, pad_y=1, lock=lock
                )
                render_png(
                    screen,
                    field_png,
                    crop_cells=field_bounds,
                    fonts=fonts,
                    lock=lock,
                )

                # 5. Command palette filtered to "set".
                send("ESC")
                require(
                    lambda: "FIELD VIEW" not in get_text(),
                    "FIELD VIEW overlay closed",
                    timeout=5.0,
                )
                send(":")
                require(
                    lambda: any(
                        " commands " in ln and "┌" in ln and "┐" in ln
                        for ln in get_lines()
                    ),
                    "command palette opened",
                    timeout=5.0,
                )
                for ch in ("s", "e", "t"):
                    send(ch)
                    time.sleep(0.08)
                require(
                    lambda: "Settings: Open Configuration" in get_text(),
                    "command palette filtered to Settings: Open Configuration",
                    timeout=5.0,
                )
                time.sleep(0.15)
                palette_bounds = find_box_bounds(
                    screen, "commands", pad_x=2, pad_y=1, lock=lock
                )
                render_png(
                    screen,
                    palette_png,
                    crop_cells=palette_bounds,
                    fonts=fonts,
                    lock=lock,
                )
        finally:
            if proc is not None and proc.poll() is None and proc.stdin is not None:
                try:
                    proc.stdin.write(b"ESC\nESC\nq\n")
                    proc.stdin.flush()
                except OSError:
                    pass
                try:
                    proc.stdin.close()
                except OSError:
                    pass
                try:
                    proc.wait(timeout=2.0)
                except (subprocess.TimeoutExpired, OSError):
                    pass
            _stop_process(proc, "riont", graceful_wait=3.0)
            _stop_process(server, "test server", graceful_wait=5.0)
            if reader_thread is not None:
                reader_thread.join(timeout=2.0)
            if proc is not None and proc.stdout is not None and (
                reader_thread is None or not reader_thread.is_alive()
            ):
                try:
                    proc.stdout.close()
                except (OSError, ValueError):
                    pass

    verify_outputs((main_png, field_png, palette_png))


def main(argv=None):
    args = parse_args(argv)
    binary = os.path.abspath(args.binary)
    out_dir = os.path.abspath(args.out_dir)
    validate_binary(binary)
    try:
        run_capture(binary, out_dir)
    except CaptureError as exc:
        print(f"error: {exc}", file=sys.stderr, flush=True)
        sys.exit(1)
    except RuntimeError as exc:
        print(f"error: {exc}", file=sys.stderr, flush=True)
        sys.exit(1)


if __name__ == "__main__":
    main()
