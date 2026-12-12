#!/usr/bin/env python3
"""Regression tests for assert_ci_script_lists.py."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT_PATH = Path(__file__).with_name("assert_ci_script_lists.py")
SPEC = importlib.util.spec_from_file_location("assert_ci_script_lists", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = guard
SPEC.loader.exec_module(guard)

WORKFLOW = """\
jobs:
  test:
    steps:
      - name: focused Python regression suite
        run: |
          python -m py_compile scripts/a.py scripts/test_a.py \\
            scripts/b.py scripts/test_b.py
          python -m unittest scripts/test_a.py \\
            scripts/test_b.py
          python scripts/a.py

      - name: other step
        run: python -m unittest scripts/test_other.py
"""
NAMES = ["a.py", "test_a.py", "b.py", "test_b.py"]


class CiScriptListTests(unittest.TestCase):
    def test_consistent_lists_pass(self) -> None:
        self.assertEqual(guard.check(WORKFLOW, NAMES), [])

    def test_ignores_other_steps(self) -> None:
        # scripts/test_other.py appears only in another step, so it still counts as missing.
        problems = guard.check(WORKFLOW, NAMES + ["test_other.py"])
        self.assertTrue(any(p.startswith("scripts/test_other.py") for p in problems))

    def test_missing_test_module_names_the_file(self) -> None:
        problems = guard.check(WORKFLOW, NAMES + ["test_c.py"])
        self.assertIn("scripts/test_c.py: test module missing from the CI python -m unittest list", problems)

    def test_missing_helper_names_the_file(self) -> None:
        problems = guard.check(WORKFLOW, NAMES + ["c.py"])
        self.assertEqual(problems, ["scripts/c.py: helper missing from the CI python -m py_compile list"])

    def test_unittest_entry_removed_is_reported(self) -> None:
        workflow = WORKFLOW.replace("python -m unittest scripts/test_a.py \\\n            scripts/test_b.py", "python -m unittest scripts/test_a.py")
        problems = guard.check(workflow, NAMES)
        self.assertIn("scripts/test_b.py: test module missing from the CI python -m unittest list", problems)

    def test_compile_and_unittest_mismatch(self) -> None:
        # test_c is unittested but not compiled, and test_d compiled but not unittested,
        # even though neither exists on disk.
        workflow = WORKFLOW.replace("scripts/test_b.py", "scripts/test_b.py scripts/test_d.py", 1).replace(
            "python scripts/a.py", "python -m unittest scripts/test_c.py\n          python scripts/a.py"
        )
        problems = guard.check(workflow, NAMES)
        self.assertIn("scripts/test_d.py: compiled test module is not in the CI python -m unittest list", problems)
        self.assertIn("scripts/test_c.py: unittest module is not in the CI python -m py_compile list", problems)

    def test_missing_step_is_an_error(self) -> None:
        with self.assertRaises(ValueError):
            guard.check("jobs: {}\n", NAMES)

    def test_main_reports_exit_codes(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / ".github/workflows").mkdir(parents=True)
            (root / "scripts").mkdir()
            (root / ".github/workflows/ci.yml").write_text(WORKFLOW, encoding="utf-8")
            for name in NAMES:
                (root / "scripts" / name).write_text("", encoding="utf-8")
            self.assertEqual(guard.main([str(root)]), 0)
            (root / "scripts/test_new.py").write_text("", encoding="utf-8")
            self.assertEqual(guard.main([str(root)]), 1)

    def test_real_workflow_is_consistent(self) -> None:
        root = Path(__file__).resolve().parent.parent
        self.assertEqual(guard.main([str(root)]), 0)


if __name__ == "__main__":
    unittest.main()
