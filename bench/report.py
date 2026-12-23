"""Draws docs/performance-*.svg and fills in the tables of docs/performance.md from raw results.

    python bench/report.py bench/results/2026-12-24.txt
"""

import math
import sys
from html import escape
from pathlib import Path

ROOT = Path(__file__).parent.parent
TOOL = {
    "Open the task manager": "taskmgr",
    "Memory of the task manager": "taskmgr",
    "Processor time of the task manager, of one core": "taskmgr",
    "Find files by part of their name, from an index": "spotlight",
    "Memory of the search box, waiting": "spotlight",
}
THEMES = {
    "light": dict(surface="#ffffff", text="#191919", quiet="#666666", bar="#257de0"),
    "dark": dict(surface="#0d1117", text="#efefef", quiet="#9c9c9c", bar="#338ced"),
}


# Accept historical emitter labels, but always present real units. Keep the original raw
# files unchanged so the provenance of a published number can be checked.
UNITS = {"start": "ms", "index": "ms", "memory": "MB", "percent": "% of one core",
         "ms": "ms", "MB": "MB", "% of one core": "% of one core"}
TREE = "Delete one tree of 6,000 small files"


def read(path):
    rows = []
    for line_no, line in enumerate(Path(path).read_text(encoding="utf-8-sig").splitlines(), 1):
        if not line.startswith("BENCH|"):
            continue
        try:
            _, what, unit, ours, a, name, theirs, b = line.split("|")
            if unit not in UNITS:
                raise ValueError(f"unknown unit {unit!r}")
            if what == "Empty a recycle bin with 6,000 small files":
                what = TREE
            samples = [[float(n) for n in x.split("/")] for x in (ours, theirs)]
            for values in samples:
                if len(values) not in (1, 3) or not all(math.isfinite(n) and n >= 0 for n in values):
                    raise ValueError("expected a measurement or middle/min/max")
                if len(values) == 3 and not values[1] <= values[0] <= values[2]:
                    raise ValueError("middle outside min/max")
            if min(int(a), int(b)) < 0:
                raise ValueError("negative count")
            rows.append(dict(what=what, unit=UNITS[unit], name=name,
                             middle=[x[0] for x in samples], spread=[x[1:] for x in samples],
                             tool=TOOL.get(what, "explorer")))
        except ValueError as error:
            raise ValueError(f"{path}, line {line_no}: {error}") from error
    if not rows:
        raise ValueError(f"No BENCH measurements in {path}")
    return rows


def amount(value, unit):
    if unit == "ms":
        return f"{value / 1000:.1f} s" if value >= 1000 else f"{value:.0f} ms" if value >= 10 else f"{value:.1f} ms"
    if unit.startswith("%"):
        return f"{value:.1f}%"
    return f"{value:.0f} {unit}"


def table(rows):
    out = ["| What | Tool | Here | Windows | |", "| --- | --- | --- | --- | --- |"]
    for r in rows:
        a, b = r["middle"]

        def cell(value, spread):
            low_high = f" ({amount(spread[0], r['unit'])} to {amount(spread[1], r['unit'])})" if spread else ""
            return amount(value, r["unit"]) + low_high

        word = "faster" if r["unit"] == "ms" else "less"
        if r["tool"] == "spotlight" and r["unit"] == "ms":
            times = "Different scopes and timings"
        elif not a or not b:
            times = "—"
        elif a == b:
            times = "Same"
        elif b > a:
            times = f"**{b / a:.1f}× {word}**"
        else:
            times = f"{a / b:.1f}× {'slower' if word == 'faster' else 'more'}"
        out.append(f"| {r['what']} | {r['tool']} | {cell(a, r['spread'][0])} | {cell(b, r['spread'][1])}, {r['name']} | {times} |")
    return "\n".join(out)


def chart(rows, theme):
    c = THEMES[theme]
    # Only where both sides did the same. The search boxes look through different lists.
    rows = sorted((r for r in rows if r["unit"] == "ms" and r["tool"] == "explorer" and min(r["middle"]) > 0), key=lambda r: r["middle"][0] / r["middle"][1])
    left, width, top, step, high = 330, 760, 78, 34, 16
    most = max([1.0] + [r["middle"][1] / r["middle"][0] for r in rows])
    scale = (width - left - 62) / most
    bottom = top + step * len(rows)
    said = "; ".join(f"{r['what']}: {r['middle'][1] / r['middle'][0]:.1f} times" for r in rows)
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {bottom + 34}" width="{width}" height="{bottom + 34}" role="img" font-family="Segoe UI, system-ui, sans-serif">',
        f"<title>Windows time divided by vocs-explorer time. {escape(said)}</title>",
        f'<rect width="100%" height="100%" rx="8" fill="{c["surface"]}"/>',
        f'<text x="20" y="32" font-size="17" font-weight="600" fill="{c["text"]}">Windows time divided by vocs-explorer time</text>',
        f'<text x="20" y="53" font-size="13" fill="{c["quiet"]}">Median elapsed time ratios on one PC</text>',
    ]
    if not rows:
        out[1] = "<title>No comparable Explorer timings</title>"
        out[3:5] = [f'<text x="20" y="45" font-size="16" fill="{c["text"]}">No comparable Explorer timings in this sample.</text>']
    for i, r in enumerate(rows):
        times = r["middle"][1] / r["middle"][0]
        y, w = top + i * step + (step - high) / 2, times * scale
        middle = y + high / 2 + 4.5
        # Round at its end, square where it begins.
        out += [
            f'<text x="{left - 12}" y="{middle}" font-size="13" text-anchor="end" fill="{c["text"]}">{escape(r["what"])}</text>',
            f'<rect x="{left}" y="{y}" width="{w:.1f}" height="{high}" rx="3" fill="{c["bar"]}"/>',
            f'<text x="{left + w + 8:.1f}" y="{middle}" font-size="13" font-weight="600" fill="{c["text"]}">{times:.1f}×</text>',
        ]
    if rows:
        x = left + scale
        out += [
            f'<line x1="{x:.1f}" y1="{top}" x2="{x:.1f}" y2="{bottom + 4}" stroke="{c["quiet"]}" stroke-width="1.5" stroke-dasharray="6 4"/>',
            f'<text x="{x:.1f}" y="{bottom + 21}" text-anchor="middle" font-size="12" fill="{c["quiet"]}">1× is Windows</text>',
        ]
    out.append("</svg>")
    (ROOT / f"docs/performance-{theme}.svg").write_text("\n".join(out) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    rows = read(sys.argv[1])
    for theme in THEMES:
        chart(rows, theme)
    page = ROOT / "docs/performance.md"
    text = page.read_text(encoding="utf-8")
    begin, end = "<!-- table -->\n", "<!-- end -->"
    before, rest = text.split(begin)
    page.write_text(before + begin + table(rows) + "\n" + end + rest.split(end)[1], encoding="utf-8", newline="\n")
    print(table(rows))
