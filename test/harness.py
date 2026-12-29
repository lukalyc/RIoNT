"""End-to-end contract harness — RIONT dashboard.

Design (read this before editing — the rules keep agent time low):

1. CONTRACT, NOT COPY. This harness verifies what crosses the process
   boundary: values the fake robot receives (ntcore subscriber round-trips),
   values the server published that appear on screen, HUD state
   transitions, watchlist counts, and config-file side effects. It NEVER
   asserts on exact UI wording, hint lines, geometry constants, or colors —
   that is the job of the in-process Rust tests (`cargo test`, see
   src/tests_tui.rs). If a wording change breaks this harness, the harness
   is wrong, not the code.

2. WAIT, DON'T SLEEP. Every interaction is `tap(keys, expect)` /
   `wait_until(cond)` — poll for the expected state with a generous
   timeout. There are no fixed sleeps between action and assertion. A slow
   machine changes nothing; a real regression times out once and fails
   fast.

3. FAIL FAST, SHOW EVERYTHING. The first failed check dumps the complete
   screen, the recent keystrokes, and aborts. Downstream checks of a
   stateful scenario are meaningless after an upstream failure; making an
   agent "fix" 40 cascade failures wastes time and teaches it to patch
   assertions. Set RIONT_HARNESS_CONTINUE=1 to run everything anyway
   (summary mode for final verification).

4. HERMETIC. The TUI under test runs with RIONT_CONFIG pointed at a scratch
   file, so runs never touch the developer's ~/.config/riont. A zombie NT4
   server from a crashed run is killed before the port is claimed.

Run:  conda run -n nt-tui-test python test/harness.py
"""
import codecs
import json
import math
import os
import queue
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

import pyte

import ntcore

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
IS_WIN = os.name == "nt"
EXE = os.path.join(ROOT, "target", "debug", "riont.exe" if IS_WIN else "riont")
SERVER = os.path.join(ROOT, "test", "server.py")
PY = sys.executable
COLS, ROWS = 120, 36
# ROADMAP 10: the suite used to test 120x36 only and a real rendering bug
# escaped that way. Secondary viewports run as second instances (same
# pattern as scenario_last_target_persist), asserting the same
# cross-process contracts at a very wide and a very short size.
WIDE_COLS, WIDE_ROWS = 200, 50
SHORT_COLS, SHORT_ROWS = 90, 20
TARGET = "127.0.0.1:5814"
PORT = 5814

# Hermetic config: the TUI writes here instead of ~/.config/riont.
CFG_PATH = os.path.join(ROOT, "test", "riont-harness-config.json")

os.environ["RIONT_DEBUG"] = "1"


def cargo_version():
    """Parse `version = "x.y.z"` from Cargo.toml — single source of truth."""
    with open(os.path.join(ROOT, "Cargo.toml")) as fh:
        m = re.search(r'^version\s*=\s*"([^"]+)"', fh.read(), re.M)
    return m.group(1) if m else None


def ensure_binary():
    """Build the debug binary if missing, so agents can't test a stale tree
    by accident and never have to remember this step."""
    if os.path.exists(EXE):
        return
    print("debug binary missing — running cargo build ...", flush=True)
    subprocess.run(["cargo", "build"], cwd=ROOT, check=True)
    assert os.path.exists(EXE), f"cargo build did not produce {EXE}"


# ---------------------------------------------------------------------------
# checking: fail fast, show everything
# ---------------------------------------------------------------------------

class HarnessFailure(Exception):
    pass


CURRENT = {"screen": lambda: "", "keys": []}


def full_screen():
    return CURRENT["screen"]()


def dump_context(reason):
    keys = CURRENT["keys"][-14:]
    print("\n" + "=" * 78, flush=True)
    print(f"CHECK FAILED: {reason}", flush=True)
    print("=" * 78)
    print(f"recent keystrokes: {keys}", flush=True)
    print("---- full screen at failure -------------------------------------")
    for ln in full_screen().splitlines():
        print(f"|{ln}|", flush=True)
    print("=" * 78 + "\n", flush=True)


def check(name, cond, detail=""):
    """Fail-fast assertion: dump the whole screen on failure and abort."""
    if cond:
        print(f"[PASS] {name}", flush=True)
        return
    dump_context(f"{name}   | {str(detail)[:300]}")
    if os.environ.get("RIONT_HARNESS_CONTINUE") == "1":
        print(f"[FAIL] {name}", flush=True)
        FAILED.append(name)
    else:
        raise HarnessFailure(name)


FAILED = []


def wait_until(cond, timeout=6.0, desc="condition", poll=0.05):
    """Poll `cond` until true. The ONLY synchronization primitive — no
    fixed sleeps between a keystroke and the assertion that follows it."""
    end = time.time() + timeout
    while True:
        try:
            if cond():
                return True
        except Exception:
            pass
        if time.time() >= end:
            return False
        time.sleep(poll)


# ---------------------------------------------------------------------------
# TUI driver
# ---------------------------------------------------------------------------

class Tui:
    """Headless TUI driver: stdin = key script, stdout = ANSI render."""

    def __init__(self, target=TARGET, cols=COLS, rows=ROWS):
        env = dict(
            os.environ,
            RIONT_HEADLESS="1",
            RIONT_SIZE=f"{cols}x{rows}",
            RIONT_CONFIG=CFG_PATH,
        )
        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.Stream()
        self.stream.attach(self.screen)
        self.decoder = codecs.getincrementaldecoder("utf-8")()
        self.proc = subprocess.Popen(
            [EXE, target],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            env=env,
            cwd=ROOT,
        )
        self.alive = True
        self.exitstatus = None
        self._thread = threading.Thread(target=self._read_loop, daemon=True)
        self._thread.start()

    def _read_loop(self):
        try:
            while True:
                d = self.proc.stdout.read1(65536)
                if not d:
                    break
                self.stream.feed(self.decoder.decode(d))
        except Exception:
            pass
        self.alive = False
        try:
            self.exitstatus = self.proc.wait(timeout=5)
        except Exception:
            pass

    WORD_TOKENS = ("UP", "DOWN", "LEFT", "RIGHT")

    def send(self, keys):
        """Send keys: one char = one key press. Control chars are encoded as
        tokens (RET/ESC/TAB/SPC); arrows as whole words ("DOWN")."""
        if not self.alive:
            return
        if keys in self.WORD_TOKENS:
            parts = [keys]
        elif keys == " ":
            parts = ["SPC"]
        elif " " in keys:
            parts = [p for p in keys.split(" ") if p in self.WORD_TOKENS]
        else:
            token_map = {"\r": "RET", "\x1b": "ESC", "\t": "TAB", " ": "SPC"}
            parts = [token_map.get(c, c) for c in keys]
        CURRENT["keys"].append(keys)
        try:
            self.proc.stdin.write(("\x1f".join(parts) + "\n").encode())
            self.proc.stdin.flush()
        except Exception:
            pass

    def tap(self, keys, expect, timeout=6.0, desc=None):
        """Send keys, then wait for the expected state. `expect` is a
        predicate over the Tui. This replaces send()+pump()+assert()."""
        self.send(keys)
        ok = wait_until(expect, timeout=timeout, desc=desc or repr(keys))
        if not ok and not os.environ.get("RIONT_HARNESS_CONTINUE") == "1":
            dump_context(f"tap({keys!r}) did not reach {desc or 'expected state'} within {timeout}s")
            raise HarnessFailure(f"tap {keys!r}")
        return ok

    # -- viewport accessors ------------------------------------------------

    def lines(self):
        return [ln.rstrip() for ln in self.screen.display]

    def text(self):
        return "\n".join(self.lines())

    def header(self):
        return self.lines()[0]

    def watchlist_count(self):
        m = re.search(r"WATCHLIST \((\d+)\)", self.text())
        return int(m.group(1)) if m else -1

    def tree_cursor_rows(self):
        return [i for i, ln in enumerate(self.lines()) if ln[1:3] == "> "]

    def canvas_seg(self, i):
        parts = self.lines()[i].split("│")
        return parts[-2] if len(parts) >= 5 else ""

    def braille_chars(self):
        return sum(
            1 for ch in self.text() if "\u2800" <= ch <= "\u28ff"
        )

    def close(self):
        try:
            self.proc.kill()
        except Exception:
            pass


# ---------------------------------------------------------------------------
# scenario grounding helpers (each scenario starts from a known state)
# ---------------------------------------------------------------------------

