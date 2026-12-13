# Release checklist (roadmap 4.5)

The first release, 0.1.0, is the crate on crates.io only; the C library, the Python wheel and the other packages below
come later. This file is the checklist for every release. Each step names the command to run and
what "pass" means; the results recorded under [Last dry run](#last-dry-run-2026-11-10) are from the date stated.

## Published parts

| part | name | content | channel |
|---|---|---|---|
| Rust library + CLI | `tesseroxide` (crate) | `src/`, the `tesseroxide` and `tox` binaries | crates.io, docs.rs |
| C ABI | `tesseroxide-capi` → `libtesseroxide_c.{so,dylib,dll,a}` + `include/tesseract/capi.h` | `capi/` | GitHub Releases, deb/rpm, Homebrew |
| Python | `tesseroxide` (PyPI) | `python/` (maturin wheel) | PyPI |
| Models | — | **not distributed**; the system's `tessdata` is used (see `src/tessdata.rs`) | Tesseract packages |

`tesseroxide-capi` and `tesseroxide-python` are `publish = false` (distributed as binaries/wheels, not to
crates.io). Package names: crate and PyPI distribution `tesseroxide`, CLI `tesseroxide` with the short name
`tox`.

## Versioning

- SemVer. Throughout 0.x a minor release = breaking change. The surface to be considered stable before 1.0:
  `Engine`, `Session`, `Options`, `PageOptions`, `result::*` (grows by addition only), `compat::TessApi`, the
  C ABI. 0.1.0 already changed `io::Image` (packed storage, accessors instead of `data: Vec<u32>`).
- Format of `TessVersion()` / `tesseroxide --version`: `5.5.4+tesseroxide.<crate version>` (the mimicked Tesseract
  version + tesseroxide as a PEP 440 local version / SemVer build-metadata label). Version parsers (pytesseract,
  OCRmyPDF, `packaging`, SemVer) read it as 5.5.4.
- The crate, wheel and C library carry the same version number: bump `Cargo.toml`, `capi/Cargo.toml`,
  `python/Cargo.toml` and `python/pyproject.toml` together, and move the `[Unreleased]` section of
  `CHANGELOG.md` under the new version.
- MSRV: `rust-version = "1.89"` in all three manifests (let chains need 1.88; the AVX-512 target features and
  intrinsics used by the x86 kernels were stabilized in 1.89). Re-check when raising it.

## Checklist

Run from the repository root. `ref/` is the local, uncommitted reference tree (see `harness/README.md`).

1. **Advisories** — `cargo audit` and `cargo audit -f fuzz/Cargo.lock`: no vulnerabilities. Before bumping a
   decoder dependency, rerun the image corpus (step 3): the readers must stay pixel-identical to Leptonica.
2. **Tests** — `cargo test --release --workspace`: all green. CI tests the root package on every platform, and
   the C library and the Python module in the `reference (linux-x86_64-gcc13)` job.
3. **Reference tests** (need `ref/`):
   - `TESSEROXIDE_REF=<ref> cargo test --release` (forward, preprocessing, beam, end to end, PSM 13 corpus);
   - `TESSEROXIDE_IO_REF=<ref>/io cargo test --release --lib io::` (image readers vs Leptonica dumps: every
     line of the `io corpus (...)` summary must report 0 different);
   - `ref/check_corpus.sh <repo>`: 60/60 + 60/60;
   - CLI against Tesseract: `scripts/cli_compare.sh`; batch mode: `scripts/batch_compare.sh`.
4. **CI matrix** (roadmap 1.1): Linux x86-64 (AVX2, AVX-512 VNNI via SDE), Linux arm64, macOS arm64,
   Windows x86-64 green on the release commit. The release notes must not claim CI coverage that the
   release commit does not have. The Docker reference suite (`docker/run.sh`, `docker/ref_suite.sh`)
   reproduces the Linux arm64/x86_64 reference jobs locally; it does not cover Windows.
5. **C ABI** — `capi/examples/build.sh && capi/examples/compare.sh eng 7 <line images>`,
   `capi/examples/compare.sh eng 3 <page images>` and `capi/examples/compare.sh osd 0 <page images>`: exit
   status 0, that is, text, words, boxes and confidences in Pix and raw buffer modes, and OSD, are identical to
   the same program linked against libtesseract. CI does this in the `reference (linux-x86_64-gcc13)` job.
   Header current:
   `(cd capi && cbindgen --config cbindgen.toml --crate tesseroxide-capi --output include/tesseract/capi.h) && scripts/fmt.sh && git diff --exit-code capi/include`
   (the header is kept in clang-format style, so format it after generating).
6. **Python** — `pip install maturin && maturin build --release -m python/Cargo.toml`, install the wheel and
   `python/tests/requirements.txt`, `pytest python/tests` (corpus and pytesseract-CLI comparisons run with
   `TESSEROXIDE_CORPUS` and `TESSEROXIDE_CLI` set). CI does this in the `reference (linux-x86_64-gcc13)` job,
   in a clean environment with Tesseract 5.5.4 on `PATH`; a skipped test fails it. The wheel must contain
   `*.dist-info/licenses/LICENSE`, `NOTICE`, `THIRD-PARTY-LICENSES` and `licenses/README.ijg`
   (`unzip -l target/wheels/*.whl`). The files in `python/` are copies of the root files (maturin does not
   accept license files outside `python/`):
   `cmp LICENSE python/LICENSE && cmp NOTICE python/NOTICE && cmp THIRD-PARTY-LICENSES python/THIRD-PARTY-LICENSES && cmp licenses/README.ijg python/licenses/README.ijg`.
7. **pytesseract** — pytesseract's own test suite with `tesseroxide` as `tesseract` on `PATH` (e.g. a
   directory with a `tesseract` symlink to `target/release/tesseroxide`, prepended to `PATH`) and pandas
   installed: 56 passed, 2 skipped (the two tests that require Tesseract < 4.1 / < 3.05).
