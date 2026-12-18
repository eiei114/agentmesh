import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "assert_no_vault_paths.py"


def run_guard(root: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--root", str(root)],
        capture_output=True,
        text=True,
    )


def git(root: Path, *args: str) -> None:
    subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True)


class AssertNoVaultPathsTest(unittest.TestCase):
    def check_tracked(self, relative: str) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            git(root, "init")
            (root / "README.md").write_text("ok\n", encoding="utf-8")
            target = root / relative
            target.parent.mkdir(parents=True)
            target.write_text("x\n", encoding="utf-8")
            git(root, "add", "-A")
            result = run_guard(root)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn(relative, result.stdout)
            git(root, "rm", "-rqf", relative.split("/")[0])
            result = run_guard(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_vault_path(self) -> None:
        self.check_tracked("4_Project/OSS/x/Issues/a.md")

    def test_root_requests_path(self) -> None:
        self.check_tracked("Requests/a.md")

    def test_nested_requests_allowed(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            git(root, "init")
            nested = root / "docs" / "Requests" / "a.md"
            nested.parent.mkdir(parents=True)
            nested.write_text("x\n", encoding="utf-8")
            git(root, "add", "-A")
            self.assertEqual(run_guard(root).returncode, 0)


if __name__ == "__main__":
    unittest.main()