def is_connected_hud(header):
    # Whole-word check: "CONNECTED" is a substring of "DISCONNECTED".
    return bool(re.search(r"\bCONNECTED\b", header))


def wait_online(tui, timeout=15.0):
    return wait_until(lambda: is_connected_hud(tui.header()), timeout=timeout,
                      desc="CONNECTED")


def hud_topic_count(tui):
    """Topics the HUD reports (0 while the count still reads `0 topics`).

    Topic announcements arrive asynchronously AFTER the connect handshake,
    so a fresh Tui reaches CONNECTED before any topic exists. Content checks
    must poll this, never read the header once.
    """
    m = re.search(r"(\d+) topics", tui.header())
    return int(m.group(1)) if m else 0


def esc_to_tree(tui):
    """Esc always lands Normal/Tree focus (overlays close, watchlist
    returns focus). Wait for the tree hint line to prove it."""
    tui.send("\x1b")
    wait_until(lambda: tui.tree_cursor_rows(), timeout=4, desc="tree cursor visible")


def goto_topic(tui, query):
    """Search-jump onto a topic: deterministic cursor positioning. Waits
    for the overlay to CLOSE — the proof the jump actually ran."""
    tui.tap("/", lambda: "search —" in tui.text(), desc="search overlay")
    tui.send(query)
    tui.tap("\r", lambda: "search —" not in tui.text(), desc="jump landed")


def clear_watchlist(tui):
    """Reset to an empty watchlist via the palette (state-independent)."""
    tui.send(":")
    wait_until(lambda: "commands" in tui.text(), timeout=4, desc="palette")
    tui.send("clear")
    tui.send("\r")
    wait_until(lambda: tui.watchlist_count() == 0, timeout=5, desc="WATCHLIST (0)")
    esc_to_tree(tui)


# ---------------------------------------------------------------------------
# fake robot (real ntcore NT4 server) + harness subscriber
# ---------------------------------------------------------------------------

class Server:
    def __init__(self):
        self.p = None

    def start(self):
        _kill_port(PORT)
        self.log = open(os.path.join(ROOT, "test", "server.log"), "ab")
        self.p = subprocess.Popen([PY, SERVER], cwd=ROOT, stdout=self.log,
                                  stderr=self.log)
        assert wait_port(PORT), "server did not open port 5814"

    def stop(self):
        if self.p:
            self.p.terminate()
            try:
                self.p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.p.kill()
            self.p = None


def _kill_port(port):
    """Best-effort cleanup of a zombie server holding the port (crashed
    previous run). Cross-platform, tolerates missing tools."""
    if IS_WIN:
        out = subprocess.run(["netstat", "-ano"], capture_output=True, text=True).stdout
        for ln in out.splitlines():
            if str(port) in ln and "LISTENING" in ln:
                subprocess.run(["taskkill", "/F", "/PID", ln.split()[-1]],
                               capture_output=True)
    else:
        subprocess.run(["pkill", "-f", "test/server.py"], capture_output=True)
        if shutil.which("fuser"):
            subprocess.run(["fuser", "-k", f"{port}/tcp"], capture_output=True)


def wait_port(port, timeout=15.0):
    end = time.time() + timeout
    while time.time() < end:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.5):
                return True
        except OSError:
            time.sleep(0.2)
    return False


def wait_topic(sub, want, timeout=4.0):
    """Poll a subscriber until it reports `want` — the write CONTRACT."""
    end = time.time() + timeout
    last = sub.get()
    while time.time() < end:
        if last == want:
            return True
        time.sleep(0.05)
        last = sub.get()
    return False


# ---------------------------------------------------------------------------
# scenarios
# ---------------------------------------------------------------------------

def scenario_boot(server, harness, tui):
    # Hermetic: fresh scratch config so runs are independent.
    if os.path.exists(CFG_PATH):
        os.remove(CFG_PATH)
    with open(os.path.join(ROOT, ".nt-views.json"), "w") as fh:
        fh.write(json.dumps([
            {"name": "Test", "topics": ["SmartDashboard/Shooter RPM", "Swerve/*"]},
            {"name": "Dense", "topics": ["Swerve/*", "SmartDashboard/*"]},
        ]))
    check("boot TUI reaches CONNECTED", wait_online(tui), tui.header())
    # Topic announcements stream right after connect: wait for the live
    # topic count before any value assertions downstream.
    check("robot topics stream", wait_until(
        lambda: hud_topic_count(tui) > 0, timeout=10), tui.header())


def scenario_hud(tui):
    h = tui.header()
    check("HUD shows CONNECTED + target ip",
          is_connected_hud(h) and "127.0.0.1" in h, h)
    check("HUD shows RUNTIME clock", "RUNTIME: " in h and ":" in h.split("RUNTIME: ")[1], h)
    check("HUD topic count > 10",
          wait_until(lambda: hud_topic_count(tui) > 10, timeout=10),
          tui.header())
    check("HUD no global Hz / rtt metric", " Hz" not in h and "rtt" not in h, h)
    v = cargo_version()
    check("HUD version == Cargo.toml version (dynamic)",
          v and f"RIONT v{v}" in h, f"cargo={v} hud={h}")

def scenario_tree(tui):
    txt = tui.text()
    check("tree starts collapsed", "[+] SmartDashboard" in txt, txt)
    goto_topic(tui, "batt")
    txt = tui.text()
    check("search-jump expands ancestors", "[-] SmartDashboard" in txt, txt)
    row = next((l for l in tui.lines() if "Battery Voltage" in l), "")
    check("expanded row shows type", "double" in row, row)
    check("expanded row shows server value", "12." in row, row)
    check("expanded row shows Hz", "Hz" in row, row)

    cur0 = tui.tree_cursor_rows()
    tui.send("j")
    wait_until(lambda: tui.tree_cursor_rows() != cur0, desc="cursor moves")
    check("j moves cursor", tui.tree_cursor_rows() != cur0, cur0)

    cur_after_j = tui.tree_cursor_rows()
    tui.send("G")
    wait_until(lambda: tui.tree_cursor_rows() != cur_after_j, desc="G jumps")
    bottom = tui.tree_cursor_rows()
    tui.send("g")
    wait_until(lambda: tui.tree_cursor_rows() != bottom, desc="g jumps")
    top = tui.tree_cursor_rows()
    check("G/g jump to ends", bool(bottom and top and bottom != top), f"{top}/{bottom}")

    # Re-ground on a SmartDashboard topic (G/g left the cursor anywhere),
    # then h folds its parent dir.
    goto_topic(tui, "batt")
    tui.send("h")
    check("h folds dir", wait_until(
        lambda: "[-] SmartDashboard" not in tui.text()
        and "[+] SmartDashboard" in tui.text()), tui.text())
    esc_to_tree(tui)


def scenario_dock(tui):
    goto_topic(tui, "batt")
    txt = tui.text()
    check("dock mirrors full path", "SmartDashboard/Battery Voltage" in txt, txt)
    check("dock shows type", "double" in txt, txt)
    check("dock shows rate", re.search(r"\d+\.\d Hz", txt), txt)
    check("dock shows delta", "Δ " in txt, txt)
    check("dock shows value", re.search(r"12\.\d", txt), txt)


def scenario_pin(tui):
    clear_watchlist(tui)
    goto_topic(tui, "batt")
    tui.tap(" ", lambda: tui.watchlist_count() == 1, desc="card pinned")
    txt = tui.text()
    check("pin toast success + path",
          "[SUCCESS]" in txt and "Battery Voltage" in txt, txt[-400:])
    check("watchlist card appeared", "┌ SmartDashboard/Battery Voltage" in txt, txt[-800:])
    star = next((i for i, ln in enumerate(tui.lines())
                 if ln.startswith("│") and "* Battery Voltage" in ln.split("│")[1]), -1)
    check("pinned star in tree", star >= 0, tui.text()[:900])
    clear_watchlist(tui)


