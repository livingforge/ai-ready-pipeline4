"""Compare import and status of two arp4 binaries on large generated tables.

Generates workbooks and a Word document of growing size, imports each into a
fresh project with both binaries in alternating order, reads the proposal's
status (which infers the structure again), checks that both binaries wrote the
same .arp tree, and records wall time, CPU time and peak working set of every
process. Windows only (peak memory comes from the process handle). Needs
openpyxl.

    python -X utf8 build/benchmark_structure_inference.py --before old.exe --after new.exe --work <new folder> --out result.json
"""

import argparse
import ctypes
import ctypes.wintypes as wt
import filecmp
import hashlib
import json
import shutil
import statistics
import subprocess
import sys
import time
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

import openpyxl
from openpyxl.styles import Border, Font, PatternFill, Side

THIN = Side(style="thin")
BORDER = Border(left=THIN, right=THIN, top=THIN, bottom=THIN)
BOLD = Font(bold=True)
FILL = PatternFill("solid", fgColor="CCE5FF")


def plain_table(path, rows):
    """Ten bordered columns under an unformatted heading row."""
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "定義1"
    ws.cell(1, 1, "テーブル定義書 1")
    for c in range(10):
        ws.cell(3, c + 1, f"項目{c + 1}").border = BORDER
    for r in range(rows):
        for c in range(10):
            v = (r * 7 + c) if c % 3 == 0 else f"値{r}-{c} 在庫引当のタイムアウト"
            ws.cell(4 + r, c + 1, v).border = BORDER
    wb.save(path)


def design_table(path, rows, repeat=0, group=50):
    """A filled bold header, a subsystem merged down over every `group`
    records, numbered IDs, and the header written again every `repeat` records."""
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "テーブル一覧"
    heads = ["サブシステム", "No", "テーブルID", "テーブル名", "種別", "説明", "備考"]
    ws.cell(1, 1, "テーブル一覧").font = BOLD

    def header(r):
        for c, h in enumerate(heads):
            cell = ws.cell(r, c + 1, h)
            cell.font, cell.fill, cell.border = BOLD, FILL, BORDER

    r = 3
    header(r)
    r += 1
    n = 0
    while n < rows:
        if repeat and n and n % repeat == 0:
            header(r)
            r += 1
        start = r
        for k in range(min(group, rows - n)):
            vals = [f"サブシステム{n // group + 1}" if k == 0 else None, n + 1, f"TBL-{n + 1:05d}",
                    f"在庫引当テーブル{n + 1}", ["マスタ", "トラン", "履歴"][n % 3],
                    f"受注{n}件の在庫引当とタイムアウトを管理する", "" if n % 7 else "要確認"]
            for c, v in enumerate(vals):
                ws.cell(r, c + 1, v).border = BORDER
            r += 1
            n += 1
            if repeat and n % repeat == 0:
                break
        if r - 1 > start:
            ws.merge_cells(start_row=start, start_column=1, end_row=r - 1, end_column=1)
    wb.save(path)


def many_tables(path, tables):
    """Small captioned tables of four records stacked down one sheet."""
    wb = openpyxl.Workbook()
    ws = wb.active
    gray = PatternFill("solid", fgColor="DDDDDD")
    r = 1
    for t in range(tables):
        ws.cell(r, 1, f"{t + 1}. 画面項目定義 SCR-{t:04d}").font = BOLD
        r += 2
        for c, h in enumerate(["No", "項目名", "型", "桁数", "備考"]):
            cell = ws.cell(r, c + 1, h)
            cell.font, cell.fill, cell.border = BOLD, gray, BORDER
        for k in range(4):
            for c, v in enumerate([k + 1, f"項目{t}-{k}", "文字列", 10 + k, ""]):
                ws.cell(r + 1 + k, c + 1, v).border = BORDER
        r += 7
    wb.save(path)


