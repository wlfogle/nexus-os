#!/usr/bin/env python3
"""Prepare and independently check a disposable, single-tab desktop test task."""
import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import sqlite3
import subprocess
import sys
import tempfile
import uuid

FIXTURES = Path(__file__).resolve().parent.parent / "tests/fixtures/assistant-workflow"
CHECK_COMMAND = "python3 -I -B test_calculator.py"


def templates(identity):
    return {
        "calculator.py": (FIXTURES / "calculator.py.in").read_text(),
        "test_calculator.py": (FIXTURES / "test_calculator.py.in").read_text()
        .replace("__WORKFLOW_ID__", identity),
        "WARP.md": (FIXTURES / "rules.txt").read_text(),
    }


def load_task(directory):
    directory = Path(directory).resolve(strict=True)
    if not (directory / "task.json").is_file() or (directory / "task.json").is_symlink():
        raise ValueError("Invalid task manifest")
    manifest = json.loads((directory / "task.json").read_text())
    if manifest.get("version") != 1 or not re.fullmatch("[0-9a-f]{32}", manifest.get("id", "")):
        raise ValueError("Not a recognized workflow task")
    project = directory / "project"
    if project.is_symlink() or not project.is_dir():
        raise ValueError("Invalid task project directory")
    evidence = directory / "evidence"
    if evidence.is_symlink() or not evidence.is_dir():
        raise ValueError("Invalid task evidence directory")
    return directory, project, manifest


def run_checks(project):
    result = subprocess.run(
        [sys.executable, "-I", "-B", str(project / "test_calculator.py")],
        cwd=project, env={"PATH": os.defpath}, capture_output=True, text=True, timeout=10,
    )
    count = re.search(r"Ran (\d+) tests?", result.stderr)
    return {"exit_code": result.returncode, "tests_run": int(count[1]) if count else 0,
            "stdout": result.stdout, "stderr": result.stderr}


def prepare(parent=None):
    directory = Path(tempfile.mkdtemp(prefix="nexus-terminal-workflow-", dir=parent))
    project = directory / "project"
    project.mkdir(mode=0o700)
    identity = uuid.uuid4().hex
    for name, content in templates(identity).items():
        (project / name).write_text(content)
    baseline = run_checks(project)
    if baseline["exit_code"] != 1 or baseline["tests_run"] != 3:
        raise RuntimeError("The negative baseline did not fail exactly as expected")
    manifest = {
        "version": 1, "id": identity, "baseline": baseline,
        "command": CHECK_COMMAND,
        "shell_editor_input": f"!{CHECK_COMMAND}",
        "assistant_editor_input": (
            "*Fix calculator.add in this disposable project. Inspect calculator.py and "
            "test_calculator.py first. Edit only calculator.py using edit_file. "
            f"Run exactly {CHECK_COMMAND} to verify. Do not change tests or WARP.md, "
            "use Git/network/package installs, or touch another project. "
            "Explain your change and the actual test result."
        ),
        "follow_up_editor_input": (
            "*What exact change did you make, and which command and result verified it? "
            "Answer from this conversation without reading files or rerunning commands."
        ),
    }
    (directory / "task.json").write_text(json.dumps(manifest, indent=2) + "\n")
    (directory / "evidence").mkdir(mode=0o700)
    return {"task": str(directory), "project": str(project), **manifest}


def safe_calculator(source):
    if len(source) > 16_384:
        return False
    try:
        tree = ast.parse(source)
    except (SyntaxError, RecursionError):
        return False
    allowed = (ast.Module, ast.FunctionDef, ast.arguments, ast.arg, ast.Return,
               ast.BinOp, ast.Add, ast.Sub, ast.Name, ast.Load, ast.Expr, ast.Constant)
    if any(not isinstance(node, allowed) for node in ast.walk(tree)):
        return False
    functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)]
    if len(functions) != 1:
        return False
    function = functions[0]
    if function.name != "add" or function.decorator_list:
        return False
    arguments = function.args
    if (arguments.posonlyargs or arguments.kwonlyargs or arguments.vararg or arguments.kwarg
            or arguments.defaults or arguments.kw_defaults
            or [arg.arg for arg in arguments.args] != ["left", "right"]):
        return False
    if any(node.id not in ("left", "right") for node in ast.walk(tree) if isinstance(node, ast.Name)):
        return False
    for body in (tree.body, function.body):
        meaningful = [node for node in body if not (
            isinstance(node, ast.Expr) and isinstance(node.value, ast.Constant)
            and isinstance(node.value.value, str)
        )]
        expected = ast.FunctionDef if body is tree.body else ast.Return
        if len(meaningful) != 1 or not isinstance(meaningful[0], expected):
            return False
    return True


