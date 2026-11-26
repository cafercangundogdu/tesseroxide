#!/usr/bin/env python3
"""Language report from scripts/langqa.sh results.

Usage: langreport.py <qa_dir>
Input:  <qa>/langres/<kind>/<lang>.{rs,t13,t7}.tsv (+ .t13.err / .t7.err), <qa>/langimg/<lang>/NN.gt, meta.txt
Output: <qa>/lang_report.md (table + mismatch examples), <qa>/lang_summary.tsv; a short summary to stdout.

Comparison: tesseroxide PSM 13 (tight_crop=false) text ↔ Tesseract `--psm 13`, tesseroxide default (PSM 7 crop)
↔ Tesseract `--psm 7`. Texts are compared with trailing spaces stripped; a tesseroxide `ImageTooSmall` error
is considered equivalent to Tesseract's empty result.
Mismatch classes:
  rtl-order   word order reversed (Tesseract converts RTL words to reading order)
  ws          whitespace difference only
  empty-rs / empty-tess   one side is empty
  err / panic tesseroxide error or panic
  other       other (character difference)
"""

import glob
import os
import re
import sys
import unicodedata

# TAG env var: result dir/report suffix (e.g. "-cli": Tesseract-compatible CLI results via RSCLI)
TAG = os.environ.get("TAG", "")


def read_tsv(p):
    d, meta = {}, {}
    if not os.path.exists(p):
        return None, meta
    with open(p, encoding="utf-8", errors="replace") as f:
        for ln in f:
            ln = ln.rstrip("\n")
            if ln.startswith("#"):
                parts = ln.split("\t")
                meta[parts[0]] = parts[1:]
                continue
            parts = ln.split("\t")
            d.setdefault(os.path.basename(parts[0]), []).append(parts[1:])
    return d, meta


def cer(a, b):
    if not b:
        return 0.0 if not a else 1.0
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i] + [0] * len(b)
        for j, cb in enumerate(b, 1):
            cur[j] = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb))
        prev = cur
    return prev[-1] / len(b)


MIRROR = str.maketrans("()[]{}<>«»", ")(][}{><»«")
BIDI_MARKS = dict.fromkeys(map(ord, "‎‏‪‫‬‭‮"), None)


def is_rtl(ch):
    return unicodedata.bidirectional(ch) in ("R", "AL")


def visual_to_logical(s):
    """Converts a line in visual (left-to-right) order to logical order with simple bidi: the whole line is reversed,
    the LTR runs inside (Latin/digits) are rewritten straight, mirrored characters are swapped."""
    r = s[::-1].translate(MIRROR)
    out, run = [], []
    for ch in r:
        if unicodedata.bidirectional(ch) in ("L", "EN", "AN") and not is_rtl(ch):
            run.append(ch)
        else:
            out.extend(run[::-1])
            run = []
            out.append(ch)
    out.extend(run[::-1])
    return "".join(out)


def classify(rs, ts, status):
    if status.startswith("panic"):
        return "panic"
    if status.startswith("err") and "too small" not in status:
        return "err"
    if not rs and ts:
        return "empty-rs"
    if rs and not ts:
        return "empty-tess"
    rsn, tsn = rs.translate(BIDI_MARKS).strip(), ts.translate(BIDI_MARKS).strip()
    if rsn == tsn:
        return "bidi-marks"
    if rs.split() == ts.split():
        return "ws"
    if any(is_rtl(c) for c in rs):
        for cand in (rsn[::-1], visual_to_logical(rsn), " ".join(rsn.split()[::-1])):
            if cand == tsn or cand.split() == tsn.split():
                return "rtl-order"
        return "rtl-other"
    if "".join(rs.split()) == "".join(ts.split()):
        return "ws"
    if unicodedata.normalize("NFC", rs) == unicodedata.normalize("NFC", ts):
        return "nfc"
    return "other"


# Embedded config parameters that can affect the recognition result (traineddata `config` component).
# tesseroxide does not apply them (roadmap 3.6).
CFG_KEYS = (
    "preserve_interword_spaces",
    "tessedit_char_blacklist",
    "tessedit_char_whitelist",
    "tessedit_load_sublangs",
    "textord_",
    "tosp_",
    "edges_",
    "lstm_",
)


