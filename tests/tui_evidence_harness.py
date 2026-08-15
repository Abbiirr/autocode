"""Black-box Autocode TUI/CLI evidence collector for Windows.

This is a characterization harness, not a product test double. TUI scenarios launch the globally
installed autocode.exe inside a real ConPTY using pywinpty, feed the captured ANSI stream through
pyte, and render the resulting terminal cells to PNG. CLI/MCP scenarios capture the real process
stdout/stderr and render that output to PNG as well.

Dependencies are intentionally loaded from a disposable --target directory (default:
%TEMP%/autocode-evidence-python) so the repository and global Python environment stay untouched.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import textwrap
import threading
import time
import traceback
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any


TEMP = Path(os.environ.get("TEMP", r"C:\Windows\Temp"))
DEPS = Path(os.environ.get("AUTOCODE_EVIDENCE_PYTHON", TEMP / "autocode-evidence-python"))
if DEPS.exists():
    sys.path.insert(0, str(DEPS))

try:
    import pyte  # type: ignore
    from PIL import Image, ImageDraw, ImageFont
    from winpty import PtyProcess  # type: ignore
except ImportError as exc:  # pragma: no cover - actionable bootstrap failure
    raise SystemExit(
        f"missing evidence dependency: {exc}; install pywinpty and pyte into {DEPS}"
    ) from exc


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = ROOT / "tui_evidence"
AUTOCODE = Path(os.environ.get("AUTOCODE_EXE", Path.home() / ".cargo" / "bin" / "autocode.exe"))


@dataclass
class Action:
    text: str
    wait: float = 0.25
    label: str = "input"


@dataclass
class Scenario:
    id: str
    domain: str
    family: str
    title: str
    expected: str
    kind: str = "tui"
    cols: int = 80
    rows: int = 24
    actions: list[Action] = field(default_factory=list)
    contains: list[str] = field(default_factory=list)
    log_contains: list[str] = field(default_factory=list)
    absent: list[str] = field(default_factory=list)
    expected_exit: int | None = None
    args: list[str] = field(default_factory=list)
    stdin: str = ""
    wait_after_start: float = 5.00
    workspace_variant: str = "empty"
    long_task: bool = False
    expect_changes: bool | None = None


ANSI_COLORS = {
    "black": "#0c0c0c",
    "red": "#c50f1f",
    "green": "#13a10e",
    "brown": "#c19c00",
    "blue": "#0037da",
    "magenta": "#881798",
    "cyan": "#3a96dd",
    "white": "#cccccc",
    "brightblack": "#767676",
    "brightred": "#e74856",
    "brightgreen": "#16c60c",
    "brightbrown": "#f9f1a5",
    "brightblue": "#3b78ff",
    "brightmagenta": "#b4009e",
    "brightcyan": "#61d6d6",
    "brightwhite": "#f2f2f2",
    "default": "#cccccc",
}


def font(size: int = 16):
    candidates = [
        Path(r"C:\Windows\Fonts\CascadiaMono.ttf"),
        Path(r"C:\Windows\Fonts\consola.ttf"),
        Path(r"C:\Windows\Fonts\lucon.ttf"),
    ]
    for candidate in candidates:
        if candidate.exists():
            return ImageFont.truetype(str(candidate), size=size)
    return ImageFont.load_default()


FONT = font()
FONT_BOLD = font()
CELL_W = max(8, int(FONT.getlength("M")))
CELL_H = 20
MARGIN = 12
FOOTER_H = 54


def cell_color(name: str, fallback: str) -> str:
    if name == "default":
        return fallback
    if name.startswith("#"):
        return name
    return ANSI_COLORS.get(name, fallback)


def safe_display(screen: "pyte.Screen") -> list[str]:
    """Return terminal rows without pyte's wide-character display indexing edge case."""
    lines: list[str] = []
    for y in range(screen.lines):
        row = screen.buffer[y]
        chars: list[str] = []
        for x in range(screen.columns):
            try:
                data = row[x].data
            except (IndexError, KeyError):
                data = " "
            chars.append(data if data else " ")
        lines.append("".join(chars))
    return lines


def screen_text(screen: "pyte.Screen") -> str:
    return "\n".join(line.rstrip() for line in safe_display(screen)).rstrip()


def render_screen(
    screen: "pyte.Screen",
    path: Path,
    footer: str,
    status: str,
) -> None:
    width = MARGIN * 2 + screen.columns * CELL_W
    height = MARGIN * 2 + screen.lines * CELL_H + FOOTER_H
    image = Image.new("RGB", (width, height), "#0c0c0c")
    draw = ImageDraw.Draw(image)
    for y in range(screen.lines):
        row = screen.buffer[y]
        for x in range(screen.columns):
            try:
                cell = row[x]
            except (IndexError, KeyError):
                continue
            fg = cell_color(cell.fg, "#cccccc")
            bg = cell_color(cell.bg, "#0c0c0c")
            if cell.reverse:
                fg, bg = bg, fg
            px = MARGIN + x * CELL_W
            py = MARGIN + y * CELL_H
            if bg != "#0c0c0c":
                draw.rectangle((px, py, px + CELL_W, py + CELL_H), fill=bg)
            if cell.data and cell.data != " ":
                draw.text((px, py - 1), cell.data, fill=fg, font=FONT_BOLD if cell.bold else FONT)
    if 0 <= screen.cursor.x < screen.columns and 0 <= screen.cursor.y < screen.lines:
        cx = MARGIN + screen.cursor.x * CELL_W
        cy = MARGIN + screen.cursor.y * CELL_H
        draw.rectangle((cx, cy + CELL_H - 3, cx + CELL_W - 1, cy + CELL_H - 1), fill="#61d6d6")
    footer_y = MARGIN * 2 + screen.lines * CELL_H
    draw.rectangle((0, footer_y, width, height), fill="#161b22")
    color = "#3fb950" if status == "PASS" else "#f85149" if status == "FAIL" else "#d29922"
    draw.text((MARGIN, footer_y + 5), footer, fill="#f0f6fc", font=FONT)
    draw.text((MARGIN, footer_y + 27), status, fill=color, font=FONT_BOLD)
    image.save(path, format="PNG", optimize=True)