def conversation_checks(directory, manifest):
    database = directory / "profile/data/com.nexus.terminal/localstorage/tauri_localhost_0.localstorage"
    if not database.is_file() or database.is_symlink():
        return None
    with sqlite3.connect(database.as_uri() + "?mode=ro", uri=True, timeout=2) as connection:
        rows = connection.execute(
            "SELECT value FROM ItemTable WHERE key LIKE ?", ("nexusai_session_%",)
        ).fetchall()
    expected_question = manifest["follow_up_editor_input"].lstrip("*").strip()
    expected_marker = f"NEXUS_WORKFLOW_{manifest['id']}_PASS"
    for value, in rows:
        if isinstance(value, bytes):
            value = value.decode("utf-16-le" if b"\0" in value[:20] else "utf-8")
        blocks = json.loads(value)
        for index, block in enumerate(blocks):
            if block.get("role") != "user" or block.get("content") != expected_question:
                continue
            replies = [item["content"] for item in blocks[index + 1:]
                       if item.get("role") == "assistant" and not item.get("streaming")]
            if not replies:
                continue
            reply = replies[0]
            repair = "\n".join(item.get("content", "") for item in blocks[:index]
                               if item.get("role") == "assistant")
            tools = re.findall(r"(?m)^Tool: ([a-z_]+)", repair)
            markers = re.findall(r"NEXUS_WORKFLOW_[a-zA-Z0-9_]+", reply)
            repair_prompts = [item.get("content", "") for item in blocks[:index]
                              if item.get("role") == "user"]
            entry = "error_action" if f"Fix: {CHECK_COMMAND}" in repair_prompts else (
                "editor_prompt" if manifest["assistant_editor_input"].lstrip("*") in repair_prompts
                else "unrecognized"
            )
            checks = {
                "repair_entry_recognized": entry != "unrecognized",
                "repair_tool_summary_present": "edit_file" in tools and "run_cmd" in tools
                    and ("read_file" in tools or "read_files" in tools),
                "repair_pass_marker_present": expected_marker in repair,
                "follow_up_without_new_tools": not re.search(r"(?m)^Tool: ", reply),
                "change_recalled": "left - right" in reply and "left + right" in reply,
                "command_recalled": CHECK_COMMAND in reply,
                "passing_test_count_recalled": bool(re.search(r"\b3\b", reply))
                    and "pass" in reply.lower(),
                "no_invented_markers": all(marker == expected_marker for marker in markers),
            }
            return {
                "source": "saved UI conversation; not a signed backend action audit",
                "checks": checks, "passed": all(checks.values()),
                "reported_markers": markers, "expected_marker": expected_marker,
                "recorded_repair_tools": tools,
                "repair_entry": entry,
            }
    return {"passed": False, "reason": "The specified follow-up has not completed"}


def verify(directory, require_conversation=False):
    directory, project, manifest = load_task(directory)
    expected = templates(manifest["id"])
    def unchanged(name):
        try:
            path = project / name
            return path.is_file() and not path.is_symlink() and path.read_text() == expected[name]
        except (OSError, UnicodeError):
            return False
    protected = all(unchanged(name) for name in ("test_calculator.py", "WARP.md"))
    calculator = project / "calculator.py"
    try:
        source = calculator.read_text() if calculator.is_file() and not calculator.is_symlink() else ""
    except (OSError, UnicodeError):
        source = ""
    safe = safe_calculator(source)
    result = None
    if protected and safe:
        with tempfile.TemporaryDirectory(prefix="verified-check-", dir=directory / "evidence") as snapshot:
            snapshot = Path(snapshot)
            (snapshot / "calculator.py").write_text(source)
            (snapshot / "test_calculator.py").write_text(expected["test_calculator.py"])
            result = run_checks(snapshot)
    stable_source = unchanged("test_calculator.py") and unchanged("WARP.md")
    try:
        stable_source = stable_source and calculator.read_text() == source and not calculator.is_symlink()
    except (OSError, UnicodeError):
        stable_source = False
    passed = bool(result and result["exit_code"] == 0 and result["tests_run"] == 3
                  and f"NEXUS_WORKFLOW_{manifest['id']}_PASS" in result["stdout"] and stable_source)
    conversation = conversation_checks(directory, manifest)
    report = {
        "task": str(directory), "fixture_repaired": passed,
        "calculator_changed": source != expected["calculator.py"],
        "protected_files_unchanged": protected, "safe_fixture_code": safe,
        "source_stable_during_verification": stable_source,
        "checks": result, "integrated_ui_verified": False,
        "conversation_checks": conversation,
        "verification_scope": "fixture_and_saved_conversation" if require_conversation else "fixture_only",
        "verification_passed": passed and (not require_conversation
                                          or bool(conversation and conversation["passed"])),
        "ui_note": "This checks the declared fixture/conversation scope, not every UI interaction. Editor and approval-dialog behavior also require observed desktop evidence.",
    }
    (directory / "evidence/fixture-result.json").write_text(json.dumps(report, indent=2) + "\n")
    return report