def scenario_edit_publish(tui, kp_read, al_read, cl_read):
    clear_watchlist(tui)
    # double round-trip: THE write contract
    goto_topic(tui, "kp")
    tui.tap("e", lambda: "enter=publish" in tui.text(), desc="edit prompt")
    tui.send("0.05")
    tui.tap("\r", lambda: "[SUCCESS]" in tui.text() and "kP" in tui.text(),
            desc="publish toast")
    check("server received 0.05", wait_topic(kp_read, 0.05), kp_read.get())
    txt = tui.text()
    check("publish toast names topic", "kP" in txt and "[SUCCESS]" in txt, txt[-300:])

    # local echo: the server does not send the client's own publish back,
    # so the tree must show the edited value right away. Match the row
    # (type + value together) so the publish toast cannot satisfy it.
    check("edited value shown in tree", wait_until(
        lambda: any("double" in ln and "0.0500" in ln for ln in tui.lines()),
        timeout=4), tui.text()[-500:])
    # read-back verification: the engine reads the topic back over a
    # second connection; the server holds the written value, so the edit
    # confirms SILENTLY. A failing verification would toast [WARN] at the
    # 3 s mark, and the success toast outlives that (3.5 s TTL) — so once
    # the success toast is gone, any [WARN] naming the topic proves a
    # false failure.
    wait_until(lambda: "[SUCCESS]" not in tui.text(), timeout=6)
    check("read-back confirms edit silently", not any(
        "[WARN]" in ln and "kP" in ln for ln in tui.lines()), tui.text()[-500:])

    # invalid input: editor stays open, nothing published
    goto_topic(tui, "kp")
    tui.send("e")
    tui.send("abc")
    tui.send("\r")
    check("invalid input keeps editor open", wait_until(
        lambda: "Set SmartDashboard/kP:" in tui.text()), tui.text()[-300:])
    tui.tap("\x1b", lambda: "Set SmartDashboard/kP:" not in tui.text(),
            desc="esc closes editor")

    # string round-trip
    goto_topic(tui, "alliance")
    tui.send("e")
    tui.send("red")
    tui.send("\r")
    check("string publish reaches server", wait_topic(al_read, "red"), al_read.get())

    # boolean round-trip
    goto_topic(tui, "climb")
    tui.send("e")
    tui.send("true")
    tui.send("\r")
    check("boolean publish reaches server", wait_topic(cl_read, True),
          cl_read.get())

    # non-writable type rejected
    goto_topic(tui, "faults")
    tui.send("e")
    check("array edit rejected with [ERROR]", wait_until(
        lambda: "[ERROR]" in tui.text(), timeout=3), tui.lines()[-6:])
    esc_to_tree(tui)


def scenario_stacking(tui):
    clear_watchlist(tui)
    for i, term in enumerate(("gyro", "match", "shooter", "compressor")):
        goto_topic(tui, term)
        tui.tap(" ", lambda i=i: tui.watchlist_count() == i + 1,
                desc=f"card {i + 1} pinned")
        esc_to_tree(tui)
    check("4 scalar cards pinned", tui.watchlist_count() == 4,
          tui.watchlist_count())
    two_col = any(tui.canvas_seg(i).count("┌") >= 2 for i in range(len(tui.lines())))
    check("height-first: single column while cards fit", not two_col, tui.text()[:1500])

    # removal contract
    tui.tap("\t", lambda: True, desc="focus watchlist")
    n = tui.watchlist_count()
    tui.tap("x", lambda: tui.watchlist_count() == n - 1, desc="card removed")
    check("unpin surfaces [INFO]", "[INFO]" in tui.text(), tui.text()[-400:])

    # palette clear contract
    tui.send(":")
    tui.send("clear")
    tui.send("\r")
    check("palette clear empties watchlist", wait_until(
        lambda: tui.watchlist_count() == 0), tui.text())
    esc_to_tree(tui)


def scenario_reconnect(tui, server):
    server.stop()
    # Sync on the state token, never the full label: the offline keyword is
    # DISCONNECTED with a marching-dots animation, so its exact text varies
    # frame to frame (harness rule: a wording change must not break this).
    check("HUD leaves CONNECTED when server dies", wait_until(
        lambda: "DISCONNECT" in tui.header(), timeout=15), tui.header())
    # A drop is deliberately silent (no [ERROR] toast): RIONT retries on its
    # own, so the animated keyword is the whole signal.
    server.start()
    check("HUD returns CONNECTED after server restart", wait_online(tui), tui.header())
    check("values flow again after reconnect",
          wait_until(lambda: "Battery Voltage" in tui.text(), timeout=6),
          tui.text())
    # RUNTIME restarts from zero on reconnect (the counter is local and
    # per-connection): the just-reconnected HUD reads 00:00:xx.
    m = re.search(r"RUNTIME: (\d\d:\d\d:\d\d)", tui.header())
    check("runtime restarted after reconnect",
          m and m.group(1) < "00:01:00", tui.header())

    # palette-driven reconnect
    tui.send(":")
    tui.send("recon")
    tui.send("\r")
    check("palette reconnect returns CONNECTED", wait_online(tui, timeout=8),
          tui.header())


def scenario_retarget(tui):
    # picker: type a dead target -> DISCONNECTED; then back -> CONNECTED.
    tui.tap("c", lambda: "[CONNECT TARGET]" in tui.text(), desc="picker opens")
    tui.send("127.0.0.1:5999")
    tui.send("\r")
    check("dead target leaves CONNECTED", wait_until(
        lambda: "DISCONNECT" in tui.header() and not is_connected_hud(tui.header()),
        timeout=15), tui.header())
    tui.tap("c", lambda: "[CONNECT TARGET]" in tui.text(), desc="picker again")
    tui.send("127.0.0.1:5814")
    tui.send("\r")
    check("retarget back to live server", wait_online(tui), tui.header())
    check("values flow after retarget",
          wait_until(lambda: "Battery Voltage" in tui.text(), timeout=6), tui.text())

    with open(CFG_PATH) as fh:
        saved = json.load(fh).get("last_target", "")
    check("last target persisted to RIONT_CONFIG file",
          saved == "127.0.0.1:5814", saved or "missing")


def scenario_last_target_persist():
    """Regression: the CONNECTED target is persisted, not the launch one.

    The old code wrote the CLI launch target on every Connected update,
    so after the operator picker-retargeted, a stale address was silently
    restored on the next launch (observed live: RIONT kept re-trying a
    closed simulation after the operator had moved to the robot).
    """

    def _last_target():
        try:
            with open(CFG_PATH) as fh:
                return json.load(fh).get("last_target", "")
        except (OSError, json.JSONDecodeError):
            return ""
    # Boot on a DEAD port so launch target != connected target.
    tui2 = Tui(target="127.0.0.1:5999")
    prev_screen = CURRENT["screen"]
    CURRENT["screen"] = tui2.text
    try:
        check("boot on dead target shows DISCONNECTED",
              wait_until(
                  lambda: "DISCONNECT" in tui2.header() and not is_connected_hud(tui2.header()),
                  timeout=8,
              ),
              tui2.header())
        tui2.tap("c", lambda: "[CONNECT TARGET]" in tui2.text(), desc="picker opens")
        tui2.send("127.0.0.1:5814")
        tui2.send("\r")
        check("picker retarget to live server", wait_online(tui2), tui2.header())
        # The Connected-triggered config save lands asynchronously: poll
        # the file (never fixed sleeps).
        check("CONNECTED target persisted (not the launch target)",
              wait_until(lambda: _last_target() == "127.0.0.1:5814", timeout=4),
              f"last_target={_last_target()!r} (launch was 127.0.0.1:5999)")
    finally:
        tui2.close()
        CURRENT["screen"] = prev_screen


def scenario_presets(tui):
    clear_watchlist(tui)
    tui.tap("1", lambda: tui.watchlist_count() > 0, desc="preset 1 loads")
    txt = tui.text()
    check("preset 1 pins Shooter RPM + Swerve",
          "Shooter RPM" in txt and "Velocity" in txt, txt[:400])
    tui.tap("2", lambda: tui.watchlist_count() > 12, desc="dense preset")
    multi = any(tui.canvas_seg(i).count("┌") >= 2 for i in range(len(tui.lines())))
    check("dense preset overflows into columns", multi, tui.text()[:1200])
    clear_watchlist(tui)


def scenario_settings(tui):
    tui.send(":")
    tui.send("add")
    tui.send("\r")
    check("add-target prompt opens", wait_until(
        lambda: "[ADD ROBOT TARGET]" in tui.text(), timeout=4), tui.text()[-400:])
    tui.send("118")
    tui.send("\r")
    check("target added with [SUCCESS]", wait_until(
        lambda: "[SUCCESS]" in tui.text() and "118" in tui.text(),
        timeout=4), tui.text()[-300:])
    tui.tap("c", lambda: "[CONNECT TARGET]" in tui.text(), desc="picker")
    txt = tui.text()
    check("picker lists new target with resolved IP",
          "Team 118" in txt and "10.1.18.2" in txt, txt)
    esc_to_tree(tui)

    tui.send(":")
    tui.send("remove")
    tui.send("\r")
    tui.send("G")
    tui.send("\r")
    check("target removed with [SUCCESS]", wait_until(
        lambda: "[SUCCESS]" in tui.text() and "Removed" in tui.text(),
        timeout=4), tui.text()[-300:])


