import sys


def lev(a, b):
    p = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        c = [i] + [0] * len(b)
        for j, cb in enumerate(b, 1):
            c[j] = min(p[j] + 1, c[j - 1] + 1, p[j - 1] + (ca != cb))
        p = c
    return p[-1]


tot = err = 0
exact = 0
n = 0
for l in open(sys.argv[1]):
    img, _, txt = l.rstrip("\n").partition("\t")
    gt = " ".join(open(img[:-4] + ".gt").read().split())
    txt = " ".join(txt.split())
    e = lev(txt, gt)
    err += e
    tot += len(gt)
    n += 1
    exact += e == 0
    if len(sys.argv) > 2 and e:
        print(f"  {img}: '{txt}' <> '{gt}'")
print(f"CER={100 * err / tot:.2f}%  exact-lines={exact}/{n}")
