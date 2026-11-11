#!/usr/bin/env python3
"""End-to-end byte comparison of a page (portable version of the ref/layout/rendcmp.py + runauto.sh flow).

rendcmp.py --psm N --lang L [--fmt txt,tsv,hocr,box] [--jobs J] img...
Tesseract CLI outputs (txt/tsv/hocr/alto/box/lstmbox/wordstrbox) are compared byte by byte with the
tesseroxide `pagedump render` outputs. Tesseract is run once for every non-.box format;
references are cached under $OUT/rend/psm{N}_{L}/ (REGEN=1 regenerates them).
Environment: TESS (tesseract CLI), PAGEDUMP (tesseroxide examples/pagedump), TD (tessdata), OUT (output root).
Output: mismatching images print "DIFF <name>: txt== tsv≠ ..." and the last line is "== psmN L: n pages; txt a/n ...".
"""
import argparse, os, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

REGEN = bool(os.environ.get("REGEN"))
CFG = {"txt": ("txt", "txt"), "tsv": ("tsv", "tsv"), "hocr": ("hocr", "hocr"), "alto": ("alto", "xml"),
       "box": ("makebox", "box"), "lstmbox": ("lstmbox", "box"), "wordstrbox": ("wordstrbox", "box")}
OURS = {"txt": "txt", "tsv": "tsv", "hocr": "hocr", "alto": "xml", "box": "box", "lstmbox": "lstm.box", "wordstrbox": "wordstr.box"}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--psm", type=int, default=3)
    ap.add_argument("--lang", default="eng")
    ap.add_argument("--fmt", default="txt,tsv,hocr,box")
    ap.add_argument("--jobs", type=int, default=int(os.environ.get("JOBS", "4")))
    ap.add_argument("imgs", nargs="+")
    a = ap.parse_args()
    tess, pd, td, out = os.environ["TESS"], os.environ["PAGEDUMP"], os.environ["TD"], os.environ["OUT"]
    fmts = a.fmt.split(",")
    cache = os.path.join(out, "rend", f"psm{a.psm}_{a.lang}")
    os.makedirs(cache, exist_ok=True)

    def one(img):
        img = os.path.abspath(img)
        key = os.path.basename(os.path.dirname(img)) + "_" + os.path.basename(img)
        with tempfile.TemporaryDirectory() as tmp:
            # Tesseract: every format except .box in a single run; makebox/lstmbox/wordstrbox share the
            # same .box extension, so each of them is run separately.
            need = [f for f in fmts if REGEN or not os.path.exists(os.path.join(cache, f"{key}.{f}"))]
            groups = [[f for f in need if CFG[f][1] != "box"]] + [[f] for f in need if CFG[f][1] == "box"]
            for g in filter(None, groups):
                base = os.path.join(tmp, "ref")
                subprocess.run([tess, img, base, "--psm", str(a.psm), "-l", a.lang, "--tessdata-dir", td]
                               + [CFG[f][0] for f in g], capture_output=True)
                for f in g:
                    rf, src = os.path.join(cache, f"{key}.{f}"), f"{base}.{CFG[f][1]}"
                    if os.path.exists(src):
                        shutil.move(src, rf)
                    else:
                        open(rf, "wb").close()
            got = os.path.join(tmp, "got")
            env = dict(os.environ, PSM=str(a.psm), LANG_=a.lang, TD=td, FMT=",".join(fmts), OUT=got, NAME=img)
            r = subprocess.run([pd, "render", img], capture_output=True, text=True, env=env)
            if r.returncode != 0:
                return key, None, r.stderr.strip()[:300]
            res = {}
            for f in fmts:
                ref = open(os.path.join(cache, f"{key}.{f}"), "rb").read()
                p = f"{got}.{OURS[f]}"
                res[f] = os.path.exists(p) and open(p, "rb").read() == ref
            return key, res, ""

    ok = {f: 0 for f in fmts}
    n = 0
    with ThreadPoolExecutor(a.jobs) as ex:
        for key, res, err in ex.map(one, a.imgs):
            n += 1
            if res is None:
                print(f"ERROR {key}: {err}")
                continue
            for f in fmts:
                ok[f] += res[f]
            if not all(res.values()):
                print(f"DIFF {key}: " + " ".join(f"{f}{'=' if res[f] else '≠'}" for f in fmts))
    print(f"== psm{a.psm} {a.lang}: {n} pages; " + " ".join(f"{f} {ok[f]}/{n}" for f in fmts))
    sys.stdout.flush()


main()
