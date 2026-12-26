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

TOAST_TAGS = ("[SUCCESS]", "[INFO]", "[WARN]", "[ERROR]")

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
    "Menlo.ttc",
    "Monaco.ttf",
    "consola.ttf",
)
BOLD_CANDIDATES = (
    "DejaVuSansMono-Bold.ttf",
    "LiberationMono-Bold.ttf",
    "FreeMonoBold.ttf",
    "Menlo.ttc",
    "consolab.ttf",
)
BRAILLE_CANDIDATES = (
    "NotoSansSymbols2-Regular.ttf",
    "DejaVuSans.ttf",
    "FreeMono.ttf",
    "unifont.otf",
    "Apple Braille.ttf",
    "seguisym.ttf",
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
    "Linux: install fonts-dejavu-core (Debian/Ubuntu) or dejavu-sans-mono-fonts "
    "(Fedora/RHEL). macOS: Menlo/Monaco should be preinstalled. "
    "Windows: Consolas should be preinstalled."
)
BRAILLE_HINT = (
    "Linux: install fonts-noto-core or fonts-dejavu-core (Debian/Ubuntu). "
    "macOS: Apple Braille should be preinstalled. "
    "Windows: Segoe UI Symbol should be preinstalled."
)

# Keep botpose_wpiblue LAST so TAB + G + f always lands on the field pose card.
SHOWCASE_TOPICS = [
    "SmartDashboard/Battery Voltage",
    "SmartDashboard/Shooter RPM",
    "SmartDashboard/kP",
    "SmartDashboard/Compressor Enabled",
    "SmartDashboard/Autonomous Routine",
    "Swerve/Module Velocities",
    "Swerve/Wheel Faults",
    "SmartDashboard/botpose_wpiblue",
]