def scenario_save_preset(tui):
    clear_watchlist(tui)
    goto_topic(tui, "batt")
    tui.tap(" ", lambda: True, desc="pin battery")
    esc_to_tree(tui)
    tui.send(":")
    tui.send("save")
    tui.send("\r")
    tui.send("bench")
    tui.send("\r")
    check("preset saved with [SUCCESS]", wait_until(
        lambda: "[SUCCESS]" in tui.text() and "bench" in tui.text(),
        timeout=4), tui.text()[-300:])
    with open(CFG_PATH) as fh:
        cfg = json.load(fh)
    saved_presets = cfg.get("presets", {})
    saved_slots = cfg.get("preset_slots", {})
    check("preset persisted to config file",
          "bench" in saved_presets or any(s.get("name") == "bench" for s in saved_slots.values()),
          {"presets": saved_presets, "preset_slots": saved_slots})
    clear_watchlist(tui)


def scenario_ssh_restart(tui):
    tui.send(":")
    tui.send("restart")
    tui.send("\r")
    check("ssh restart refuses loopback simulation target with [WARN]", wait_until(
        lambda: "[WARN]" in tui.text() and "simulation" in tui.text().lower(), timeout=10),
        tui.text()[-400:])


def scenario_field(tui):
    clear_watchlist(tui)
    # exact pose name -> field card with braille
    goto_topic(tui, "botpose_wpiblue")
    tui.tap(" ", lambda: True, desc="pin botpose")
    check("field card draws braille", wait_until(
        lambda: tui.braille_chars() > 20, timeout=4), tui.text()[-500:])

    # `v` collapses an auto-detected field card into a compact numeric card
    # (persisted in field.disable_pose_topics), and `v` restores the field.
    def _disabled_poses():
        try:
            with open(CFG_PATH) as fh:
                return json.load(fh).get("field", {}).get("disable_pose_topics", [])
        except (OSError, json.JSONDecodeError):
            return []

    tui.send("\t")
    tui.send("v")
    check("v collapses field card to numeric card", wait_until(
        lambda: tui.braille_chars() == 0
        and "SmartDashboard/botpose_wpiblue" in _disabled_poses(),
        timeout=4), tui.text()[-500:])
    tui.send("v")
    check("v restores collapsed pose back to field card", wait_until(
        lambda: tui.braille_chars() > 20
        and "SmartDashboard/botpose_wpiblue" not in _disabled_poses(),
        timeout=4), tui.text()[-500:])
    esc_to_tree(tui)

    # lookalike stays a value card
    goto_topic(tui, "targetpose")
    tui.tap(" ", lambda: True, desc="pin targetpose")
    esc_to_tree(tui)
    txt = tui.text()
    check("lookalike targetpose stays a value card",
          "[1.000" in txt and "targetpose" in txt, txt[-600:])

    # palette forces the lookalike into a field card (opt-in contract)
    tui.send("\t")  # watchlist focus, cursor on card 0
    tui.send("j")
    tui.send("j")   # down to targetpose card
    tui.send(":")
    tui.send("toggle")
    tui.send("pose")
    tui.send("\r")
    check("forced lookalike becomes a field card", wait_until(
        lambda: tui.braille_chars() > 20, timeout=4), tui.text()[-500:])
    # undo the force + unpin (restore state)
    tui.send(":")
    tui.send("toggle")
    tui.send("pose")
    tui.send("\r")
    clear_watchlist(tui)

    # empty estimate keeps the field card (sticky pose contract)
    goto_topic(tui, "botpose_wpiblue")
    tui.tap(" ", lambda: True, desc="pin botpose")
    esc_to_tree(tui)
    ntcore.NetworkTableInstance.getDefault().getTable("SmartDashboard") \
        .putBoolean("EmitEmptyPose", True)
    try:
        check("empty estimate keeps field card", wait_until(
            lambda: tui.braille_chars() > 20 and "botpose_wpiblue" in tui.text(),
            timeout=5), tui.text()[-500:])
    finally:
        ntcore.NetworkTableInstance.getDefault().getTable("SmartDashboard") \
            .putBoolean("EmitEmptyPose", False)
    clear_watchlist(tui)


def _seed_last_view(view):
    """Seed the hermetic config's last_view so a booted Tui restores it.

    Only safe while NO Tui is running (a live Tui re-persists config.json
    and would race the seed — the viewport scenarios therefore run after
    the main Tui has quit). Returns the previous file bytes (None if
    absent) for _restore_last_view.
    """
    try:
        with open(CFG_PATH, "rb") as fh:
            prev = fh.read()
    except OSError:
        prev = None
    with open(CFG_PATH, "w") as fh:
        json.dump({"last_view": view}, fh)
    return prev


def _restore_last_view(prev):
    if prev is None:
        try:
            os.remove(CFG_PATH)
        except OSError:
            pass
    else:
        with open(CFG_PATH, "wb") as fh:
            fh.write(prev)


def _velocity_card_shows_value(tui):
    """True once a pinned Velocity card displays a streamed decimal value
    beneath its title (the value contract, any geometry)."""
    lines = tui.lines()
    for i, ln in enumerate(lines):
        if "FrontLeft/Velocity" in ln:
            for j in range(i + 1, min(i + 5, len(lines))):
                if re.search(r"\d+\.\d", lines[j]):
                    return True
    return False


def _scenario_viewport(label, cols, rows):
    """ROADMAP 10: cross-process contracts must hold at ANY viewport, not
    just 120x36. Second-instance pattern (like scenario_last_target_persist):
    spawn ANOTHER Tui at cols x rows against the SAME server and assert the
    same contracts the main flow asserts — HUD reaches CONNECTED, tree renders
    topics, a seeded folder-glob watchlist renders its group column + cards,
    values stream, process stays alive. Content assertions only: nothing
    depends on pixel positions, so the SHORT layout stays honest.

    Seeds the hermetic config's last_view with a folder glob (the same
    side-effect contract the operator's config save produces); must run
    while no other Tui is alive — steps order puts this after `quit`.
    """
    prev_cfg = _seed_last_view(["Swerve/FrontLeft/*"])
    prev_screen = CURRENT["screen"]
    tui = Tui(cols=cols, rows=rows)
    CURRENT["screen"] = tui.text
    try:
        check(f"{label} {cols}x{rows}: TUI reaches CONNECTED",
              wait_online(tui), tui.header())
        check(f"{label} {cols}x{rows}: topics stream",
              wait_until(lambda: hud_topic_count(tui) > 0, timeout=10),
              tui.header())
        check(f"{label} {cols}x{rows}: tree renders topics",
              wait_until(lambda: "[+] SmartDashboard" in tui.text(),
                         timeout=10), tui.text())
        check(f"{label} {cols}x{rows}: process stays alive", tui.alive,
              f"alive={tui.alive}")
        # Seeded folder-glob watchlist: the glob adopts exactly the three
        # Swerve/FrontLeft members the fake robot publishes, grouped under
        # its own column header (config last_view side effect, rendered).
        check(f"{label} {cols}x{rows}: glob watchlist renders 3 cards",
              wait_until(lambda: tui.watchlist_count() == 3, timeout=6),
              tui.watchlist_count())
        check(f"{label} {cols}x{rows}: group column header names the folder",
              wait_until(lambda: re.search(r"Swerve/FrontLeft \(\d+\)",
                                           tui.text()), timeout=6),
              tui.text())
        check(f"{label} {cols}x{rows}: group cards show member topics",
              wait_until(lambda: all(n in tui.text() for n in (
                  "FrontLeft/Velocity", "FrontLeft/Current",
                  "FrontLeft/Module Angle")), timeout=6), tui.text())
        check(f"{label} {cols}x{rows}: card values stream",
              wait_until(lambda: _velocity_card_shows_value(tui), timeout=6),
              tui.text())
    finally:
        tui.close()
        CURRENT["screen"] = prev_screen
        _restore_last_view(prev_cfg)


def scenario_wide_viewport():
    _scenario_viewport("wide", WIDE_COLS, WIDE_ROWS)


