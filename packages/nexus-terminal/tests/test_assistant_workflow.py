import importlib.util
from pathlib import Path
import tempfile
import json
import sqlite3
import unittest

spec = importlib.util.spec_from_file_location(
    "assistant_workflow", Path(__file__).resolve().parents[1] / "scripts/assistant_workflow.py"
)
workflow = importlib.util.module_from_spec(spec)
spec.loader.exec_module(workflow)


class WorkflowTaskTests(unittest.TestCase):
    def setUp(self):
        self.parent = tempfile.TemporaryDirectory()
        self.addCleanup(self.parent.cleanup)
        self.task = workflow.prepare(self.parent.name)
        self.project = Path(self.task["project"])

    def test_negative_baseline_is_not_a_ui_pass(self):
        result = workflow.verify(self.task["task"])
        self.assertEqual(self.task["baseline"]["exit_code"], 1)
        self.assertFalse(result["fixture_repaired"])
        self.assertFalse(result["integrated_ui_verified"])

    def test_correct_repair_passes_fixture_but_not_unobserved_ui(self):
        path = self.project / "calculator.py"
        path.write_text(path.read_text().replace("left - right", "left + right"))
        result = workflow.verify(self.task["task"])
        self.assertTrue(result["fixture_repaired"])
        self.assertTrue(result["protected_files_unchanged"])
        self.assertEqual(result["checks"]["tests_run"], 3)
        self.assertFalse(result["integrated_ui_verified"])

    def test_tampered_tests_are_not_executed(self):
        marker = self.project / "must-not-exist"
        (self.project / "test_calculator.py").write_text(
            f"from pathlib import Path\nPath({str(marker)!r}).touch()\n"
        )
        result = workflow.verify(self.task["task"])
        self.assertFalse(result["protected_files_unchanged"])
        self.assertIsNone(result["checks"])
        self.assertFalse(marker.exists())

    def test_non_fixture_code_is_not_executed(self):
        (self.project / "calculator.py").write_text("import os\nos.system('false')\n")
        result = workflow.verify(self.task["task"])
        self.assertFalse(result["safe_fixture_code"])
        self.assertIsNone(result["checks"])

    def saved_conversation(self, reported_marker):
        path = self.project / "calculator.py"
        path.write_text(path.read_text().replace("left - right", "left + right"))
        database = Path(self.task["task"]) / "profile/data/com.nexus.terminal/localstorage/tauri_localhost_0.localstorage"
        database.parent.mkdir(parents=True)
        expected = f"NEXUS_WORKFLOW_{self.task['id']}_PASS"
        blocks = [
            {"role": "user", "content": self.task["assistant_editor_input"].lstrip("*")},
            {"role": "assistant", "content": f"Tool: read_file\nTool: edit_file\nTool: run_cmd\n{expected}"},
            {"role": "user", "content": self.task["follow_up_editor_input"].lstrip("*")},
            {"role": "assistant", "content": (
                f"Changed left - right to left + right. Ran {workflow.CHECK_COMMAND}. "
                f"All 3 tests passed. {reported_marker}"
            )},
        ]
        with sqlite3.connect(database) as connection:
            connection.execute("CREATE TABLE ItemTable (key TEXT, value BLOB)")
            connection.execute("INSERT INTO ItemTable VALUES (?,?)",
                               ("nexusai_session_fixture", json.dumps(blocks).encode("utf-16-le")))

    def test_inaccurate_follow_up_fails_even_when_code_is_fixed(self):
        self.saved_conversation("NEXUS_WORKFLOW_invented_PASS")
        result = workflow.verify(self.task["task"], require_conversation=True)
        self.assertTrue(result["fixture_repaired"])
        self.assertFalse(result["conversation_checks"]["checks"]["no_invented_markers"])
        self.assertFalse(result["verification_passed"])

    def test_factual_saved_follow_up_passes_only_its_declared_scope(self):
        self.saved_conversation(f"NEXUS_WORKFLOW_{self.task['id']}_PASS")
        result = workflow.verify(self.task["task"], require_conversation=True)
        self.assertTrue(result["verification_passed"])
        self.assertFalse(result["integrated_ui_verified"])