def model_config(qa, kind, lang):
    import subprocess
    import tempfile

    m = os.path.join(
        qa, "tessdata", kind, lang.replace("script_", "script/") + ".traineddata"
    )
    with tempfile.TemporaryDirectory() as t:
        out = os.path.join(
            t, "x.config"
        )  # combine_tessdata -e picks the component from the extension
        subprocess.run(
            ["combine_tessdata", "-e", m, out],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if not os.path.exists(out):
            return []
        keys = []
        for ln in open(out, encoding="utf-8", errors="replace"):
            ln = ln.strip()
            if not ln or ln.startswith("#"):
                continue
            k = ln.split()[0]
            if k.startswith(CFG_KEYS):
                keys.append(ln if k.startswith(("preserve", "tessedit")) else k)
        return keys


def cause(c, m, img, row, rs, ts, eq13):
    """Refines the formal class (classify) with a probable cause:
    cfg-piws       embedded `preserve_interword_spaces 1` (tesseroxide does not read the embedded config) + whitespace difference
    cfg-blacklist  embedded `tessedit_char_blacklist` character present in the tesseroxide output
    cfg-sublangs   embedded `tessedit_load_sublangs` (Tesseract also runs the extra language and picks words)
    psm7-crop-*    identical at PSM 13, different at PSM 7: crop/textord (recognition units) difference
    """
    cfg = row.get("cfg", [])
    keys = {x.split()[0]: " ".join(x.split()[1:]) for x in cfg}
    if c == "rtl-order":
        return c
    if c in ("ws", "bidi-marks") and keys.get("preserve_interword_spaces") == "1":
        return "cfg-piws"
    bl = keys.get("tessedit_char_blacklist", "")
    if bl and any(ch in rs and ch not in ts for ch in bl):
        return "cfg-blacklist"
    if m == "7" and img in eq13:
        return "psm7-crop-" + c
    if keys.get("tessedit_load_sublangs") and c in ("other", "rtl-other"):
        return "cfg-sublangs"
    return c


def ms_of(errf):
    if not os.path.exists(errf):
        return None
    m = re.search(
        r"ort=([\d.]+)ms", open(errf, encoding="utf-8", errors="replace").read()
    )
    return float(m.group(1)) if m else None


def main():
    qa = sys.argv[1]
    rows = []
    examples = []
    for kind in ("fast", "best"):
        for rsf in sorted(
            glob.glob(os.path.join(qa, "langres" + TAG, kind, "*.rs.tsv"))
        ):
            lang = os.path.basename(rsf)[: -len(".rs.tsv")]
            base = rsf[: -len(".rs.tsv")]
            rs, rmeta = read_tsv(rsf)
            meta = {}
            mp = os.path.join(qa, "langimg", lang, "meta.txt")
            if os.path.exists(mp):
                for ln in open(mp, encoding="utf-8"):
                    k, _, v = ln.strip().partition("=")
                    meta[k] = v
            load = rmeta.get("#load", ["?", "0", ""])
            row = {
                "lang": lang.replace("script_", "script/"),
                "kind": kind,
                "load": load[0],
                "load_ms": float(load[1]) if len(load) > 1 and load[1] else 0.0,
                "load_err": load[2] if len(load) > 2 else "",
                "script": meta.get("script", "?"),
                "font": meta.get("font", "?"),
                "crash": "#exit" in rmeta,
                "cfg": model_config(qa, kind, lang),
            }
            eq13 = (
                set()
            )  # images identical at PSM 13 (is the PSM 7 difference due to cropping?)
            for m in ("13", "7"):
                ts, tmeta = read_tsv(f"{base}.t{m}.tsv")
                n = eq = 0
                classes = {}
                rs_ms = []
                cer_rs, cer_ts = [], []
                for img in sorted((ts or {}).keys()):
                    t_text = ts[img][0][0].rstrip() if ts[img][0] else ""
                    r = [x for x in (rs or {}).get(img, []) if x and x[0] == m]
                    if not r:
                        status, r_text, ms = ("missing", "", 0.0)
                    else:
                        status, ms, r_text = (
                            r[0][1],
                            float(r[0][2] or 0),
                            (r[0][3] if len(r[0]) > 3 else "").rstrip(),
                        )
                    rs_ms.append(ms)
                    n += 1
                    gtp = os.path.join(qa, "langimg", lang, img[:-4] + ".gt")
                    if os.path.exists(gtp):
                        gt = open(gtp, encoding="utf-8").read().strip()
                        cer_rs.append(cer(r_text, gt))
                        cer_ts.append(cer(t_text, gt))
                    ok_status = status == "ok" or "too small" in status
                    if ok_status and r_text == t_text:
                        eq += 1
                        if m == "13":
                            eq13.add(img)
                    else:
                        c = (
                            classify(r_text, t_text, status)
                            if status != "missing"
                            else "missing"
                        )
                        c = cause(c, m, img, row, r_text, t_text, eq13)
                        classes[c] = classes.get(c, 0) + 1
                        examples.append((kind, lang, m, img, c, status, r_text, t_text))
                row[f"n{m}"], row[f"eq{m}"], row[f"cls{m}"] = n, eq, classes
                row[f"rsms{m}"] = sum(rs_ms) / len(rs_ms) if rs_ms else 0.0
                row[f"tsms{m}"] = ms_of(f"{base}.t{m}.err")
                row[f"cer_rs{m}"] = sum(cer_rs) / len(cer_rs) if cer_rs else None
                row[f"cer_ts{m}"] = sum(cer_ts) / len(cer_ts) if cer_ts else None
                row[f"tcrash{m}"] = "#exit" in tmeta
            rows.append(row)

    def fcls(c):
        return ",".join(f"{k}:{v}" for k, v in sorted(c.items())) or ""

    def fms(x):
        return "–" if x is None else f"{x:.1f}"

    def fpct(x):
        return "–" if x is None else f"{100 * x:.1f}"

    out = []
    out.append("# Language QA report (roadmap 1.5)\n")
    out.append(
        "Producer: `scripts/langqa.sh` (images `harness/langgen.py`, report `harness/langreport.py`).\n"
    )
    out.append(
        "5 synthetic lines per language (words from the model dictionary, macOS font, PIL+raqm). "
        "`13` = tesseroxide `tight_crop=false` ↔ Tesseract `--psm 13`; `7` = tesseroxide default crop ↔ "
        "Tesseract `--psm 7`. `eq` = number of identical texts; ms = mean per line (tesseroxide: recognize_line; "
        "Tesseract: SetImage+GetUTF8Text, excluding Init). CER against the synthetic GT (tesseroxide / Tesseract, %).\n"
    )
    tot = {}
    for kind in ("fast", "best"):
        kr = [r for r in rows if r["kind"] == kind]
        if not kr:
            continue
        lok = sum(r["load"] == "ok" for r in kr)
        e13 = sum(r["eq13"] for r in kr)
        n13 = sum(r["n13"] for r in kr)
        e7 = sum(r["eq7"] for r in kr)
        n7 = sum(r["n7"] for r in kr)
        full13 = sum(r["eq13"] == r["n13"] and r["n13"] > 0 for r in kr)
        full7 = sum(r["eq7"] == r["n7"] and r["n7"] > 0 for r in kr)
        allcls = {}
        for r in kr:
            for m in ("13", "7"):
                for k, v in r[f"cls{m}"].items():
                    allcls[f"{m}:{k}"] = allcls.get(f"{m}:{k}", 0) + v
        rs13 = [r["rsms13"] for r in kr if r["load"] == "ok"]
        ts13 = [r["tsms13"] for r in kr if r["tsms13"]]
        rs7 = [r["rsms7"] for r in kr if r["load"] == "ok"]
        ts7 = [r["tsms7"] for r in kr if r["tsms7"]]
        tot[kind] = (
            f"{kind}: {len(kr)} models, load {lok}/{len(kr)}; PSM13 identical text {e13}/{n13} "
            f"(fully equal languages {full13}/{len(kr)}); PSM7 identical text {e7}/{n7} (fully equal languages {full7}/{len(kr)}); "
            f"mean ms/line PSM13 tesseroxide {sum(rs13) / max(1, len(rs13)):.1f} vs Tesseract {sum(ts13) / max(1, len(ts13)):.1f}, "
            f"PSM7 tesseroxide {sum(rs7) / max(1, len(rs7)):.1f} vs Tesseract {sum(ts7) / max(1, len(ts7)):.1f}; "
            f"mismatch classes {fcls(allcls)}"
        )
    out.append("## Summary\n")
    for k, v in tot.items():
        out.append(f"- {v}")
    out.append("")
    out.append("## Table\n")

    def fcfg(c):
        short = []
        for x in c:
            k = x.split()[0]
            if k == "preserve_interword_spaces":
                short.append("piws=" + x.split()[-1])
            elif k.startswith("tessedit_"):
                short.append(
                    k.replace("tessedit_", "") + "=" + " ".join(x.split()[1:])[:20]
                )
        n = sum(
            1 for x in c if x.split()[0].startswith(("textord_", "tosp_", "edges_"))
        )
        if n:
            short.append(f"textord/tosp/edges×{n}")
        return ", ".join(short).replace("|", "\\|")

    out.append(
        "| lang | script | kind | load | PSM13 eq | PSM7 eq | ms13 rs/ts | ms7 rs/ts | CER7 rs/ts | diff classes | embedded config |"
    )
    out.append("|---|---|---|---|---|---|---|---|---|---|---|")
    for r in sorted(rows, key=lambda r: (r["lang"], r["kind"])):
        ld = "ok" if r["load"] == "ok" else f"**{r['load']}**: {r['load_err'][:60]}"
        if r["crash"]:
            ld += " (process crashed)"
        cl = "; ".join(f"{m}:{fcls(r['cls' + m])}" for m in ("13", "7") if r["cls" + m])
        out.append(
            f"| {r['lang']} | {r['script']} | {r['kind']} | {ld} | {r['eq13']}/{r['n13']} | {r['eq7']}/{r['n7']} | "
            f"{fms(r['rsms13'])}/{fms(r['tsms13'])} | {fms(r['rsms7'])}/{fms(r['tsms7'])} | "
            f"{fpct(r['cer_rs7'])}/{fpct(r['cer_ts7'])} | {cl} | {fcfg(r['cfg'])} |"
        )
    out.append("")
    out.append("## Mismatch examples\n")
    out.append(
        "`kind lang psm image class [tesseroxide status]` then `rs:` tesseroxide, `ts:` Tesseract.\n"
    )
    out.append("```")
    for kind, lang, m, img, c, status, r_text, t_text in examples:
        out.append(f"{kind} {lang} psm{m} {img} {c} [{status}]")
        out.append(f"  rs: {r_text}")
        out.append(f"  ts: {t_text}")
    out.append("```")
    with open(os.path.join(qa, f"lang_report{TAG}.md"), "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")
    with open(os.path.join(qa, f"lang_summary{TAG}.tsv"), "w", encoding="utf-8") as f:
        f.write(
            "lang\tkind\tload\teq13\tn13\teq7\tn7\trsms13\ttsms13\trsms7\ttsms7\tcls13\tcls7\n"
        )
        for r in rows:
            f.write(
                f"{r['lang']}\t{r['kind']}\t{r['load']}\t{r['eq13']}\t{r['n13']}\t{r['eq7']}\t{r['n7']}\t"
                f"{r['rsms13']:.2f}\t{r['tsms13']}\t{r['rsms7']:.2f}\t{r['tsms7']}\t{fcls(r['cls13'])}\t{fcls(r['cls7'])}\n"
            )
    for v in tot.values():
        print(v)
    bad = [r for r in rows if r["load"] != "ok" or r["crash"]]
    for r in bad:
        print(f"LOAD/CRASH: {r['kind']} {r['lang']}: {r['load']} {r['load_err']}")


if __name__ == "__main__":
    main()