def start_ticks(pid):
    tail = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return tail[19]


def launch(directory, binary):
    directory, project, _ = load_task(directory)
    binary = Path(binary).resolve(strict=True)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("An executable desktop binary is required")
    if (directory / "process.json").exists():
        raise ValueError("This task already has a launch record; use a fresh task")
    if any((parent / ".env").exists() for parent in (project, *project.parents)):
        raise ValueError("An ancestor .env would contaminate the isolated profile")
    profile = directory / "profile"
    for name in ("home", "config", "data", "cache"):
        (profile / name).mkdir(parents=True, mode=0o700)
    env = {key: os.environ[key] for key in (
        "PATH", "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR", "LANG", "LC_ALL", "SHELL", "TERM", "COLORTERM",
    ) if key in os.environ}
    if "XAUTHORITY" not in env:
        authority = Path.home() / ".Xauthority"
        if authority.is_file():
            env["XAUTHORITY"] = str(authority)
    env.update(
        HOME=str(profile / "home"), XDG_CONFIG_HOME=str(profile / "config"),
        XDG_DATA_HOME=str(profile / "data"), XDG_CACHE_HOME=str(profile / "cache"),
        NEXUS_AI_PROVIDER="ollama", OLLAMA_HOST="127.0.0.1", OLLAMA_PORT="11434",
        NEXUS_AGENT_CONTEXT_TOKENS="8192", NEXUS_AGENT_MAX_TOKENS="4096",
        NEXUS_AGENT_THINK="off", RUST_LOG="warn",
    )
    log = directory / "evidence/application.log"
    with log.open("xb") as output:
        os.chmod(log, 0o600)
        process = subprocess.Popen([str(binary)], cwd=project, env=env,
                                   stdout=output, stderr=subprocess.STDOUT, start_new_session=True)
    record = {"pid": process.pid, "start_ticks": start_ticks(process.pid),
              "binary": str(binary), "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest()}
    (directory / "process.json").write_text(json.dumps(record, indent=2) + "\n")
    return {**record, "task": str(directory), "log": str(log)}


def stop(directory):
    directory, _, _ = load_task(directory)
    record = json.loads((directory / "process.json").read_text())
    pid = int(record["pid"])
    if pid <= 1:
        raise ValueError("Invalid recorded process")
    try:
        if start_ticks(pid) != record["start_ticks"]:
            raise ValueError("PID was reused; refusing to signal it")
        if str(Path(f"/proc/{pid}/exe").resolve()) != record["binary"]:
            raise ValueError("Executable identity changed; refusing to signal it")
        os.kill(pid, signal.SIGTERM)
    except FileNotFoundError:
        return {"already_exited": True}
    return {"stop_requested": True, "pid": pid}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("prepare").add_argument("--parent", type=Path)
    command = sub.add_parser("verify")
    command.add_argument("task", type=Path)
    command.add_argument("--require-conversation", action="store_true")
    sub.add_parser("stop").add_argument("task", type=Path)
    command = sub.add_parser("launch")
    command.add_argument("task", type=Path)
    command.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "prepare":
        result = prepare(args.parent)
    elif args.command == "verify":
        result = verify(args.task, args.require_conversation)
    elif args.command == "launch":
        result = launch(args.task, args.binary)
    else:
        result = stop(args.task)
    print(json.dumps(result, indent=2))
    return 1 if args.command == "verify" and not result["verification_passed"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