8. **Licenses**
   - `LICENSE` (Apache-2.0) and `NOTICE` current; every newly ported file is listed in `NOTICE` under the
     project it was translated from, with that project's notice. Grep for module headers naming a C/C++
     source (`git grep -nE '\.(c|cpp|h|asm)\b' -- src capi/src`) and compare with `NOTICE`.
   - Crate dependency licenses: `cargo tree --workspace -e normal,build --format '{p} | {l}' --prefix none | sort -u`
     — all permissive (MIT, Apache-2.0, Zlib, Unlicense, 0BSD, Unicode-3.0, Apache-2.0 WITH LLVM-exception).
     Binary artifacts (CLI archives, `libtesseroxide_c`, wheels) statically link crates whose licenses
     (MIT in particular: `lzma-rs`, `ruzstd`, `twox-hash`, `simd-adler32`, `color_quant`) ask for the notice in
     copies. Their texts are in `THIRD-PARTY-LICENSES` (root and `python/` copy), generated from `Cargo.lock`
     and the registry sources by `scripts/third_party_licenses.py` (linked crates of `tesseroxide`,
     `tesseroxide-capi` and `tesseroxide-python`, all targets). Regenerate and diff:
     `scripts/third_party_licenses.py && git diff --exit-code THIRD-PARTY-LICENSES python/THIRD-PARTY-LICENSES`
     (or `scripts/third_party_licenses.py --check`); a diff means the dependency set changed — review the new
     licenses and commit the files.
   - Committed test data has a recorded source:
     - `python/tests/data/line.png`, `page.jpg`, `page.tiff`: unmodified copies of pytesseract's
       `tests/data/test_la.png`, `test.jpg`, `test.tiff` (Apache-2.0; see NOTICE section 8);
     - `tests/data/uzn/phototest.tif`: unmodified copy of `testing/phototest.tif` of the tesseract-ocr/test
       repository (Apache-2.0), commit `232ff181c66516116ec0e84c4963f70de15050fd` (see NOTICE section 1);
       `tests/data/uzn/expected/*`: Tesseract 5.5.3 CLI output for that image with the zone files next to it;
     - `tests/data/*.png`: generated by `harness/gen_tests.py`; `tests/data/expected.tsv`: Tesseract 5.5.3
       PSM 13 text for them;
     - `tests/data/pdf/g4_odd.pbm`, `g4_even.pbm`: synthetic bitmaps (three rectangles each) drawn for the
       G4 length test; `tests/data/psm/stamp.pbm`: a synthetic bitmap drawn for the PSM 9 test (the strokes
       "OK7" inside a ring with bumps). None of them comes from another project;
     - `tests/data/multilang/*.png`: two lines of the project's own rendered layout test set, with remnants of the
       line above; the expected texts in `tests/multilang.rs` are Tesseract 5.5.4 CLI output;
     - `tests/data/pdf/*.obj`: the image objects Tesseract 5.5.4 writes for `tests/data/pdf/*.pbm`;
     - `tests/data/fuzz`: minimized fuzz inputs;
     - `src/io/testdata/*.jpg`: generated by `scripts/gen_jpeg_fixtures.py`.
   - Every package (crate, wheel, release archives, deb/rpm) contains `LICENSE`, `NOTICE` and
     `licenses/README.ijg` (required by IJG license condition 1); the binary packages (wheel, release
     archives, deb/rpm) also `THIRD-PARTY-LICENSES` and the notices of the Rust standard library, which is linked into
     them: `$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html` of the toolchain that built them.
     `release.yml` adds the file to its archives; the wheel does not have it yet (copy it to `python/licenses/` and list
     it in `license-files` before publishing wheels).
