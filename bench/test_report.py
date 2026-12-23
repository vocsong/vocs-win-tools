import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path
from unittest.mock import patch

import report


class BenchReport(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "docs").mkdir()
        self.data = self.root / "raw.txt"

    def rows(self, *lines):
        self.data.write_text("\n".join(lines), encoding="utf-8")
        return report.read(self.data)

    def chart(self, rows):
        with patch.object(report, "ROOT", self.root):
            report.chart(rows, "dark")
        return " ".join(ET.parse(self.root / "docs/performance-dark.svg").getroot().itertext())

    def test_powershell_units_and_subset(self):
        rows = self.rows(
            "BENCH|Open the task manager|start|20/10/30|1|Task Manager|30/20/40|1",
            "BENCH|Memory of the task manager|memory|50|1|Task Manager|125|1",
            "BENCH|Processor time of the task manager, of one core|percent|0|1|Task Manager|2|1",
            "BENCH|Find files by part of their name, from an index|index|4|15|Windows Search|100|9",
        )
        table = report.table(rows)
        for value in ["20 ms", "50 MB", "0.0%", "4.0 ms", "1.5× faster", "2.5× less"]:
            self.assertIn(value, table)
        self.assertNotIn("25.0×", table)
        self.assertIn("No comparable Explorer timings", self.chart(rows))

    def test_open_folder_is_timed_and_plotted(self):
        rows = self.rows("BENCH|Open a folder in a new window|start|343|1|Explorer|635|1")
        self.assertIn("343 ms", report.table(rows))
        self.assertIn("Open a folder", self.chart(rows))

    def test_archive_is_accurately_labeled(self):
        rows = report.read(report.ROOT / "bench/results/2026-12-23.txt")
        self.assertIn(report.TREE, self.chart(rows))
        self.assertNotIn("26.5×", report.table(rows))

    def test_invalid_inputs_fail_with_context(self):
        for value in ("seconds|1", "ms|nan", "MB|80/20/50"):
            with self.assertRaisesRegex(ValueError, "line 1"):
                self.rows(f"BENCH|Test|{value}|1|Other|1|1")