SHOWCASE_CONFIG = {
    "last_target": TARGET,
    "last_view": list(SHOWCASE_TOPICS),
    "saved_targets": [
        {"name": "Simulation", "ip": "127.0.0.1:5810"},
        {"name": "USB Tether", "ip": "172.22.11.2"},
    ],
    "preset_slots": {
        "1": {
            "name": "Match",
            "topics": list(SHOWCASE_TOPICS),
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
    """Raised when validation, environment setup, or a capture assertion fails."""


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


def iter_fonts(candidates, index=None):
    """Yield unique matching font paths in `candidates` priority order."""
    if index is None:
        index = _index_fonts()
    found, found_ci = index
    seen = set()
    for name in candidates:
        path = found.get(name) or found_ci.get(name.lower())
        if path is not None and path not in seen:
            seen.add(path)
            yield path


def find_font(candidates, label, install_hint, index=None):
    """Resolve the highest-priority font file from `candidates`."""
    for path in iter_fonts(candidates, index=index):
        return path
    raise CaptureError(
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


def _load_braille_font(candidates, cell_w, cell_h, index):
    """Pick the first candidate font that loads and renders non-empty \u28ff."""
    tried = []
    for path in iter_fonts(candidates, index=index):
        tried.append(path)
        try:
            size = FONT_SIZE * SCALE
            font = ImageFont.truetype(path, size)
            dx, dy, bw, bh = _measure_braille_offset(font, cell_w, cell_h)
            if bw <= 0 or bh <= 0:
                continue
            if bw > cell_w or bh > cell_h:
                fit = min((cell_w - 2) / max(1, bw), (cell_h - 2) / max(1, bh))
                size = max(8, int(size * fit))
                font = ImageFont.truetype(path, size)
                dx, dy, bw, bh = _measure_braille_offset(font, cell_w, cell_h)
                if bw <= 0 or bh <= 0:
                    continue
            return font, dx, dy
        except OSError:
            continue
    raise CaptureError(
        f"missing usable braille font rendering \\u28ff "
        f"(candidates: {', '.join(candidates)}; tried: {', '.join(tried) or 'none'}). "
        f"{BRAILLE_HINT}"
    )


def load_fonts():
    """Discover and load regular mono, bold mono, and braille fonts."""
    index = _index_fonts()
    mono_path = find_font(MONO_CANDIDATES, "regular monospace", MONO_HINT, index)
    bold_path = find_font(BOLD_CANDIDATES, "bold monospace", MONO_HINT, index)

    cell_w, cell_h = CELL_W * SCALE, CELL_H * SCALE
    regular = ImageFont.truetype(mono_path, FONT_SIZE * SCALE)
    bold = ImageFont.truetype(bold_path, FONT_SIZE * SCALE)
    braille, braille_dx, braille_dy = _load_braille_font(
        BRAILLE_CANDIDATES, cell_w, cell_h, index
    )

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


def _snapshot_frame(screen, lock=None):
    """Capture `(display_lines, cells)` atomically under `lock`."""
    def read():
        lines = list(screen.display)
        cells = []
        for y in range(ROWS):
            row_buf = screen.buffer[y]
            cells.append(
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
        return lines, cells

    if lock is not None:
        with lock:
            return read()
    return read()


def _snapshot_lines(screen, lock=None):
    if lock is not None:
        with lock:
            return list(screen.display)
    return list(screen.display)


def _locate_box_bounds(lines, title_substr, pad_x=2, pad_y=1):
    """Locate the enclosing plain box-drawing rectangle containing `title_substr`
    on its top border, returning clamped `(x0, y0, x1, y1)` or `None`.
    """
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

    return None


def find_box_bounds(screen, title_substr, pad_x=2, pad_y=1, lock=None, lines=None):
    """Locate the enclosing plain box-drawing rectangle containing `title_substr`
    on its top border, and return clamped inclusive-exclusive cell bounds
    `(x0, y0, x1, y1)`. Falls back to full screen with a warning if not found.
    """
    if lines is None:
        lines = _snapshot_lines(screen, lock)
    bounds = _locate_box_bounds(lines, title_substr, pad_x=pad_x, pad_y=pad_y)
    if bounds is not None:
        return bounds
    print(
        f"warning: box bounds not found for {title_substr!r}; using full screen",
        file=sys.stderr,
        flush=True,
    )
    return (0, 0, COLS, ROWS)


def box_text(lines, title_substr):
    """Return joined interior text of the box titled `title_substr`, or ''."""
    bounds = _locate_box_bounds(lines, title_substr, pad_x=0, pad_y=0)
    if bounds is None:
        return ""
    x0, y0, x1, y1 = bounds
    return "\n".join(line[x0 + 1 : x1 - 1] for line in lines[y0 + 1 : y1 - 1])


def render_png(screen, path, crop_cells=None, fonts=None, lock=None, cells=None):
    """Render `screen` (or pre-snapshotted `cells`) optionally cropped to a PNG."""
    if fonts is None:
        fonts = load_fonts()
    if cells is None:
        _lines, cells = _snapshot_frame(screen, lock)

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
        raise CaptureError(f"binary does not exist: {binary_path}")
    if not os.path.isfile(binary_path):
        raise CaptureError(f"binary path is not a file: {binary_path}")
    if os.name != "nt" and not os.access(binary_path, os.X_OK):
        raise CaptureError(f"binary is not executable: {binary_path}")


def validate_out_dir(out_dir):
    if os.path.exists(out_dir) and not os.path.isdir(out_dir):
        raise CaptureError(f"output path exists and is not a directory: {out_dir}")


def ensure_port_free(host, port):
    try:
        with socket.create_connection((host, port), timeout=0.2):
            pass
    except OSError:
        return
    raise CaptureError(
        f"port {host}:{port} is already in use; stop the existing NT4 server and retry"
    )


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
    header_idx = None
    right_col = None
    for idx, ln in enumerate(lines):
        pos = ln.find(" TOPIC TREE")
        if pos != -1:
            header_idx = idx
            col = ln.find("┐", pos)
            if col > 1:
                right_col = col
            break
    if header_idx is None:
        return []
    start = header_idx + 1
    if right_col is None:
        if start < len(lines):
            col = lines[start].find("│", 1)
            if col > 1:
                right_col = col
        if right_col is None:
            right_col = max(20, (COLS * 35) // 100)
    out = []
    for ln in lines[start:]:
        chunk = ln[1:right_col]
        if " INSPECT " in chunk or ln.startswith("└"):
            break
        out.append(chunk)
    return out


def inspect_pane_text(lines):
    """Slice left INSPECT dock interior rows and return joined text."""
    header_idx = None
    right_col = None
    stop_right = frozenset(("┌", "│", "┘", "└"))
    for idx, ln in enumerate(lines):
        if not ln.startswith("┌"):
            continue
        end_col = -1
        scan_limit = len(ln)
        for col in range(1, len(ln)):
            ch = ln[col]
            if ch == "┐":
                end_col = col
                scan_limit = col
                break
            if ch in stop_right:
                scan_limit = col
                break
        pos = ln.find(" INSPECT ", 0, scan_limit)
        if pos != -1:
            header_idx = idx
            if end_col > 1:
                right_col = end_col
            break
    if header_idx is None:
        return ""
    start = header_idx + 1
    if right_col is None:
        default_right = max(20, (COLS * 35) // 100)
        max_right = default_right + 4
        if start < len(lines):
            col = lines[start].find("│", 1)
            if 1 < col <= max_right:
                right_col = col
        if right_col is None:
            right_col = default_right
    out = []
    for ln in lines[start:]:
        if ln.startswith("└"):
            break
        out.append(ln[1:right_col])
    return "\n".join(out)


def tree_cursor_row(lines):
    for i, ln in enumerate(tree_pane_lines(lines)):
        if "> " in ln:
            return i
    return None


def has_toast(lines):
    """Return True if any transient toast box tag is currently rendered."""
    return any(tag in ln for ln in lines for tag in TOAST_TAGS)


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
            if img.format != "PNG":
                raise CaptureError(
                    f"unexpected image format {img.format!r} (expected PNG): {path}"
                )
            dims = img.size
            img.verify()
        # Re-open after verify() to force a full pixel decode.
        with Image.open(path) as img:
            if img.format != "PNG":
                raise CaptureError(
                    f"unexpected image format {img.format!r} (expected PNG): {path}"
                )
            img.load()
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
        raise CaptureError(f"test server script not found: {SERVER}")

    validate_out_dir(out_dir)
    ensure_port_free(HOST, PORT)
    fonts = load_fonts()
    try:
        os.makedirs(out_dir, exist_ok=True)
    except OSError as exc:
        raise CaptureError(f"failed to create output directory {out_dir}: {exc}") from exc

    names = (
        "screenshot-main.png",
        "screenshot-field.png",
        "screenshot-palette.png",
    )

    with tempfile.TemporaryDirectory(
        prefix="riont-screenshot-"
    ) as tmpdir, tempfile.TemporaryDirectory(
        prefix=".riont-screenshot-stage-", dir=out_dir
    ) as stage_dir:
        cfg_path = os.path.join(tmpdir, "config.json")
        server_log_path = os.path.join(tmpdir, "server.log")
        riont_log_path = os.path.join(tmpdir, "riont.log")

        staged_main, staged_field, staged_palette = (
            os.path.join(stage_dir, name) for name in names
        )

        with open(cfg_path, "w", encoding="utf-8") as fh:
            json.dump(SHOWCASE_CONFIG, fh, indent=2)

        server = None
        proc = None
        reader_thread = None
        reader_error = [None]
        recent_keys = []
        screen = pyte.Screen(COLS, ROWS)
        stream = pyte.Stream()
        stream.attach(screen)
        lock = threading.Lock()
        decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")

        def get_lines():
            return _snapshot_lines(screen, lock)

        def get_snapshot():
            return _snapshot_frame(screen, lock)

        def get_text():
            return "\n".join(get_lines())

        def dump_failure(desc):
            print("\n" + "=" * 78, file=sys.stderr)
            print(f"SCREENSHOT CAPTURE FAILED: {desc}", file=sys.stderr)
            print(f"recent keys: {recent_keys[-20:]}", file=sys.stderr)
            if reader_error[0] is not None:
                print(
                    f"reader thread error: {reader_error[0]!r}", file=sys.stderr
                )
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
                if reader_error[0] is not None:
                    return False
                if proc is not None and proc.poll() is not None:
                    return pred()
                if time.time() >= end:
                    return False
                time.sleep(0.05)

        def require(pred, desc, timeout=10.0):
            if wait(pred, timeout=timeout):
                return
            suffix = ""
            if reader_error[0] is not None:
                suffix = f" (reader error: {reader_error[0]})"
            elif proc is not None and proc.poll() is not None:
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
                    try:
                        while True:
                            chunk = proc.stdout.read1(65536)
                            if not chunk:
                                break
                            decoded = decoder.decode(chunk)
                            if decoded:
                                with lock:
                                    stream.feed(decoded)
                    except Exception as exc:
                        reader_error[0] = exc

                reader_thread = threading.Thread(target=reader, daemon=True)
                reader_thread.start()

                # 1. Connected with live telemetry and Hz samples (single snapshot).
                def connected_ready():
                    lines = get_lines()
                    tree_text = "\n".join(tree_pane_lines(lines))
                    return (
                        "[CONNECTED (" in lines[0]
                        and all(
                            folder in tree_text
                            for folder in ("FMSInfo", "SmartDashboard", "Swerve")
                        )
                        and "Hz" in "\n".join(lines)
                    )

                require(
                    connected_ready,
                    "connected with root folders in TOPIC TREE and Hz",
                    timeout=20.0,
                )

                # 2. Activate preset slot 1 ([1:Match]).
                send("1")
                require(
                    lambda: "[1:Match]" in get_lines()[0],
                    "preset slot 1 ([1:Match]) active in HUD",
                    timeout=5.0,
                )

                # 3. Jump to SmartDashboard/Battery Voltage via search ('/' works
                # globally from Watchlist; RET focuses Tree, expands SmartDashboard,
                # selects the topic, and populates INSPECT).
                send("/")
                require(
                    lambda: "search —" in get_text(),
                    "search overlay open",
                    timeout=5.0,
                )
                send("Battery")

                def search_query_matched():
                    rows = box_text(get_lines(), "search —").splitlines()
                    return (
                        bool(rows)
                        and rows[0].rstrip() == "/Battery"
                        and any(
                            "SmartDashboard/Battery Voltage" in row
                            for row in rows[1:]
                        )
                    )

                require(
                    search_query_matched,
                    "search query '/Battery' matched SmartDashboard/Battery Voltage",
                    timeout=5.0,
                )
                send("RET")

                def tree_jumped_to_battery():
                    lines = get_lines()
                    return (
                        "search —" not in "\n".join(lines)
                        and any(
                            "> " in ln and "Battery Voltage" in ln
                            for ln in tree_pane_lines(lines)
                        )
                    )

                require(
                    tree_jumped_to_battery,
                    "tree cursor jumped to expanded SmartDashboard/Battery Voltage",
                    timeout=5.0,
                )

                def inspect_has_battery():
                    inspect_text = inspect_pane_text(get_lines())
                    return all(
                        label in inspect_text
                        for label in (
                            "SmartDashboard/Battery Voltage",
                            "Path:",
                            "Type:",
                            "Rate:",
                            "Value:",
                        )
                    )

                require(
                    inspect_has_battery,
                    "INSPECT dock populated with SmartDashboard/Battery Voltage metadata",
                    timeout=5.0,
                )

                # Let Hz rates and pose trail dots stabilize, and wait for toast to clear.
                time.sleep(2.5)
                require(
                    lambda: not has_toast(get_lines()),
                    "transient toast cleared before main screenshot",
                    timeout=8.0,
                )
                main_lines, main_cells = get_snapshot()
                main_text = "\n".join(main_lines)
                if not all(
                    tok in main_text
                    for tok in ("SmartDashboard", "INSPECT", "WATCHLIST")
                ) or has_toast(main_lines):
                    dump_failure("main dashboard panes visible without toast")
                    raise CaptureError("main dashboard panes visible without toast")
                render_png(
                    screen, staged_main, fonts=fonts, cells=main_cells
                )

                # 4. Enlarged field view: focus Watchlist, jump to pose card, press f.
                send("TAB")
                require(
                    lambda: tree_cursor_row(get_lines()) is None,
                    "focus moved to WATCHLIST",
                    timeout=5.0,
                )
                send("G")
                require(
                    lambda: (
                        "SmartDashboard/botpose_wpiblue"
                        in inspect_pane_text(get_lines())
                    ),
                    "watchlist cursor moved to botpose_wpiblue",
                    timeout=5.0,
                )
                send("f")
                require(
                    lambda: "FIELD VIEW" in get_text(),
                    "FIELD VIEW overlay opened",
                    timeout=8.0,
                )
                time.sleep(0.6)
                require(
                    lambda: not has_toast(get_lines()),
                    "transient toast cleared before field screenshot",
                    timeout=8.0,
                )
                field_lines, field_cells = get_snapshot()
                field_bounds = find_box_bounds(
                    screen, "FIELD VIEW", pad_x=0, pad_y=0, lines=field_lines
                )
                render_png(
                    screen,
                    staged_field,
                    crop_cells=field_bounds,
                    fonts=fonts,
                    cells=field_cells,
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
                send("set")

                def palette_filtered_to_set():
                    text = get_text()
                    return (
                        "> set" in text
                        and "Settings: Open Configuration" in text
                    )

                require(
                    palette_filtered_to_set,
                    "command palette filtered to '> set' / Settings: Open Configuration",
                    timeout=5.0,
                )
                palette_lines, palette_cells = get_snapshot()
                palette_bounds = find_box_bounds(
                    screen, " commands ", pad_x=0, pad_y=0, lines=palette_lines
                )
                render_png(
                    screen,
                    staged_palette,
                    crop_cells=palette_bounds,
                    fonts=fonts,
                    cells=palette_cells,
                )
        finally:
            if proc is not None and proc.stdin is not None:
                if proc.poll() is None:
                    try:
                        proc.stdin.write(b"ESC\nESC\nq\n")
                        proc.stdin.flush()
                    except OSError:
                        pass
                try:
                    proc.stdin.close()
                except (OSError, ValueError):
                    pass
                if proc.poll() is None:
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

        # Validate all staged PNGs completely before promoting any into out_dir.
        verify_outputs((staged_main, staged_field, staged_palette))
        for name in names:
            src = os.path.join(stage_dir, name)
            dst = os.path.join(out_dir, name)
            os.replace(src, dst)
            print(f"promoted {dst}", flush=True)


def main(argv=None):
    args = parse_args(argv)
    binary = os.path.abspath(args.binary)
    out_dir = os.path.abspath(args.out_dir)
    try:
        validate_binary(binary)
        validate_out_dir(out_dir)
        run_capture(binary, out_dir)
    except CaptureError as exc:
        print(f"error: {exc}", file=sys.stderr, flush=True)
        sys.exit(1)


if __name__ == "__main__":
    main()