9. **Crate package** — `cargo package --list -p tesseroxide`: only `Cargo.toml`, `Cargo.lock`, `README.md`,
   `LICENSE`, `NOTICE`, `licenses/README.ijg`, `docs/cxxsort-libstdcxx.md`, `src/**` (with `src/render/pdf.ttf` and the two unit-test JPEGs in `src/io/testdata`,
   without the developer binaries) and `examples/*.rs` (the `include` field); no `tests/`, `harness/`,
   `scripts/`. Unit tests must build and pass in the unpacked package: `cargo package -p tesseroxide
   --allow-dirty`, unpack `target/package/tesseroxide-<v>.crate`, `cargo test --release` there. Then
   `cargo publish -p tesseroxide --dry-run` must finish ("aborting upload due to dry run"). The "ignoring
   binary/test ... not included in the published package" warnings for the developer binaries and `tests/`
   are expected.
10. **docs.rs** — `cargo doc --no-deps -p tesseroxide` (and with `--target x86_64-unknown-linux-gnu`, the
    docs.rs default target): no warnings.
11. **MSRV** — `cargo +1.89 check -p tesseroxide -p tesseroxide-capi --lib --bins --target <t>` for
    `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`.
12. **Docs** — `CHANGELOG.md` section for the version, `README.md` (support matrix, numbers), `roadmap.md`
    "Current status".

### Last dry run (2026-11-10)

macOS arm64 (M-series), rustc 1.99.0. Steps 1, 2, 6, 8, 9 and 10 were rerun on 2026-11-11 after the 5.5.4,
zone-file and license work was merged; the other rows are from 2026-11-10.