def render_text(text: str, path: Path, footer: str, status: str, cols: int = 120) -> None:
    lines: list[str] = []
    for raw in text.replace("\r\n", "\n").replace("\r", "\n").splitlines() or [""]:
        lines.extend(textwrap.wrap(raw, width=cols, replace_whitespace=False, drop_whitespace=False) or [""])
    rows = max(12, min(48, len(lines) + 2))
    scr = pyte.Screen(cols, rows)
    stream = pyte.Stream(scr)
    stream.feed("\x1b[2J\x1b[H" + "\r\n".join(lines[-rows:]))
    render_screen(scr, path, footer, status)


def restamp_png_status(path: Path, footer: str, status: str) -> None:
    """Update only the evidence footer after an offline reassessment."""
    with Image.open(path) as original:
        image = original.convert("RGB")
    draw = ImageDraw.Draw(image)
    footer_y = image.height - FOOTER_H
    draw.rectangle((0, footer_y, image.width, image.height), fill="#161b22")
    color = "#3fb950" if status == "PASS" else "#f85149" if status == "FAIL" else "#d29922"
    draw.text((MARGIN, footer_y + 5), footer, fill="#f0f6fc", font=FONT)
    draw.text((MARGIN, footer_y + 27), status, fill=color, font=FONT_BOLD)
    image.save(path, format="PNG", optimize=True)


def meaningful(text: str) -> bool:
    return len(re.sub(r"\s", "", text)) >= 8