def scenario_short_viewport():
    _scenario_viewport("short", SHORT_COLS, SHORT_ROWS)


def scenario_quit(tui, server):
    tui.send("q")
    check("quits on q", wait_until(lambda: not tui.alive, timeout=10),
          f"alive={tui.alive}")
    check("clean exit code", tui.exitstatus in (0, None), tui.exitstatus)


def _closed_port():
    """Return a local TCP port that is currently closed (nothing listening)."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _read_bytes_and_mtime(path):
    """Return (bytes, mtime_ns) for `path`, or (None, None) if missing."""
    try:
        st = os.stat(path)
        with open(path, "rb") as fh:
            return fh.read(), st.st_mtime_ns
    except OSError:
        return None, None


def _run_cli(args, cwd, env, timeout=10.0):
    return subprocess.run(
        [EXE, *args],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        env=env,
        cwd=cwd,
        timeout=timeout,
    )


def _parse_json(text):
    try:
        return json.loads(text), None
    except (TypeError, ValueError) as exc:
        return None, f"{exc}: {str(text)[:240]!r}"


def _tree_node_names(nodes):
    names = []
    for node in nodes or []:
        if isinstance(node, dict):
            name = node.get("name")
            if isinstance(name, str):
                names.append(name)
            names.extend(_tree_node_names(node.get("children")))
    return names


def _skill_reports_project_installed(data):
    """True when parsed `riont skill status` JSON reports project installed."""
    return (
        isinstance(data, dict)
        and isinstance(data.get("project"), dict)
        and data["project"].get("status") == "installed"
    )


def _publish_cli_fixtures(harness):
    """Publish temporary NT4 fixtures for CLI contract checks.

    Returns (pubs, p_watch) so callers keep publishers alive until teardown.
    """
    pubs = []

    def _pub(topic, value):
        p = topic.publish()
        p.set(value)
        pubs.append(p)
        return p

    def _pub_raw(name, type_str, payload):
        p = harness.getRawTopic(name).publish(type_str)
        p.set(payload)
        pubs.append(p)
        return p

    # SendableChooser with active != selected to verify mismatch detection.
    _pub(harness.getStringTopic("/SmartDashboard/CliAuto/.type"), "String Chooser")
    _pub(harness.getStringArrayTopic("/SmartDashboard/CliAuto/options"), ["A", "B"])
    _pub(harness.getStringTopic("/SmartDashboard/CliAuto/default"), "A")
    _pub(harness.getStringTopic("/SmartDashboard/CliAuto/selected"), "B")
    _pub(harness.getStringTopic("/SmartDashboard/CliAuto/active"), "A")

    # Field2d group (pose decoding via parent dir /.type).
    _pub(harness.getStringTopic("/SmartDashboard/CliField/.type"), "Field2d")
    _pub(harness.getDoubleArrayTopic("/SmartDashboard/CliField/Robot"), [1.5, 2.5, 90.0])

    # Built-in struct:Pose2d (24-byte LE x, y, radians).
    _pub_raw(
        "/SmartDashboard/CliPose",
        "struct:Pose2d",
        struct.pack("<ddd", 1.0, 2.0, math.pi / 2.0),
    )

    # Custom WPILib struct schema + 12-byte LE instance.
    _pub_raw(
        "/.schema/struct:TestMotor",
        "structschema",
        b"double volts;int32 rpm;",
    )
    _pub_raw(
        "/SmartDashboard/CliMotor",
        "struct:TestMotor",
        struct.pack("<di", 12.5, 3200),
    )

    # Non-finite double, exact/sibling topics, and dynamic watch topic.
    _pub(harness.getDoubleTopic("/SmartDashboard/CliNaN"), math.nan)
    _pub(harness.getDoubleTopic("/SmartDashboard/CliKP"), 1.25)
    _pub(harness.getDoubleTopic("/SmartDashboard/CliKP2"), 9.5)
    p_watch = _pub(harness.getDoubleTopic("/SmartDashboard/CliWatch"), 1.0)

    harness.flush()
    return pubs, p_watch


def _wait_cli_fixtures_on_server(harness, cwd, env, timeout=10.0):
    """Poll via `riont get` until server reflects all CLI fixtures."""
    wanted = [
        "SmartDashboard/CliAuto/.type",
        "SmartDashboard/CliAuto/options",
        "SmartDashboard/CliAuto/default",
        "SmartDashboard/CliAuto/selected",
        "SmartDashboard/CliAuto/active",
        "SmartDashboard/CliField/Robot",
        "SmartDashboard/CliPose",
        "SmartDashboard/CliMotor",
        "SmartDashboard/CliNaN",
        "SmartDashboard/CliKP",
        "SmartDashboard/CliKP2",
        "SmartDashboard/CliWatch",
    ]
    last_detail = ""

    def _ready():
        nonlocal last_detail
        harness.flush()
        try:
            res = _run_cli(["get", "-t", TARGET, *wanted], cwd, env, timeout=5.0)
        except subprocess.TimeoutExpired as exc:
            last_detail = f"timeout after {exc.timeout}s waiting for riont get"
            return False
        if res.returncode != 0:
            last_detail = f"rc={res.returncode} stderr={res.stderr[:200]!r}"
            return False
        data, err = _parse_json(res.stdout)
        if err or not isinstance(data, dict):
            last_detail = f"bad json: {err}"
            return False
        by_name = {
            t.get("name"): t
            for t in data.get("topics", [])
            if isinstance(t, dict)
        }
        motor = by_name.get("SmartDashboard/CliMotor", {})
        field = by_name.get("SmartDashboard/CliField/Robot", {})
        auto_active = by_name.get("SmartDashboard/CliAuto/active", {})
        watch = by_name.get("SmartDashboard/CliWatch", {})
        ok = (
            set(wanted).issubset(by_name.keys())
            and isinstance(motor.get("decoded"), dict)
            and isinstance(field.get("decoded_pose"), dict)
            and auto_active.get("value") == "A"
            and watch.get("value") == 1.0
        )
        if not ok:
            last_detail = (
                f"missing={sorted(set(wanted) - set(by_name.keys()))} "
                f"motor_decoded={bool(motor.get('decoded'))} "
                f"field_pose={bool(field.get('decoded_pose'))}"
            )
        return ok

    return wait_until(_ready, timeout=timeout, desc="CLI fixtures on server"), last_detail


def scenario_cli(harness):
    """Cross-process contract tests for headless CLI and `riont skill`."""
    tmp_cwd = tempfile.mkdtemp(prefix="riont-cli-cwd-")
    skill_cwd = tempfile.mkdtemp(prefix="riont-skill-cwd-")
    skill_home = tempfile.mkdtemp(prefix="riont-skill-home-")
    cli_env = dict(os.environ, RIONT_CONFIG=CFG_PATH, RIONT_DEBUG="1")
    cli_env.pop("RIONT_TARGET", None)
    cli_env.pop("RIONT_HEADLESS", None)
    skill_env = dict(
        cli_env,
        HOME=skill_home,
        USERPROFILE=skill_home,
        XDG_CONFIG_HOME=os.path.join(skill_home, ".config"),
    )

    pubs = []
    watch_proc = None
    tui = None
    prev_screen = CURRENT["screen"]
    try:
        cfg_bytes_before, cfg_mtime_before = _read_bytes_and_mtime(CFG_PATH)
        pubs, p_watch = _publish_cli_fixtures(harness)
        fixtures_ok, fixtures_detail = _wait_cli_fixtures_on_server(
            harness, tmp_cwd, cli_env
        )
        check("cli: fixtures visible on NT4 server", fixtures_ok, fixtures_detail)

        # status (connected)
        res = _run_cli(["status", "-t", TARGET], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        check(
            "cli status: exit 0 and connected JSON",
            res.returncode == 0
            and err is None
            and isinstance(data, dict)
            and data.get("connected") is True
            and (data.get("topic_count") or 0) > 0,
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r} stderr={res.stderr[:240]!r}",
        )

        # status (closed port -> exit 3 + JSON on stdout with error.hint)
        closed_target = f"127.0.0.1:{_closed_port()}"
        res = _run_cli(
            ["status", "-t", closed_target, "--timeout", "2s"], tmp_cwd, cli_env
        )
        data, err = _parse_json(res.stdout)
        hint = (
            data.get("error", {}).get("hint")
            if isinstance(data, dict) and isinstance(data.get("error"), dict)
            else None
        )
        check(
            "cli status (offline): exit 3, connected=false, non-empty hint",
            res.returncode == 3
            and err is None
            and isinstance(data, dict)
            and data.get("connected") is False
            and isinstance(hint, str)
            and bool(hint.strip()),
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r} stderr={res.stderr[:240]!r}",
        )

        # tree
        res = _run_cli(["tree", "-t", TARGET, "--depth", "2"], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        nodes = data.get("nodes") if isinstance(data, dict) else None
        all_names = _tree_node_names(nodes)
        check(
            "cli tree: exit 0, non-empty nodes, internal topics hidden",
            res.returncode == 0
            and err is None
            and isinstance(nodes, list)
            and len(nodes) > 0
            and (data.get("hidden_internal") or 0) > 0
            and not any(n.startswith((".", "$")) for n in all_names),
            f"rc={res.returncode} err={err} hidden={data.get('hidden_internal') if isinstance(data, dict) else None} out={res.stdout[:240]!r}",
        )

        # ls glob
        res = _run_cli(["ls", "-t", TARGET, "SmartDashboard/Cli*"], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        ls_names = {
            t.get("name")
            for t in (data.get("topics", []) if isinstance(data, dict) else [])
            if isinstance(t, dict)
        }
        check(
            "cli ls: finds CliKP and CliKP2",
            res.returncode == 0
            and err is None
            and {"SmartDashboard/CliKP", "SmartDashboard/CliKP2"}.issubset(ls_names),
            f"rc={res.returncode} err={err} names={sorted(ls_names)}",
        )

        # get exact (must not leak sibling CliKP2)
        res = _run_cli(["get", "-t", TARGET, "SmartDashboard/CliKP"], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        topics = data.get("topics", []) if isinstance(data, dict) else []
        names = [t.get("name") for t in topics if isinstance(t, dict)]
        check(
            "cli get exact: returns only CliKP=1.25",
            res.returncode == 0
            and err is None
            and names == ["SmartDashboard/CliKP"]
            and topics[0].get("value") == 1.25,
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # get NaN (must be JSON string "NaN", not null)
        res = _run_cli(["get", "-t", TARGET, "SmartDashboard/CliNaN"], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        topics = data.get("topics", []) if isinstance(data, dict) else []
        check(
            "cli get NaN: encodes as string 'NaN'",
            res.returncode == 0
            and err is None
            and len(topics) == 1
            and topics[0].get("value") == "NaN",
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # get custom struct TestMotor
        res = _run_cli(
            ["get", "-t", TARGET, "SmartDashboard/CliMotor"], tmp_cwd, cli_env
        )
        data, err = _parse_json(res.stdout)
        topics = data.get("topics", []) if isinstance(data, dict) else []
        motor = topics[0] if topics and isinstance(topics[0], dict) else {}
        motor_val = motor.get("value") if isinstance(motor.get("value"), dict) else {}
        check(
            "cli get custom struct: decodes TestMotor volts=12.5 rpm=3200",
            res.returncode == 0
            and err is None
            and motor_val.get("volts") == 12.5
            and motor_val.get("rpm") == 3200,
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # get Pose2d
        res = _run_cli(
            ["get", "-t", TARGET, "SmartDashboard/CliPose"], tmp_cwd, cli_env
        )
        data, err = _parse_json(res.stdout)
        topics = data.get("topics", []) if isinstance(data, dict) else []
        pose_val = (
            topics[0].get("value")
            if topics and isinstance(topics[0], dict) and isinstance(topics[0].get("value"), dict)
            else {}
        )
        heading_deg = pose_val.get("heading_deg")
        check(
            "cli get Pose2d: decodes x_m=1.0 y_m=2.0 heading_deg~90.0",
            res.returncode == 0
            and err is None
            and pose_val.get("x_m") == 1.0
            and pose_val.get("y_m") == 2.0
            and isinstance(heading_deg, (int, float))
            and abs(heading_deg - 90.0) < 1e-6,
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # get Field2d robot pose (targeted parent dir /.type subscription)
        res = _run_cli(
            ["get", "-t", TARGET, "SmartDashboard/CliField/Robot"], tmp_cwd, cli_env
        )
        data, err = _parse_json(res.stdout)
        topics = data.get("topics", []) if isinstance(data, dict) else []
        field_pose = (
            topics[0].get("decoded_pose")
            if topics
            and isinstance(topics[0], dict)
            and isinstance(topics[0].get("decoded_pose"), dict)
            else {}
        )
        check(
            "cli get Field2d: decodes Robot pose",
            res.returncode == 0
            and err is None
            and field_pose.get("x_m") == 1.5
            and field_pose.get("y_m") == 2.5
            and isinstance(field_pose.get("heading_deg"), (int, float))
            and abs(field_pose["heading_deg"] - 90.0) < 1e-6,
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # get missing -> exit 4 + missing list
        res = _run_cli(
            ["get", "-t", TARGET, "SmartDashboard/DoesNotExist"], tmp_cwd, cli_env
        )
        data, err = _parse_json(res.stdout)
        check(
            "cli get missing: exit 4 with missing list",
            res.returncode == 4
            and err is None
            and isinstance(data, dict)
            and data.get("missing") == ["SmartDashboard/DoesNotExist"],
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # watch NDJSON: snapshot -> publish 2.5 -> update -> done
        watch_proc = subprocess.Popen(
            [
                EXE,
                "watch",
                "-t",
                TARGET,
                "SmartDashboard/CliWatch",
                "--count",
                "2",
                "--duration",
                "10s",
            ],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            env=cli_env,
            cwd=tmp_cwd,
            bufsize=1,
        )
        watch_q = queue.Queue()
        watch_err_chunks = []

        def _pump_stream(stream, sink):
            try:
                for raw_ln in stream:
                    sink(raw_ln)
            except Exception:
                pass

        watch_out_t = threading.Thread(
            target=_pump_stream, args=(watch_proc.stdout, watch_q.put), daemon=True
        )
        watch_err_t = threading.Thread(
            target=_pump_stream,
            args=(watch_proc.stderr, watch_err_chunks.append),
            daemon=True,
        )
        watch_out_t.start()
        watch_err_t.start()

        got_first = wait_until(
            lambda: not watch_q.empty() or watch_proc.poll() is not None,
            timeout=5.0,
            desc="watch initial snapshot line",
        )
        watch_lines = []
        if got_first and not watch_q.empty():
            watch_lines.append(watch_q.get_nowait())
            p_watch.set(2.5)
            harness.flush()

        try:
            watch_rc = watch_proc.wait(timeout=12.0)
        except subprocess.TimeoutExpired:
            watch_proc.kill()
            watch_rc = watch_proc.wait(timeout=5.0)
        watch_out_t.join(timeout=2.0)
        watch_err_t.join(timeout=2.0)
        while not watch_q.empty():
            watch_lines.append(watch_q.get_nowait())
        watch_proc = None

        parsed_events = []
        parse_err = None
        for ln in watch_lines:
            obj, err = _parse_json(ln)
            if err:
                parse_err = err
                break
            parsed_events.append(obj)
        watch_stderr = "".join(watch_err_chunks)
        check(
            "cli watch: snapshot -> update 2.5 -> done",
            watch_rc == 0
            and parse_err is None
            and len(parsed_events) == 3
            and parsed_events[0].get("event") == "snapshot"
            and parsed_events[0].get("value") == 1.0
            and parsed_events[1].get("event") == "update"
            and parsed_events[1].get("value") == 2.5
            and parsed_events[2].get("event") == "done"
            and parsed_events[2].get("reason") == "count",
            f"rc={watch_rc} err={parse_err} events={parsed_events!r} stderr={watch_stderr[:200]!r}",
        )

        # choosers
        res = _run_cli(["choosers", "-t", TARGET], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        choosers = data.get("choosers", []) if isinstance(data, dict) else []
        cli_auto = next(
            (
                c
                for c in choosers
                if isinstance(c, dict) and c.get("path") == "SmartDashboard/CliAuto"
            ),
            None,
        )
        check(
            "cli choosers: detects CliAuto mismatch",
            res.returncode == 0
            and err is None
            and cli_auto is not None
            and cli_auto.get("mismatch") is True
            and cli_auto.get("active") == "A"
            and cli_auto.get("selected") == "B"
            and cli_auto.get("effective") == "A",
            f"rc={res.returncode} err={err} out={res.stdout[:300]!r}",
        )

        # schema (live server)
        res = _run_cli(["schema", "-t", TARGET, "TestMotor"], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        check(
            "cli schema server: TestMotor source=server byte_size=12",
            res.returncode == 0
            and err is None
            and isinstance(data, dict)
            and data.get("source") == "server"
            and data.get("byte_size") == 12,
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # schema (offline builtin)
        res = _run_cli(["schema", "--builtin-only", "Pose2d"], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        check(
            "cli schema builtin: Pose2d source=builtin byte_size=24",
            res.returncode == 0
            and err is None
            and isinstance(data, dict)
            and data.get("source") == "builtin"
            and data.get("byte_size") == 24,
            f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
        )

        # read-only guard on mutating verb
        res = _run_cli(["set", "SmartDashboard/CliKP", "9.0"], tmp_cwd, cli_env)
        data, err = _parse_json(res.stderr)
        err_code = (
            data.get("error", {}).get("code")
            if isinstance(data, dict) and isinstance(data.get("error"), dict)
            else None
        )
        check(
            "cli set: exit 2 with error.code=read_only",
            res.returncode == 2 and err is None and err_code == "read_only",
            f"rc={res.returncode} err={err} stderr={res.stderr[:240]!r}",
        )

        # 2027 Systemcore fixtures & checks (published AFTER 2026 checks so
        # earlier `cli choosers` stays isolated; closed via `pubs` in finally).
        def _pub_2027(topic, value):
            p = topic.publish()
            p.set(value)
            pubs.append(p)
            return p

        def _pub_2027_raw(name, type_str, payload):
            p = harness.getRawTopic(name).publish(type_str)
            p.set(payload)
            pubs.append(p)
            return p

        control_word_2027 = struct.pack(
            "<Q",
            (0x1234 & 0x00FFFFFFFFFFFFFF) | (3 << 56) | (1 << 58) | (1 << 61),
        )
        _pub_2027(harness.getStringTopic("/Robot/WPILibVersion"), "2027.1-1.0-beta")
        _pub_2027_raw(
            "/DriverStation/ControlWord",
            "struct:ControlWord",
            control_word_2027,
        )
        _pub_2027(harness.getIntegerTopic("/DriverStation/AllianceStationID"), 5)
        _pub_2027(harness.getStringTopic("/DriverStation/OpMode"), "AutoLeft")
        _pub_2027(harness.getStringTopic("/DriverStation/GameData"), "RLR")
        _pub_2027(harness.getStringTopic("/Tunables/CliMode/.type"), "Selectable")
        _pub_2027(
            harness.getStringArrayTopic("/Tunables/CliMode/options"), ["Fast", "Safe"]
        )
        _pub_2027(harness.getStringTopic("/Tunables/CliMode/default"), "Fast")
        _pub_2027(harness.getStringTopic("/Tunables/CliMode/selected/value"), "Fast")
        _pub_2027(harness.getStringTopic("/Tunables/CliMode/selected/tune"), "Safe")
        harness.flush()

        wanted_2027 = [
            "Robot/WPILibVersion",
            "DriverStation/ControlWord",
            "DriverStation/AllianceStationID",
            "DriverStation/OpMode",
            "DriverStation/GameData",
            "Tunables/CliMode/.type",
            "Tunables/CliMode/options",
            "Tunables/CliMode/default",
            "Tunables/CliMode/selected/value",
            "Tunables/CliMode/selected/tune",
        ]
        last_2027_detail = ""

        def _ready_2027():
            nonlocal last_2027_detail
            harness.flush()
            try:
                res_poll = _run_cli(
                    ["get", "-t", TARGET, *wanted_2027],
                    tmp_cwd,
                    cli_env,
                    timeout=5.0,
                )
            except subprocess.TimeoutExpired as exc:
                last_2027_detail = (
                    f"timeout after {exc.timeout}s waiting for 2027 riont get"
                )
                return False
            if res_poll.returncode != 0:
                last_2027_detail = (
                    f"rc={res_poll.returncode} stderr={res_poll.stderr[:200]!r}"
                )
                return False
            poll_data, poll_err = _parse_json(res_poll.stdout)
            if poll_err or not isinstance(poll_data, dict):
                last_2027_detail = f"bad json: {poll_err}"
                return False
            by_name = {
                t.get("name"): t
                for t in poll_data.get("topics", [])
                if isinstance(t, dict)
            }
            cw = by_name.get("DriverStation/ControlWord", {})
            ok = set(wanted_2027).issubset(by_name.keys()) and isinstance(
                cw.get("decoded"), dict
            )
            if not ok:
                last_2027_detail = (
                    f"missing={sorted(set(wanted_2027) - set(by_name.keys()))} "
                    f"control_word_decoded={isinstance(cw.get('decoded'), dict)}"
                )
            return ok

        check(
            "cli (2027): fixtures visible on NT4 server",
            wait_until(
                _ready_2027,
                timeout=10.0,
                desc="2027 CLI fixtures on server",
            ),
            last_2027_detail,
        )

        # status (2027 Systemcore)
        res = _run_cli(["status", "-t", TARGET], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        fms = (
            data.get("fms")
            if isinstance(data, dict) and isinstance(data.get("fms"), dict)
            else {}
        )
        check(
            "cli status (2027): systemcore metadata and Utility mode",
            res.returncode == 0
            and err is None
            and isinstance(data, dict)
            and data.get("control_system") == "systemcore"
            and data.get("wpilib_version") == "2027.1-1.0-beta"
            and fms.get("is_red_alliance") is False
            and fms.get("mode") == "utility"
            and fms.get("op_mode") == "AutoLeft"
            and fms.get("game_data") == "RLR"
            and fms.get("alliance_station_id") == 5,
            f"rc={res.returncode} err={err} out={res.stdout[:360]!r} stderr={res.stderr[:240]!r}",
        )

        # choosers (2027 Selectable alongside 2026 String Chooser)
        res = _run_cli(["choosers", "-t", TARGET], tmp_cwd, cli_env)
        data, err = _parse_json(res.stdout)
        choosers = data.get("choosers", []) if isinstance(data, dict) else []
        cli_mode = next(
            (
                c
                for c in choosers
                if isinstance(c, dict) and c.get("path") == "Tunables/CliMode"
            ),
            None,
        )
        cli_auto_2027 = next(
            (
                c
                for c in choosers
                if isinstance(c, dict) and c.get("path") == "SmartDashboard/CliAuto"
            ),
            None,
        )
        check(
            "cli choosers (2027): reports Selectable mismatch and String Chooser kind",
            res.returncode == 0
            and err is None
            and cli_mode is not None
            and cli_mode.get("kind") == "selectable"
            and cli_mode.get("active") == "Fast"
            and cli_mode.get("selected") == "Safe"
            and cli_mode.get("effective") == "Fast"
            and cli_mode.get("mismatch") is True
            and cli_auto_2027 is not None
            and cli_auto_2027.get("kind") == "string_chooser",
            f"rc={res.returncode} err={err} out={res.stdout[:400]!r}",
        )

        # get ControlWord (2027 builtin struct decode)
        res = _run_cli(
            ["get", "-t", TARGET, "DriverStation/ControlWord"], tmp_cwd, cli_env
        )
        data, err = _parse_json(res.stdout)
        topics = data.get("topics", []) if isinstance(data, dict) else []
        cw_topic = topics[0] if len(topics) == 1 and isinstance(topics[0], dict) else {}
        cw_decoded = (
            cw_topic.get("decoded")
            if isinstance(cw_topic.get("decoded"), dict)
            else {}
        )
        check(
            "cli get ControlWord: decodes struct_name=ControlWord",
            res.returncode == 0
            and err is None
            and cw_topic.get("name") == "DriverStation/ControlWord"
            and cw_decoded.get("struct_name") == "ControlWord",
            f"rc={res.returncode} err={err} out={res.stdout[:300]!r}",
        )

        # schema (offline builtin, 2027 structs)
        for struct_name, expected_size in (
            ("ControlWord", 8),
            ("ChassisVelocities", 24),
            ("SwerveModuleVelocity", 16),
        ):
            res = _run_cli(
                ["schema", "--builtin-only", struct_name], tmp_cwd, cli_env
            )
            data, err = _parse_json(res.stdout)
            check(
                f"cli schema builtin (2027): {struct_name} source=builtin byte_size={expected_size}",
                res.returncode == 0
                and err is None
                and isinstance(data, dict)
                and data.get("source") == "builtin"
                and data.get("byte_size") == expected_size,
                f"rc={res.returncode} err={err} out={res.stdout[:240]!r}",
            )

        # riont skill lifecycle (isolated HOME + project dir, non-TTY stdin)
        res = _run_cli(["skill", "print"], skill_cwd, skill_env)
        skill_text = res.stdout.replace("\r\n", "\n")
        check(
            "cli skill print: exit 0 with SKILL frontmatter",
            res.returncode == 0 and skill_text.startswith("---\nname: riont\n"),
            f"rc={res.returncode} out={skill_text[:120]!r} stderr={res.stderr[:200]!r}",
        )

        res = _run_cli(["skill", "install", "--project"], skill_cwd, skill_env)
        check(
            "cli skill install --project (no .agents, no --yes): exit 2",
            res.returncode == 2,
            f"rc={res.returncode} out={res.stdout[:200]!r} stderr={res.stderr[:200]!r}",
        )

        skill_dir = os.path.join(skill_cwd, ".agents", "skills", "riont")
        skill_file = os.path.join(skill_dir, "SKILL.md")
        res = _run_cli(
            ["skill", "install", "--project", "--yes"], skill_cwd, skill_env
        )
        check(
            "cli skill install --project --yes: writes SKILL.md",
            res.returncode == 0 and os.path.isfile(skill_file),
            f"rc={res.returncode} exists={os.path.isfile(skill_file)} stderr={res.stderr[:200]!r}",
        )

        res = _run_cli(["skill", "status"], skill_cwd, skill_env)
        data, err = _parse_json(res.stdout)
        check(
            "cli skill status: reports project installed",
            res.returncode == 0
            and err is None
            and _skill_reports_project_installed(data),
            f"rc={res.returncode} err={err} out={res.stdout[:300]!r} stderr={res.stderr[:200]!r}",
        )

        res = _run_cli(
            ["skill", "uninstall", "--project", "--yes"], skill_cwd, skill_env
        )
        check(
            "cli skill uninstall --project --yes: removes SKILL.md and empty dir",
            res.returncode == 0
            and not os.path.exists(skill_file)
            and not os.path.exists(skill_dir),
            f"rc={res.returncode} file={os.path.exists(skill_file)} dir={os.path.exists(skill_dir)} stderr={res.stderr[:200]!r}",
        )

        # Zero side-effects check BEFORE spawning the concurrent TUI
        # (a live TUI legitimately persists CFG_PATH).
        cfg_bytes_after, cfg_mtime_after = _read_bytes_and_mtime(CFG_PATH)
        check(
            "cli zero side-effects: config bytes and mtime unchanged",
            cfg_bytes_after == cfg_bytes_before and cfg_mtime_after == cfg_mtime_before,
            f"mtime_before={cfg_mtime_before} mtime_after={cfg_mtime_after}",
        )
        debug_log_cli = os.path.join(tmp_cwd, "riont-debug.log")
        debug_log_skill = os.path.join(skill_cwd, "riont-debug.log")
        check(
            "cli zero side-effects: no riont-debug.log created under RIONT_DEBUG=1",
            not os.path.exists(debug_log_cli) and not os.path.exists(debug_log_skill),
            f"cli_log={os.path.exists(debug_log_cli)} skill_log={os.path.exists(debug_log_skill)}",
        )

        # Concurrent TUI + CLI check: unique NT4 client IDs must not kick the TUI.
        tui = Tui()
        CURRENT["screen"] = tui.text
        check("cli concurrent: TUI reaches CONNECTED", wait_online(tui), tui.header())
        check(
            "cli concurrent: TUI receives topics",
            wait_until(lambda: hud_topic_count(tui) > 0, timeout=10),
            tui.header(),
        )
        r_s1 = _run_cli(["status", "-t", TARGET], tmp_cwd, cli_env)
        s1_data, s1_err = _parse_json(r_s1.stdout)
        r_g = _run_cli(["get", "-t", TARGET, "SmartDashboard/CliKP"], tmp_cwd, cli_env)
        g_data, g_err = _parse_json(r_g.stdout)
        r_s2 = _run_cli(["status", "-t", TARGET], tmp_cwd, cli_env)
        s2_data, s2_err = _parse_json(r_s2.stdout)
        g_topics = g_data.get("topics", []) if isinstance(g_data, dict) else []
        check(
            "cli concurrent: status + get succeed without kicking TUI",
            r_s1.returncode == 0
            and s1_err is None
            and isinstance(s1_data, dict)
            and s1_data.get("connected") is True
            and r_g.returncode == 0
            and g_err is None
            and len(g_topics) == 1
            and g_topics[0].get("value") == 1.25
            and r_s2.returncode == 0
            and s2_err is None
            and isinstance(s2_data, dict)
            and s2_data.get("connected") is True
            and tui.alive
            and is_connected_hud(tui.header()),
            f"alive={tui.alive} header={tui.header()!r} s1={r_s1.returncode} g={r_g.returncode} s2={r_s2.returncode}",
        )
    finally:
        if watch_proc is not None and watch_proc.poll() is None:
            try:
                watch_proc.kill()
                watch_proc.wait(timeout=5)
            except Exception:
                pass
        if tui is not None:
            tui.close()
        CURRENT["screen"] = prev_screen
        for pub in pubs:
            try:
                pub.close()
            except Exception:
                pass
        try:
            harness.flush()
        except Exception:
            pass
        for d in (tmp_cwd, skill_cwd, skill_home):
            shutil.rmtree(d, ignore_errors=True)


# ---------------------------------------------------------------------------
# main
# ---------------------------------------------------------------------------

def main():
    ensure_binary()
    server = Server()
    server.start()
    print("server up", flush=True)

    harness = ntcore.NetworkTableInstance.getDefault()
    harness.startClient4("harness")
    harness.setServer("127.0.0.1", PORT)
    for _ in range(50):
        if harness.isConnected():
            break
        time.sleep(0.1)
    assert harness.isConnected(), "harness could not connect to server"

    opts = ntcore.PubSubOptions(periodic=0.05, topicsOnly=False)
    kp_read = harness.getDoubleTopic("/SmartDashboard/kP").subscribe(-1.0, opts)
    al_read = harness.getStringTopic("/SmartDashboard/Alliance").subscribe("", opts)
    cl_read = harness.getBooleanTopic("/SmartDashboard/Climb Locked").subscribe(False, opts)

    tui = Tui()
    CURRENT["screen"] = tui.text

    steps = [
        ("boot", lambda: scenario_boot(server, harness, tui)),
        ("hud", lambda: scenario_hud(tui)),
        ("tree", lambda: scenario_tree(tui)),
        ("dock", lambda: scenario_dock(tui)),
        ("pin", lambda: scenario_pin(tui)),
        ("edit+publish", lambda: scenario_edit_publish(tui, kp_read, al_read, cl_read)),
        ("stacking", lambda: scenario_stacking(tui)),
        ("reconnect", lambda: scenario_reconnect(tui, server)),
        ("retarget", lambda: scenario_retarget(tui)),
        ("last-target-persist", lambda: scenario_last_target_persist()),
        ("presets", lambda: scenario_presets(tui)),
        ("settings", lambda: scenario_settings(tui)),
        ("save-preset", lambda: scenario_save_preset(tui)),
        ("ssh-restart", lambda: scenario_ssh_restart(tui)),
        ("field", lambda: scenario_field(tui)),
        ("quit", lambda: scenario_quit(tui, server)),
        # Roadmap 10: same contracts at other viewports, second instances
        # against the same server. After `quit` — they seed the hermetic
        # config's last_view, which a live Tui would re-persist over.
        ("wide-viewport", lambda: scenario_wide_viewport()),
        ("short-viewport", lambda: scenario_short_viewport()),
        ("cli", lambda: scenario_cli(harness)),
    ]

    status = 0
    try:
        for name, fn in steps:
            print(f"\n--- scenario: {name} ---", flush=True)
            try:
                fn()
            except HarnessFailure:
                status = 1
                break
    finally:
        tui.close()
        server.stop()
        try:
            os.remove(os.path.join(ROOT, ".nt-views.json"))
        except OSError:
            pass

    print("", flush=True)
    if FAILED:
        print(f"==== {len(FAILED)} check(s) failed (continue mode) ====")
        for n in FAILED:
            print(f"  - {n}")
        return 1
    if status:
        print("==== harness aborted at first failure (fail-fast mode) ====")
        print("    all checks before it passed; fix that one, re-run.")
        return 1
    print("==== all checks passed ====")
    return 0


if __name__ == "__main__":
    sys.exit(main())