| step | result |
|---|---|
| 1 | `cargo audit`: 0 vulnerabilities in `Cargo.lock` (48 crates) and `fuzz/Cargo.lock` (34) after `ruzstd` 0.9.0 → 0.9.1 (RUSTSEC-2026-0344); same result on 2026-11-11 |
| 2 | lib 179 passed, 0 failed, 5 ignored; integration tests fixtures 3, langqa 3, osd 1, reference 5, units 9, uzn 6; capi 1; python 1 |
| 3 | io corpus: files 283/283, files2 168/168, files3 2883/2883 (`dumps`), files 283/283 and files2 168/168 (`tdumps`), 0 different; `TESSEROXIDE_REF` suite and `check_corpus.sh` not run |
| 4 | CI run of 2026-11-11: all jobs green except the experimental Windows MinGW reference job (see `roadmap.md`, "Open") |
| 5 | build.sh + compare.sh against Homebrew Tesseract 5.5.4: `tests/data/eng*`+`hard*` PSM 7 12/12 in both modes; pytesseract's two page images PSM 3 2/2 in both modes; header regenerated without diff |
| 6 | wheel (cp315, macOS arm64) contains `LICENSE`, `NOTICE` and `THIRD-PARTY-LICENSES` (checked on a dev-profile wheel on 2026-11-11); `pytest python/tests` (2026-11-10): 11 passed, 2 skipped (pytesseract not installed in that environment, `TESSEROXIDE_CORPUS` not set) |
| 7 | 56 passed, 2 skipped (same result as Homebrew Tesseract 5.5.4 on the same suite) |
| 8 | NOTICE attributions checked against the upstream sources; `THIRD-PARTY-LICENSES` generated (27 crates, every one with a license file) and `--check` clean; the unknown-provenance JPEG fixtures were replaced by generated ones |
| 9 | 153 files, 3.5 MiB (909.2 KiB compressed); `cargo test --release` in the unpacked package: lib 179 passed, 0 failed, 5 ignored; `cargo publish --dry-run` passed |
| 10 | `cargo doc --no-deps`: no warnings (host target; the x86_64-unknown-linux-gnu run was not repeated) |
| 11 | passes on all three targets with 1.89; 1.88 fails on x86_64 (AVX-512 features unstable), 1.87 fails everywhere (let chains) |

## crates.io / docs.rs

```sh
cargo publish -p tesseroxide --dry-run
cargo publish -p tesseroxide
git tag -a v<version> -m "tesseroxide <version>" && git push origin v<version>
```
- Order: CI green on the release commit, the repository public (the README on crates.io links to it), publish, then
  tag. A published version cannot be replaced, only yanked; `cargo publish` needs a crates.io account with a verified
  e-mail address and `cargo login`.
- The tag starts `release.yml`, which attaches its archives to a **draft** GitHub release; delete or publish it by hand.
- `Cargo.toml`: `description`, `license = "Apache-2.0"`, `repository`, `homepage`, `readme`, `keywords`,
  `categories`, `rust-version`, `include`. No extra docs.rs configuration is needed (no build script, no
  native dependencies).
- `TESSEROXIDE_TESSDATA_PREFIX` build environment variable: distribution packages use it to embed the default
  tessdata prefix (Tesseract `-DTESSDATA_PREFIX` equivalent; `<prefix>/tessdata/`).

## Compiled binaries (GitHub Releases)

Targets: `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`,
`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`.
`.github/workflows/release.yml` builds them on `v*` tags and on manual dispatch (`tag=v<version>` rebuilds the
archives of an existing tag) and attaches them to the release once all builds have passed. The aarch64 archives are
PGO builds (`-pgo` in the name), the others plain. Every build runs the unit tests and recognizes Tesseract's
`phototest.tif` with the packed files on its own operating system; the text must be identical everywhere. The glibc
archives are built on Ubuntu 22.04 and need glibc 2.35. The musl build was compared with the glibc build on the 77
cases of `scripts/pgo_verify.sh`: identical except for the region group `id` in PAGE XML, a string hash for which
musl builds use the libc++ function.

Archive contents: `bin/tesseroxide`, `bin/tox`, `lib/libtesseroxide_c.{so,dylib,dll,a}`,
`include/tesseract/capi.h`, `LICENSE`, `NOTICE`, `THIRD-PARTY-LICENSES`, `licenses/README.ijg` (step 8), `README.md`;
`lib/pkgconfig/tesseroxide.pc` and the compat layout come from `scripts/install_capi.sh --prefix <staging> --compat`
(`--destdir` for packaging; see [bindings.md](bindings.md)).

- Profile: `release` (`lto = "fat"`, `codegen-units = 1`, `debug = false`, `strip = "debuginfo"`);
  `--profile profiling` (release + debug info) for profiling/disassembly.