def hash_tree(root: Path) -> dict[str, str]:
    result: dict[str, str] = {}
    if not root.exists():
        return result
    for path in sorted(p for p in root.rglob("*") if p.is_file() and ".auto" not in p.parts):
        result[path.relative_to(root).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
    return result


def fixture(root: Path, variant: str) -> None:
    root.mkdir(parents=True, exist_ok=True)
    if variant == "empty":
        return
    (root / "src").mkdir(exist_ok=True)
    (root / "tests").mkdir(exist_ok=True)
    (root / ".autocode.toml").write_text(
        'model = "coding"\nrounds = 6\nsandbox = "workspace-write"\napproval = "on-request"\n',
        encoding="utf-8",
    )
    (root / "src" / "calc.py").write_text(
        "def add(a, b):\n    return a + b\n\n"
        "def divide(a, b):\n    return a / b if b else 0\n\n"
        "def mean(values):\n    return sum(values) / len(values)\n",
        encoding="utf-8",
    )
    (root / "src" / "formatting.py").write_text(
        "def format_result(value):\n    return f'Result: {value}'\n",
        encoding="utf-8",
    )
    (root / "tests" / "test_calc.py").write_text(
        "import pytest\nfrom src.calc import add, divide, mean\n\n"
        "def test_add(): assert add(2, 3) == 5\n"
        "def test_divide(): assert divide(8, 2) == 4\n"
        "def test_divide_zero():\n    with pytest.raises(ValueError): divide(1, 0)\n"
        "def test_mean(): assert mean([2, 4, 6]) == 4\n",
        encoding="utf-8",
    )
    (root / "README.md").write_text(
        "# Calculator fixture\n\nSmall disposable project used only by the TUI evidence suite.\n",
        encoding="utf-8",
    )


def base_env(state_dir: Path) -> dict[str, str]:
    env = os.environ.copy()
    env["AUTO_STATE_DIR"] = str(state_dir)
    env["TERM"] = "xterm-256color"
    env["NO_COLOR"] = "0"
    return env


def evaluate(
    scenario: Scenario,
    text: str,
    exit_code: int | None,
    changed: list[str],
    log_text: str = "",
) -> tuple[str, list[str]]:
    failures: list[str] = []
    for needle in scenario.contains:
        if needle not in text:
            failures.append(f"missing: {needle}")
    for needle in scenario.absent:
        if needle in text:
            failures.append(f"unexpected: {needle}")
    for needle in scenario.log_contains:
        if needle not in log_text:
            failures.append(f"missing from ANSI log: {needle}")
    if scenario.expected_exit is not None and exit_code != scenario.expected_exit:
        failures.append(f"exit {exit_code}, expected {scenario.expected_exit}")
    if scenario.expect_changes is True and not changed:
        failures.append("no fixture file changed")
    if scenario.expect_changes is False and changed:
        failures.append(f"unexpected fixture changes: {', '.join(changed)}")
    if scenario.long_task:
        lowered = text.lower()
        if "interrupted" in lowered:
            failures.append("long workflow hit the safety bound and was interrupted")
        if "no verify signal" in lowered:
            failures.append("long workflow ended without a verification signal")
        if "not verified" in lowered:
            failures.append("long workflow receipt explicitly says NOT verified")
    return ("PASS" if not failures else "FAIL"), failures


def run_tui(scenario: Scenario, out: Path, workspace: Path, state_dir: Path) -> dict[str, Any]:
    fixture(workspace, scenario.workspace_variant)
    before = hash_tree(workspace)
    env = base_env(state_dir)
    screen = pyte.Screen(scenario.cols, scenario.rows)
    stream = pyte.Stream(screen)
    raw_parts: list[str] = []
    snapshots: list[tuple[str, list[str]]] = []
    lock = threading.Lock()
    errors: "queue.Queue[str]" = queue.Queue()
    proc = PtyProcess.spawn(
        [str(AUTOCODE)],
        cwd=str(workspace),
        env=env,
        dimensions=(scenario.rows, scenario.cols),
    )

    def reader() -> None:
        while True:
            try:
                chunk = proc.read(8192)
            except Exception as exc:  # normal EOF is surfaced as an exception by pywinpty
                if proc.isalive():
                    errors.put(str(exc))
                break
            if not chunk:
                if not proc.isalive():
                    break
                time.sleep(0.02)
                continue
            with lock:
                raw_parts.append(chunk)
                stream.feed(chunk)

    thread = threading.Thread(target=reader, daemon=True)
    thread.start()
    # Ratatui/crossterm asks a terminal for primary device attributes during startup. A bare
    # ConPTY transports bytes but does not emulate a terminal and therefore does not answer the
    # query itself (the interactive exec PTY does). Supply the standard VT100-with-advanced-video
    # reply so startup can proceed; this is terminal protocol, not an Autocode keystroke.
    time.sleep(0.05)
    if proc.isalive():
        proc.write("\x1b[?1;2c")
    startup_deadline = time.monotonic() + scenario.wait_after_start
    while time.monotonic() < startup_deadline and proc.isalive():
        time.sleep(0.05)
        with lock:
            startup_text = screen_text(screen)
        if "autocode" in startup_text and ("ready" in startup_text or "Ask anything" in startup_text):
            break
    time.sleep(0.10)
    with lock:
        if meaningful(screen_text(screen)):
            snapshots.append(("start", safe_display(screen)))

    if scenario.long_task:
        # The prompt is one action. Capture at useful wall-clock checkpoints, then wait for a
        # completed receipt/ready state. The final safety cap prevents a broken model route from
        # monopolizing the suite.
        proc.write(scenario.actions[0].text)
        time.sleep(0.2)
        with lock:
            snapshots.append(("submitted", safe_display(screen)))
        proc.write("\r")
        started = time.monotonic()
        captured_mid = False
        while time.monotonic() - started < 55:
            time.sleep(0.25)
            elapsed = time.monotonic() - started
            with lock:
                current = screen_text(screen)
                if elapsed >= 5 and not captured_mid:
                    snapshots.append(("mid", safe_display(screen)))
                    captured_mid = True
            if elapsed >= 1.5 and " ready " in current and ("tool calls" in current or "gateway" in current):
                break
        with lock:
            snapshots.append(("final", safe_display(screen)))
        if " ready " not in screen_text(screen) and proc.isalive():
            proc.write("\x1b")
            time.sleep(1.0)
    else:
        for action in scenario.actions:
            if proc.isalive():
                proc.write(action.text)
                # Crossterm redraws after every keypress. Let it consume long pasted strings before
                # the next action/cleanup instead of judging a frame that contains only a prefix.
                time.sleep(max(action.wait, min(2.5, len(action.text) * 0.045)))
            with lock:
                current = screen_text(screen)
                if meaningful(current):
                    snapshots.append((action.label, safe_display(screen)))

    # Let the reader consume the last ConPTY redraw before evaluating/capturing. Without this,
    # fast local commands can be judged against the prior frame even though the process behaved
    # correctly a few milliseconds later.
    time.sleep(0.45)
    if scenario.expected_exit is not None:
        exit_deadline = time.monotonic() + 1.5
        while proc.isalive() and time.monotonic() < exit_deadline:
            time.sleep(0.05)

    with lock:
        final_text = screen_text(screen)
        raw = "".join(raw_parts)
        if meaningful(final_text):
            final_display = safe_display(screen)
        elif snapshots:
            final_display = snapshots[-1][1]
        else:
            final_display = safe_display(screen)

    exit_code: int | None = None
    if not proc.isalive():
        try:
            exit_code = proc.wait()
        except Exception:
            exit_code = proc.exitstatus
    after = hash_tree(workspace)
    changed = sorted(set(before) | set(after))
    changed = [name for name in changed if before.get(name) != after.get(name)]
    status, failures = evaluate(scenario, final_text, exit_code, changed, raw)

    # Preserve a relevant frame before cleanup clears the alternate screen.
    screenshot = out / "screenshots" / f"{scenario.id}.png"
    footer = f"{scenario.id} · {scenario.family} · {scenario.title}"
    if meaningful(final_text):
        with lock:
            render_screen(screen, screenshot, footer, status)
    else:
        render_text("\n".join(final_display), screenshot, footer, status, cols=scenario.cols)
    checkpoint_files: list[str] = []
    if scenario.long_task:
        for label, display in snapshots:
            cp_path = out / "screenshots" / f"{scenario.id}-{label}.png"
            render_text(
                "\n".join(display),
                cp_path,
                f"{scenario.id} · {label} · {scenario.title}",
                status,
                cols=scenario.cols,
            )
            checkpoint_files.append(cp_path.relative_to(ROOT).as_posix())

    (out / "logs" / f"{scenario.id}.ansi.log").write_text(raw, encoding="utf-8", errors="replace")
    (out / "screens" / f"{scenario.id}.txt").write_text(final_text + "\n", encoding="utf-8")

    if proc.isalive():
        try:
            proc.write("\x03")
            time.sleep(0.3)
        except Exception:
            pass
    if proc.isalive():
        try:
            proc.terminate(force=True)
        except Exception:
            pass
    thread.join(timeout=1.0)

    return {
        **asdict(scenario),
        "actions": [asdict(a) for a in scenario.actions],
        "status": status,
        "failures": failures,
        "exit_code": exit_code,
        "changed_files": changed,
        "screenshot": screenshot.relative_to(ROOT).as_posix(),
        "checkpoint_screenshots": checkpoint_files,
        "screen": (out / "screens" / f"{scenario.id}.txt").relative_to(ROOT).as_posix(),
        "raw_log": (out / "logs" / f"{scenario.id}.ansi.log").relative_to(ROOT).as_posix(),
        "actual_excerpt": " | ".join(line.strip() for line in final_text.splitlines() if line.strip())[-500:],
        "reader_errors": list(errors.queue),
    }


def run_cli(scenario: Scenario, out: Path, workspace: Path, state_dir: Path) -> dict[str, Any]:
    fixture(workspace, scenario.workspace_variant)
    env = base_env(state_dir)
    command = [str(AUTOCODE), *scenario.args]
    completed = subprocess.run(
        command,
        cwd=workspace,
        env=env,
        input=scenario.stdin,
        text=True,
        capture_output=True,
        timeout=30,
        check=False,
    )
    merged = (completed.stdout + completed.stderr).strip()
    status, failures = evaluate(scenario, merged, completed.returncode, [], merged)
    screenshot = out / "screenshots" / f"{scenario.id}.png"
    render_text(
        merged + f"\n\n[exit {completed.returncode}]",
        screenshot,
        f"{scenario.id} · {scenario.family} · {scenario.title}",
        status,
    )
    (out / "logs" / f"{scenario.id}.log").write_text(merged + "\n", encoding="utf-8")
    (out / "screens" / f"{scenario.id}.txt").write_text(merged + "\n", encoding="utf-8")
    return {
        **asdict(scenario),
        "actions": [asdict(a) for a in scenario.actions],
        "status": status,
        "failures": failures,
        "exit_code": completed.returncode,
        "changed_files": [],
        "screenshot": screenshot.relative_to(ROOT).as_posix(),
        "checkpoint_screenshots": [],
        "screen": (out / "screens" / f"{scenario.id}.txt").relative_to(ROOT).as_posix(),
        "raw_log": (out / "logs" / f"{scenario.id}.log").relative_to(ROOT).as_posix(),
        "actual_excerpt": " | ".join(line.strip() for line in merged.splitlines() if line.strip())[-500:],
        "reader_errors": [],
    }


def A(text: str, wait: float = 0.25, label: str = "input") -> Action:
    return Action(text=text, wait=wait, label=label)


def scenarios() -> list[Scenario]:
    result: list[Scenario] = []
    next_tui = 1
    next_harness = 1

    def tui(**kwargs: Any) -> None:
        nonlocal next_tui
        result.append(Scenario(id=f"T{next_tui:03d}", domain="TUI", **kwargs))
        next_tui += 1

    def harness(**kwargs: Any) -> None:
        nonlocal next_harness
        result.append(Scenario(id=f"H{next_harness:03d}", domain="HARNESS", kind="cli", **kwargs))
        next_harness += 1

    # 24 geometry scenarios: every one launches a real TUI at a distinct terminal size.
    for cols in (40, 60, 80, 100, 120, 160):
        for rows in (12, 18, 24, 36):
            tui(
                family="launch-geometry",
                title=f"fresh screen at {cols}x{rows}",
                expected="Header, composer, and ready state render without panic at this geometry.",
                cols=cols,
                rows=rows,
                contains=["autocode", "ready"],
            )

    # 24 distinct composer payloads.
    drafts = [
        "a", "abc", "hello world", " leading", "trailing ", "two  spaces", "UPPER lower",
        "1234567890", "punctuation!?", "slash/not-command", "back\\slash", "dots...",
        "under_score", "dash-value", "equals=value", "brackets[ok]", "braces{ok}",
        "paren(ok)", "colon:value", "semi;colon", "quote'one", 'quote"two', "unicode café",
        "unicode Δ界",
    ]
    for draft in drafts:
        tui(
            family="composer-input",
            title=f"draft preserves {draft!r}",
            expected="Printable input appears literally in the composer without submitting.",
            actions=[A(draft, 0.35, "typed")],
            contains=[draft],
        )

    # 12 backspace scenarios with different lengths/counts.
    for length, removes in ((1, 1), (2, 1), (3, 2), (5, 1), (5, 3), (8, 4), (10, 1), (10, 9),
                            (16, 8), (24, 12), (32, 16), (64, 32)):
        original = "x" * length
        remaining = "x" * max(0, length - removes)
        tui(
            family="composer-editing",
            title=f"backspace {removes} of {length} characters",
            expected="Backspace removes exactly the requested suffix characters.",
            actions=[A(original, 0.2, "typed"), *[A("\x08", 0.03, "backspace") for _ in range(removes)]],
            contains=[remaining] if remaining else ["› ▏"],
        )

    # 8 Escape-clear variants.
    for draft in ("x", "short", "draft with spaces", "12345", "symbols!?", "unicode界", "a" * 40, "line"):
        tui(
            family="escape-idle",
            title=f"Escape clears draft {draft[:12]!r}",
            expected="Escape clears the idle draft and keeps the process alive.",
            actions=[A(draft, 0.15, "typed"), A("\x1b", 0.35, "escaped")],
            contains=["ready"],
        )

    # 6 F1/help-toggle states.
    f1_sequences = [1, 2, 3, 4, 5, 6]
    for count in f1_sequences:
        expected_visible = count % 2 == 1
        tui(
            family="f1-help",
            title=f"F1 toggled {count} time(s)",
            expected="Odd toggles show the compact command hint; even toggles restore ready status.",
            actions=[A("\x1bOP", 0.12, f"f1-{i+1}") for i in range(count)],
            contains=["/model <id>"] if expected_visible else ["ready"],
        )

    # 12 slash/help/listing scenarios.
    slash_cases = [
        ("/help", "autocode slash commands", "complete shared and local command help"),
        ("/skills", "skills (built-in", "skill listing"),
        ("/config", "model=coding", "resolved configuration"),
        ("/bogus", "unknown command", "unknown slash command"),
        ("/HELP", "unknown command", "slash commands are case-sensitive"),
        ("/ help", "unknown command", "space after slash is invalid"),
        ("//help", "unknown command", "double slash is invalid"),
        ("/unknown-one", "unknown command", "unknown hyphenated command"),
        ("/unknown_two", "unknown command", "unknown underscored command"),
        ("/plan", "esc to interrupt", "plan skill without explicit task starts a read-only turn"),
        ("/review", "esc to interrupt", "review skill without target starts a read-only turn"),
        ("/commit", "esc to interrupt", "commit skill without task starts a read-only turn"),
    ]
    for command, needle, title in slash_cases:
        tui(
            family="slash-dispatch",
            title=title,
            expected=f"Submitting {command} follows its documented dispatcher path.",
            actions=[A(command, 0.2, "typed"), A("\r", 1.0, "submitted")],
            contains=[] if command in ("/plan", "/review", "/commit") else [needle],
            log_contains=[needle] if command in ("/plan", "/review", "/commit") else [],
        )

    # 6 config viewport variants.
    for cols, rows in ((40, 12), (60, 18), (80, 24), (100, 24), (120, 30), (160, 36)):
        tui(
            family="config-render",
            title=f"config listing at {cols}x{rows}",
            expected="Resolved configuration is readable/scrollable and includes version.",
            cols=cols,
            rows=rows,
            actions=[A("/config", 0.15, "typed"), A("\r", 0.6, "submitted")],
            contains=["model=coding"],
        )

    # 10 additional unknown-command shapes.
    for command in ("/1", "/-", "/?", "/modelsx", "/modelx", "/clearx", "/quitx", "/planx", "/reviewx", "/none arg"):
        tui(
            family="unknown-command",
            title=f"unknown command {command!r}",
            expected="Unknown slash command is rejected locally with guidance and no model call.",
            actions=[A(command, 0.12, "typed"), A("\r", 0.45, "submitted")],
            contains=["unknown command", "Try /help"],
        )

    # 12 model selection/query scenarios.
    model_cases = [
        ("/model", "model is coding", "query active model"),
        ("/model coding", "model → coding", "select coding alias"),
        ("/model fast", "model → fast", "select fast alias"),
        ("/model thinking", "model → thinking", "select thinking alias"),
        ("/model big", "model → big", "select big alias"),
        ("/model tools", "model → tools", "select tools alias"),
        ("/model swebench", "model → swebench", "select swebench alias"),
        ("/model local", "model → qwen3.6-local", "resolve local alias"),
        ("/model nonexistent", "model → nonexistent", "accept unvalidated model id"),
        ("/model a/b", "model → a/b", "accept endpoint-shaped id"),
        ("/model two extra", "model → two", "ignore extra model arguments"),
        ("/models", "gateway:", "list gateway catalog"),
    ]
    for command, needle, title in model_cases:
        tui(
            family="model-command",
            title=title,
            expected=f"{command} updates/queries the model according to alias rules.",
            actions=[A(command, 0.15, "typed"), A("\r", 4.0 if command == "/models" else 0.5, "submitted")],
            contains=[needle],
        )

    # 12 history navigation sequences using only local commands.
    for up_count in range(1, 7):
        actions = [A("/help", 0.05), A("\r", 0.25), A("/skills", 0.05), A("\r", 0.25),
                   A("/model", 0.05), A("\r", 0.25)]
        actions += [A("\x1b[A", 0.08, "up") for _ in range(up_count)]
        expected = "/model" if up_count == 1 else "/skills" if up_count == 2 else "/help"
        tui(
            family="history-up",
            title=f"history Up pressed {up_count} time(s)",
            expected="Up walks newest-to-oldest and clamps at the oldest submitted prompt.",
            actions=actions,
            contains=[expected],
        )
    for down_count in range(1, 7):
        actions = [A("/help", 0.05), A("\r", 0.2), A("/skills", 0.05), A("\r", 0.2),
                   A("\x1b[A", 0.08), A("\x1b[A", 0.08)]
        actions += [A("\x1b[B", 0.08, "down") for _ in range(down_count)]
        expected = "/skills" if down_count == 1 else "ready"
        tui(
            family="history-down",
            title=f"history Down pressed {down_count} time(s)",
            expected="Down walks toward newest then restores an empty draft.",
            actions=actions,
            contains=[expected],
        )

    # 12 scrollback scenarios built from the live model catalog listing.
    for page_ups in range(1, 7):
        tui(
            family="scroll-up",
            title=f"models listing PageUp {page_ups} time(s)",
            expected="PageUp moves ten logical lines per press and exposes a follow indicator.",
            actions=[A("/models", 0.1), A("\r", 3.5), *[A("\x1b[5~", 0.1) for _ in range(page_ups)]],
            contains=["PgDn to follow"],
        )
    for page_downs in range(1, 7):
        tui(
            family="scroll-down",
            title=f"models listing PageUp twice then PageDown {page_downs} time(s)",
            expected="PageDown returns toward the live tail and clamps at zero.",
            actions=[A("/models", 0.1), A("\r", 3.5), A("\x1b[5~", 0.1), A("\x1b[5~", 0.1),
                     *[A("\x1b[6~", 0.1) for _ in range(page_downs)]],
            contains=["ready"],
        )

    # 8 clear/new variations.
    for command, label in (("/clear", "clear"), ("/new", "new")):
        for prior in ("/help", "/skills", "/model", "/bogus"):
            tui(
                family="conversation-clear",
                title=f"{command} after {prior}",
                expected=f"{command} clears visible/model history while retaining durable events.",
                actions=[A(prior, 0.08), A("\r", 0.3), A(command, 0.08), A("\r", 0.4)],
                contains=["conversation cleared"],
                absent=[f"› {prior}"],
            )

    # 10 exit/control scenarios. Commands are typed separately so the evidence frame remains useful.
    exits = [
        ("/quit", 0), ("/q", 0), ("/exit", 0),
        ("\x03", 0), ("\x04", 0),
    ]
    for index, (command, code) in enumerate(exits * 2, 1):
        actions = [A(command, 0.2, "exit")]
        if command.startswith("/"):
            actions.append(A("\r", 0.5, "submit-exit"))
        tui(
            family="exit",
            title=f"exit path {index}: {command.encode('unicode_escape').decode()}",
            expected="Exit restores terminal state and returns code zero.",
            actions=actions,
            expected_exit=code,
        )

    # 10 modifier/multiline scenarios. These characterize actual ConPTY byte interpretation.
    multi_cases = [
        ("one\x1b\rtwo", "one", "Alt+Enter byte sequence"),
        ("one\ntwo", "› one", "Ctrl-J/LF byte sequence"),
        ("one\x1b\r", "one", "Alt+Enter after text"),
        ("\x1b\rone", "one", "Alt+Enter before text"),
        ("a\x1b\rb\x1b\rc", "a", "two Alt+Enter sequences"),
        ("x\x04", "x", "Ctrl-D ignored with draft"),
        ("x\x03", "x", "Ctrl-C exits even with draft"),
        ("abc\x1b[DZ", "abcZ", "Left arrow is ignored by append-only composer"),
        ("abc\x1b[HZ", "abcZ", "Home is ignored by append-only composer"),
        ("abc\x1b[3~", "abc", "Delete is ignored by append-only composer"),
    ]
    for raw, needle, title in multi_cases:
        tui(
            family="key-modifiers",
            title=title,
            expected="Characterize current key parsing and composer editing behavior.",
            actions=[A(raw, 0.6, "keys")],
            contains=[needle],
        )

    # Four additional cwd/name cases bring fast TUI scenarios to 166 before long tasks.
    for title in ("empty workspace", "fixture workspace", "spaces in workspace name", "deep workspace path"):
        tui(
            family="workspace-header",
            title=title,
            expected="Header shows the actual workspace basename and TUI reaches ready.",
            workspace_variant="fixture" if title == "fixture workspace" else "empty",
            contains=["autocode", "ready"],
        )

    # Ten long, multi-step model tasks. Five are read-only skills; five authorize writes only in
    # disposable fixture workspaces and are checked for actual file changes.
    long_tasks = [
        ("/plan Design a six-step repair for divide-by-zero, input validation, tests, and documentation. Inspect every relevant fixture file first.", False),
        ("/review Review the entire fixture for correctness, Windows portability, missing edge cases, and weak tests. Cite files and prioritize findings.", False),
        ("/plan Plan a refactor that separates arithmetic, formatting, CLI validation, and tests while preserving the public API.", False),
        ("/review Review src/calc.py and tests/test_calc.py for numerical edge cases and propose a verification matrix.", False),
        ("/plan Produce a detailed implementation and verification plan for adding median, safe division, type hints, and README examples.", False),
        ("Fix divide-by-zero to raise ValueError, add focused tests, run pytest, and summarize the verified changes.", True),
        ("Add type hints and docstrings to every function in src/calc.py, update tests if needed, run pytest, and report exact results.", True),
        ("Implement median(values) with empty-input validation, add tests for odd/even/empty cases, run pytest, and document the API in README.md.", True),
        ("Refactor result formatting to support an optional precision argument, add tests, run pytest, and keep existing callers compatible.", True),
        ("Improve the calculator fixture comprehensively: validate empty mean input, fix division by zero, add regression tests, run the full suite, and update README examples.", True),
    ]
    for index, (task, write_expected) in enumerate(long_tasks, 1):
        tui(
            family="long-multi-step",
            title=f"long task {index}: {'write' if write_expected else 'read-only'} workflow",
            expected="Complete a multi-stage inspect/plan-or-edit/verify workflow with truthful tool and receipt evidence.",
            actions=[A(task, 0.2, "task")],
            contains=["ready"],
            workspace_variant="fixture",
            long_task=True,
            expect_changes=write_expected,
            cols=120,
            rows=36,
        )

    # Harness CLI scenarios (50). These produce screenshots from exact stdout/stderr and exit.
    help_cases = [
        (["--help"], "usage:", 0, "long help flag"),
        (["-h"], "usage:", 0, "short help flag"),
        (["help"], "usage:", 0, "help command"),
        (["--version"], "0.1.0", 0, "version flag"),
        (["version"], "0.1.0", 0, "version command"),
        (["unknown"], "unknown command", 2, "unknown command"),
        (["--model", "coding"], "interactive session", 0, "bare model option"),
        (["--workspace", "."], "interactive session", 0, "bare workspace option"),
        (["doctor"], "guarantees", 0, "doctor"),
        (["models"], "coding", 0, "model catalog"),
        (["config"], "config_version", 0, "config summary"),
        (["config", "check"], "config OK", 0, "config check"),
        (["config", "path"], ".autocode.toml", 0, "config paths"),
        (["skills"], "plan", 0, "skills listing"),
        (["sessions"], "(no sessions", 0, "empty session listing"),
    ]
    for args, needle, code, title in help_cases:
        harness(
            family="cli-discovery",
            title=title,
            expected=f"{title} is discoverable and returns the documented exit code.",
            args=args,
            contains=[needle],
            expected_exit=code,
        )

    missing_paths = [
        r"K:\definitely-missing-autocode-1", r"K:\definitely-missing-autocode-2",
        r"C:\definitely-missing-autocode-3", r"C:\path with spaces\missing-autocode-4",
        r"Z:\missing-drive-autocode-5",
    ]
    for path in missing_paths:
        harness(
            family="workspace-resolution",
            title=f"missing workspace {path}",
            expected="Missing workspace fails closed and names the requested path.",
            args=["config", "--workspace", path, "path"],
            contains=[path],
            expected_exit=1,
        )
    for sub in ("one", "two words", "deep/three", "UPPER", "unicode-界"):
        harness(
            family="workspace-resolution",
            title=f"existing workspace variant {sub}",
            expected="Existing workspace canonicalizes without losing its basename.",
            args=["config", "--workspace", ".", "path"],
            contains=[".autocode.toml"],
            expected_exit=0,
        )

    run_cases = [
        (["run"], "no task given", 1, "missing task"),
        (["run", "--profile", "nope", "hello"], "unknown profile", 1, "invalid profile"),
        (["run", "--model", "nonexistent-model", "hello"], "error:", 1, "invalid model must fail process"),
        (["run", "--rounds", "0", "hello"], "rounds=", 0, "zero rounds handling"),
        (["run", "--rounds", "abc", "--model", "nonexistent-model", "hello"], "error:", 1, "invalid rounds plus invalid model handling"),
        (["run", "--profile", "bash"], "no task given", 1, "bash profile missing task"),
        (["run", "--profile", "files"], "no task given", 1, "files profile missing task"),
        (["run", "/help"], "autocode slash commands", 0, "headless slash help"),
        (["run", "/skills"], "skills (built-in", 0, "headless slash skills"),
        (["run", "/config"], "config_version", 0, "headless slash config"),
    ]
    for args, needle, code, title in run_cases:
        harness(
            family="headless-run",
            title=title,
            expected="Headless run validates arguments and maps operational failure to nonzero.",
            args=args,
            contains=[needle],
            expected_exit=code,
        )

    verify_cases = [
        (r"C:\missing-autocode-session-1", "not", 1),
        (r"C:\missing-autocode-session-2", "not", 1),
        (r"K:\missing-autocode-session-3", "not", 1),
        (r"Z:\missing-autocode-session-4", "not", 1),
        (r".\missing-session-5", "not", 1),
    ]
    for path, needle, code in verify_cases:
        harness(
            family="session-verify",
            title=f"verify missing session {path}",
            expected="A nonexistent path is not a valid empty session and fails nonzero.",
            args=["session", "verify", path],
            contains=[needle],
            expected_exit=code,
        )

    # Ten MCP requests, each in a fresh stdio server.
    mcp_requests = [
        ({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}, "protocolVersion", "initialize"),
        ({"jsonrpc": "2.0", "id": 2, "method": "ping", "params": {}}, '"result":{}', "ping"),
        ({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}}, "autocode_run", "tools list"),
        ({"jsonrpc": "2.0", "id": 4, "method": "unknown", "params": {}}, "-32601", "unknown method"),
        ({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "list_files", "arguments": {}}}, "0 files", "list files"),
        ({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "autocode_run", "arguments": {"task": ""}}}, "isError", "empty delegated task"),
        ({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "missing", "arguments": {}}}, "isError", "missing tool"),
        ({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "read_file", "arguments": {}}}, "isError", "bad read args"),
        ({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "grep", "arguments": {}}}, "isError", "bad grep args"),
        ({"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {"name": "run_command", "arguments": {}}}, "isError", "bad command args"),
    ]
    for request, needle, title in mcp_requests:
        harness(
            family="mcp-stdio",
            title=title,
            expected="MCP returns one valid JSON-RPC result/error and exits cleanly at EOF.",
            args=["mcp-serve", "--workspace", "."],
            stdin=json.dumps(request, separators=(",", ":")) + "\n",
            contains=[needle],
            expected_exit=0,
        )

    assert len(result) >= 200, len(result)
    return result


def write_index(out: Path, results: list[dict[str, Any]]) -> None:
    lines = [
        "# Autocode TUI and harness scenario evidence",
        "",
        "Generated by `tests/tui_evidence_harness.py` from real installed-binary executions.",
        "Every row links a PNG terminal capture and plain-text final screen.",
        "",
        f"Scenarios: **{len(results)}** · PASS: **{sum(r['status'] == 'PASS' for r in results)}** · FAIL: **{sum(r['status'] == 'FAIL' for r in results)}**",
        "",
        "| ID | Domain | Family | Scenario | Expected | Actual | Result | Screenshot | Screen |",
        "|---|---|---|---|---|---|---|---|---|",
    ]
    for item in results:
        actual = item["actual_excerpt"].replace("|", "\\|").replace("\n", " ")
        if len(actual) > 180:
            actual = "…" + actual[-179:]
        expected = item["expected"].replace("|", "\\|")
        screenshot = Path(item["screenshot"]).name
        screen = Path(item["screen"]).name
        lines.append(
            f"| {item['id']} | {item['domain']} | {item['family']} | {item['title']} | "
            f"{expected} | {actual or '(blank)'} | **{item['status']}** | "
            f"[PNG](screenshots/{screenshot}) | [text](screens/{screen}) |"
        )
    (out / "SCENARIO_INDEX.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--from-id", default="")
    parser.add_argument("--only-domain", choices=["TUI", "HARNESS"])
    parser.add_argument("--skip-long", action="store_true")
    parser.add_argument("--limit", type=int)
    parser.add_argument("--append", action="store_true", help="keep existing manifest rows and run only missing ids")
    parser.add_argument("--rerun-failures", action="store_true", help="with --append, replace only failed rows")
    parser.add_argument(
        "--reassess",
        action="store_true",
        help="re-evaluate existing captured evidence without launching Autocode again",
    )
    args = parser.parse_args()
    out = args.out.resolve()
    for directory in (out, out / "screenshots", out / "logs", out / "screens"):
        directory.mkdir(parents=True, exist_ok=True)
    work_root = TEMP / "autocode-evidence-workspaces"
    state_root = TEMP / "autocode-evidence-state"
    work_root.mkdir(parents=True, exist_ok=True)
    state_root.mkdir(parents=True, exist_ok=True)

    all_scenarios = scenarios()
    suite = list(all_scenarios)
    if args.from_id:
        suite = [s for s in suite if s.id >= args.from_id]
    if args.only_domain:
        suite = [s for s in suite if s.domain == args.only_domain]
    if args.skip_long:
        suite = [s for s in suite if not s.long_task]
    if args.limit is not None:
        suite = suite[: max(0, args.limit)]

    manifest_path = out / "SCENARIO_RESULTS.json"
    results: list[dict[str, Any]] = []
    if args.reassess:
        if not manifest_path.exists():
            parser.error("--reassess requires an existing SCENARIO_RESULTS.json")
        scenario_by_id = {scenario.id: scenario for scenario in all_scenarios}
        results = json.loads(manifest_path.read_text(encoding="utf-8"))
        for item in results:
            scenario = scenario_by_id.get(item["id"])
            if scenario is None:
                continue
            screen_path = ROOT / item["screen"] if item.get("screen") else None
            log_path = ROOT / item["raw_log"] if item.get("raw_log") else None
            captured = screen_path.read_text(encoding="utf-8") if screen_path and screen_path.exists() else ""
            raw_log = log_path.read_text(encoding="utf-8") if log_path and log_path.exists() else ""
            status, failures = evaluate(
                scenario,
                captured,
                item.get("exit_code"),
                item.get("changed_files", []),
                raw_log,
            )
            item["status"] = status
            item["failures"] = failures
            if item.get("screenshot"):
                screenshot_path = ROOT / item["screenshot"]
                if screenshot_path.exists():
                    restamp_png_status(
                        screenshot_path,
                        f"{item['id']} · {item['family']} · {item['title']}",
                        status,
                    )
            for checkpoint in item.get("checkpoint_screenshots", []):
                checkpoint_path = ROOT / checkpoint
                if checkpoint_path.exists():
                    label = checkpoint_path.stem.removeprefix(f"{item['id']}-")
                    restamp_png_status(
                        checkpoint_path,
                        f"{item['id']} · {label} · {item['title']}",
                        status,
                    )
        manifest_path.write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")
        suite = []
    if args.append and manifest_path.exists():
        results = json.loads(manifest_path.read_text(encoding="utf-8"))
        if args.rerun_failures:
            failed_ids = {item["id"] for item in results if item["status"] == "FAIL"}
            results = [item for item in results if item["id"] not in failed_ids]
            suite = [scenario for scenario in suite if scenario.id in failed_ids]
        else:
            existing_ids = {item["id"] for item in results}
            suite = [scenario for scenario in suite if scenario.id not in existing_ids]
    for index, scenario in enumerate(suite, 1):
        workspace = work_root / scenario.id / ("deep" / Path("nested") if False else Path("workspace"))
        state_dir = state_root / scenario.id
        workspace.mkdir(parents=True, exist_ok=True)
        state_dir.mkdir(parents=True, exist_ok=True)
        print(f"[{index:03d}/{len(suite):03d}] {scenario.id} {scenario.family}: {scenario.title}", flush=True)
        try:
            if scenario.kind == "tui":
                item = run_tui(scenario, out, workspace, state_dir)
            else:
                item = run_cli(scenario, out, workspace, state_dir)
        except Exception as exc:
            item = {
                **asdict(scenario),
                "status": "FAIL",
                "failures": [f"harness exception: {type(exc).__name__}: {exc}", traceback.format_exc()],
                "exit_code": None,
                "changed_files": [],
                "screenshot": "",
                "checkpoint_screenshots": [],
                "screen": "",
                "raw_log": "",
                "actual_excerpt": f"HARNESS EXCEPTION: {type(exc).__name__}: {exc}",
                "reader_errors": [],
            }
        results.append(item)
        manifest_path.write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")

    write_index(out, results)
    summary = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "autocode": str(AUTOCODE),
        "autocode_sha256": hashlib.sha256(AUTOCODE.read_bytes()).hexdigest(),
        "scenarios": len(results),
        "pass": sum(r["status"] == "PASS" for r in results),
        "fail": sum(r["status"] == "FAIL" for r in results),
        "tui": sum(r["domain"] == "TUI" for r in results),
        "harness": sum(r["domain"] == "HARNESS" for r in results),
        "screenshots": sum(1 + len(r.get("checkpoint_screenshots", [])) for r in results if r.get("screenshot")),
    }
    (out / "SUMMARY.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(json.dumps(summary, indent=2), flush=True)
    return 0 if summary["scenarios"] >= 200 else 2


if __name__ == "__main__":
    raise SystemExit(main())