def word(path, paragraphs):
    """Paragraphs under a heading every 20, then a ruled five-column table
    with a quarter as many rows."""
    w = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
    body = []
    for i in range(paragraphs):
        if i % 20 == 0:
            body.append(f'<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>{i // 20 + 1}. 見出し</w:t></w:r></w:p>')
        body.append(f'<w:p><w:r><w:t>{escape(f"段落{i} システムは在庫引当のタイムアウトを30秒とする。")}</w:t></w:r></w:p>')
    cell = lambda t: f"<w:tc><w:p><w:r><w:t>{escape(t)}</w:t></w:r></w:p></w:tc>"
    rows = ["<w:tr>" + "".join(cell(f"列{c}") for c in range(5)) + "</w:tr>"]
    rows += ["<w:tr>" + "".join(cell(f"値{r}-{c}") for c in range(5)) + "</w:tr>" for r in range(paragraphs // 4)]
    body.append('<w:tbl><w:tblPr><w:tblBorders><w:top w:val="single"/><w:bottom w:val="single"/>'
                '<w:insideH w:val="single"/><w:insideV w:val="single"/></w:tblBorders></w:tblPr>'
                + "".join(rows) + "</w:tbl>")
    document = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {w}><w:body>{"".join(body)}<w:sectPr/></w:body></w:document>'
    types = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
             '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
             '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
             '<Default Extension="xml" ContentType="application/xml"/>'
             '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
             '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            '</Relationships>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", types)
        z.writestr("_rels/.rels", rels)
        z.writestr("word/document.xml", document)


INPUTS = {
    "plain-4000.xlsx": lambda p: plain_table(p, 4000),
    "plain-16000.xlsx": lambda p: plain_table(p, 16000),
    "design-4000.xlsx": lambda p: design_table(p, 4000),
    "design-16000.xlsx": lambda p: design_table(p, 16000),
    "repeated-4000.xlsx": lambda p: design_table(p, 4000, repeat=40),
    "repeated-16000.xlsx": lambda p: design_table(p, 16000, repeat=40),
    "tables-1000.xlsx": lambda p: many_tables(p, 1000),
    "tables-4000.xlsx": lambda p: many_tables(p, 4000),
    "word-8000.docx": lambda p: word(p, 8000),
    "word-32000.docx": lambda p: word(p, 32000),
}


class Counters(ctypes.Structure):
    _fields_ = [("cb", wt.DWORD), ("PageFaultCount", wt.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage",
            "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage")
    ]


def run(cmd):
    start = time.perf_counter()
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    out, err = p.communicate()
    wall = time.perf_counter() - start
    handle = wt.HANDLE(int(p._handle))
    counters = Counters()
    counters.cb = ctypes.sizeof(Counters)
    ctypes.WinDLL("psapi").GetProcessMemoryInfo(handle, ctypes.byref(counters), counters.cb)
    times = [wt.FILETIME() for _ in range(4)]
    ctypes.WinDLL("kernel32").GetProcessTimes(handle, *map(ctypes.byref, times))
    seconds = lambda f: ((f.dwHighDateTime << 32) | f.dwLowDateTime) / 1e7
    if p.returncode:
        raise SystemExit(f"{cmd} failed: {err.decode('utf-8', 'replace')[-500:]}")
    return {"wall_s": wall, "cpu_s": seconds(times[2]) + seconds(times[3]),
            "peak_mb": counters.PeakWorkingSetSize / 2**20, "stdout": out}


def same_tree(a, b):
    cmp = filecmp.dircmp(a, b)
    if cmp.left_only or cmp.right_only or cmp.funny_files:
        return False
    if any((a / n).read_bytes() != (b / n).read_bytes() for n in cmp.common_files):
        return False
    return all(same_tree(a / d, b / d) for d in cmp.common_dirs)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--before", required=True)
    parser.add_argument("--after", required=True)
    parser.add_argument("--work", type=Path, required=True, help="new folder for inputs and projects")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--once", default="repeated-16000.xlsx",
                        help="comma-separated inputs measured in one run only")
    parser.add_argument("--inputs", default=",".join(INPUTS))
    parser.add_argument("--formats-differ", action="store_true",
                        help="skip the check that both binaries wrote the same records, when they write different formats")
    args = parser.parse_args()
    args.work.mkdir(parents=True)
    binaries = {"before": str(Path(args.before).resolve()), "after": str(Path(args.after).resolve())}
    once = set(filter(None, args.once.split(",")))
    record = {"binaries": {k: hashlib.sha256(Path(v).read_bytes()).hexdigest() for k, v in binaries.items()},
              "inputs": {}, "runs": []}
    for name in args.inputs.split(","):
        source = args.work / "inputs" / name
        source.parent.mkdir(exist_ok=True)
        INPUTS[name](source)
        record["inputs"][name] = {"bytes": source.stat().st_size,
                                  "sha256": hashlib.sha256(source.read_bytes()).hexdigest()}
        for k in range(1 if name in once else args.runs):
            order = ["before", "after"] if k % 2 == 0 else ["after", "before"]
            roots = {}
            for label in order:
                exe = binaries[label]
                root = args.work / f"{label}-{k}" / Path(name).stem
                (root / "docs").mkdir(parents=True)
                run([exe, "documents", "init", "--root", str(root)])
                shutil.copy(source, root / "docs" / name)
                for step, cmd in (("import", ["documents", "import", f"docs/{name}"]),
                                  ("status", ["documents", "status", name, "--proposal"])):
                    result = run([exe, *cmd, "--root", str(root)])
                    result.pop("stdout")
                    record["runs"].append({"input": name, "run": k, "binary": label, "step": step, **result})
                    print(f"{name:20}{k} {label:7}{step:7}{result['wall_s']:8.2f}s {result['peak_mb']:8.1f}MB", flush=True)
                roots[label] = root / ".arp"
                for record_file in ("extraction.json", "layout.yml"):
                    found = next((root / ".arp").glob(f"changes/**/{record_file}"), None)
                    record["runs"][-1][record_file] = found.stat().st_size if found else None
            if not args.formats_differ and not same_tree(roots["before"], roots["after"]):
                raise SystemExit(f"{name}: the binaries wrote different records")
    summary = {}
    for r in record["runs"]:
        summary.setdefault((r["input"], r["step"], r["binary"]), []).append(r)
    record["median"] = [
        {"input": i, "step": s, "binary": b, "runs": len(v),
         "wall_s": statistics.median(x["wall_s"] for x in v),
         "cpu_s": statistics.median(x["cpu_s"] for x in v),
         "peak_mb": statistics.median(x["peak_mb"] for x in v)}
        for (i, s, b), v in summary.items()
    ]
    args.out.write_text(json.dumps(record, ensure_ascii=False, indent=1), encoding="utf-8")


if __name__ == "__main__":
    if sys.platform != "win32":
        raise SystemExit("Windows only")
    main()