- `-C target-cpu=native` is NOT used: the SIMD kernels are selected at run time (`TESSEROXIDE_ISA`).
  `-C target-cpu=apple-m1` was also tried for `aarch64-apple-darwin` (safe on all Apple silicon):
  no measurable gain (line p50/throughput ±1%, M2 Pro) — the hot kernels (sdot/i8mm GEMM, tanh/
  logistic, IDCT/DWT) are already compiled with `target_feature`, the rest vectorizes with the NEON
  baseline set. That is why it was not added to `.cargo/config.toml`.
- **PGO release binaries** (the `pgo-*` builds of `release.yml`): per target (x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu,
  aarch64-apple-darwin) `scripts/pgo.sh --target <t> --verify`:
  1. `scripts/pgo_data.sh`: training data, downloaded (cached in CI): tessdata_fast/best eng+tur, fast osd,
     Tesseract's `phototest`/`eurotext` test pages (tesseract-ocr/test, pinned commit) converted with Pillow to
     PNG 1/8/24 bpp, JPEG gray/4:2:0 color, TIFF G4/LZW/multi-page, JPEG 2000, a 300 dpi upscale and a rotated
     page; the committed line fixtures `tests/data/*.png`.
  2. instrumented build (`RUSTFLAGS=-Cprofile-generate`, separate target dir) and the training workload
     `scripts/pgo_train.sh` (lines PSM 7/13 fast+best eng/tur, PSM 3 in every format with every renderer,
     PSM 6/11, OSD PSM 0/1, eng+tur, `--jobs`).
  3. `llvm-profdata merge` from rustup `llvm-tools` (same LLVM as rustc), `-Cprofile-use` build of
     `tesseroxide`, `tox` and `libtesseroxide_c` with `--target` (flags do not reach build scripts).
  4. `--verify`: PGO vs plain release byte-identical on 77 cases (`scripts/pgo_verify.sh`); `cargo test --lib`.
     Optional `bench=1`: `scripts/pgo_bench.sh` A/B numbers in the job summary.
  5. Archive `tesseroxide-<version>-<target>-pgo.tar.gz` (bin/, lib/, include/, LICENSE, NOTICE,
     THIRD-PARTY-LICENSES, licenses/README.ijg, README) as an
     artifact, attached to the (draft) GitHub release on tags.
  Gains: README "PGO builds" (M2 Pro: lines +3%, pages +2%; i9-14900K E-cores Linux: −2..3% / −1.5% — PGO
  is not a win on x86_64 there: publish x86_64 PGO archives only if the workflow's `bench=1` shows a gain). PGO changes
  only inlining/layout decisions; the kernels and their arithmetic are the same code, so results do not change
  (and the verification step proves it per build). Windows and macOS x86_64 are plain builds.
- `cargo-c` (`cargo cinstall`) could be considered for the C library: `.pc` file, soname
  (`libtesseroxide_c.so.0`), macOS `install_name` (`@rpath/libtesseroxide_c.dylib`) automatic.

## Homebrew

Draft formula (`Formula/tesseroxide.rb`, not created yet):

```ruby
class Tesseroxide < Formula
  desc "Tesseract-compatible OCR engine (LSTM) written in Rust"
  homepage "https://github.com/cafercangundogdu/tesseroxide"
  url "https://github.com/cafercangundogdu/tesseroxide/archive/refs/tags/v0.1.0.tar.gz"
  sha256 "..."
  license "Apache-2.0"

  depends_on "rust" => :build
  depends_on "tesseract-lang" => :recommended   # models (tessdata); tesseroxide does not distribute models

  def install
    ENV["TESSEROXIDE_TESSDATA_PREFIX"] = HOMEBREW_PREFIX/"share"   # -> share/tessdata/
    system "cargo", "install", *std_cargo_args(path: ".")
    system "cargo", "build", "--release", "-p", "tesseroxide-capi"
    # lib/libtesseroxide_c.{dylib,a}, include/tesseroxide/tesseract/capi.h, lib/pkgconfig/tesseroxide.pc and the
    # compat layout lib/tesseroxide/compat (libtesseract.5.dylib names, tesseract.pc; docs/bindings.md)
    system "scripts/install_capi.sh", "--prefix", prefix, "--compat"
  end

  test do
    assert_match "5.5.4+tesseroxide", shell_output("#{bin}/tesseroxide --version")
  end
end
```
- Clash with the `tesseract` formula: the binaries are named `tesseroxide` and `tox` (no clash); the header is
  installed as `include/tesseroxide/tesseract/capi.h` (side by side with Tesseract's `include/tesseract/capi.h`):
  `pkg-config --cflags --libs tesseroxide`, or `-I$(brew --prefix)/include/tesseroxide` with
  `#include <tesseract/capi.h>`. The `libtesseract` compat names stay in `lib/tesseroxide/compat`, which is not
  on any default search path.
- Models: the `tesseract` formula installs `eng`/`osd`/`snum`, `tesseract-lang` installs the rest into `share/tessdata`;
  tesseroxide also finds the same directory through its known directory list.

## deb / rpm

With `cargo-deb` and `cargo-generate-rpm`; draft to be added to `Cargo.toml`:

```toml
[package.metadata.deb]
maintainer = "..."
depends = "$auto"
recommends = "tesseract-ocr-eng"            # Debian/Ubuntu model packages: /usr/share/tesseract-ocr/5/tessdata
section = "graphics"
assets = [
  ["target/release/tesseroxide", "usr/bin/", "755"],
  ["target/release/tox", "usr/bin/", "755"],
  ["target/release/libtesseroxide_c.so", "usr/lib/", "644"],
  ["capi/include/tesseract/capi.h", "usr/include/tesseroxide/tesseract/", "644"],
  ["LICENSE", "usr/share/doc/tesseroxide/", "644"],
  ["NOTICE", "usr/share/doc/tesseroxide/", "644"],
  ["THIRD-PARTY-LICENSES", "usr/share/doc/tesseroxide/", "644"],
  ["licenses/README.ijg", "usr/share/doc/tesseroxide/licenses/", "644"],
]

[package.metadata.generate-rpm]
assets = [ ... same ... ]
[package.metadata.generate-rpm.requires]
tesseract-langpack-eng = "*"               # Fedora: /usr/share/tesseract/tessdata
```
- Build: `TESSEROXIDE_TESSDATA_PREFIX=/usr/share/tesseract-ocr/5` (Debian) or `/usr/share/tesseract` (Fedora).
  The Debian tessdata path (`/usr/share/tesseract-ocr/5/tessdata`) is already in the list of known directories.
- A soname for `libtesseroxide_c.so` and a separate `-dev` package (header + `.a` + `.pc`), as required by Debian policy.

## PyPI

- `maturin` + GitHub Actions (`PyO3/maturin-action`): manylinux2014 x86-64/aarch64, macOS universal2,
  Windows x86-64 (needs working GitHub Actions, see step 4). Currently a CPython-version-specific wheel
  (`cp3XX`); with the pyo3 `abi3-py39` feature a single wheel could serve all 3.9+ versions (the work is in
  Rust and the GIL is released, so no performance difference is expected).
- `pyproject.toml`: PEP 639 `license = "Apache-2.0"` + `license-files = ["LICENSE", "NOTICE", "THIRD-PARTY-LICENSES", "licenses/README.ijg"]` (maturin ≥ 1.16
  was used to verify this); the files land in `*.dist-info/licenses/`.
- `pip install tesseroxide` does not fetch models; `TESSDATA_PREFIX`, `--tessdata-dir` or an installed
  Tesseract language package is required.

## Compatibility status

- pytesseract: its own test suite (58 tests) with `tesseroxide` as the `tesseract` command: 56 passed, 2
  skipped by pytesseract for Tesseract versions < 4.1 / < 3.05 — the same result as Homebrew Tesseract on the
  same suite (2026-11-10, checklist step 7). This includes the JPEG 2000 and `image_to_osd` tests.
- Text, boxes, confidence values and TSV/hOCR/ALTO/PAGE/PDF outputs are compared byte by byte with Tesseract by
  `scripts/cli_compare.sh`; see `roadmap.md` for the recorded results and the known differences.
