#!/bin/bash
# Installs libtesseroxide_c (built with `cargo build --release -p tesseroxide-capi`) into a prefix:
#
#   <prefix>/lib/libtesseroxide_c.{so,dylib} (+ .a)
#   <prefix>/include/tesseroxide/tesseract/capi.h     (-I<prefix>/include/tesseroxide; #include <tesseract/capi.h>)
#   <prefix>/lib/pkgconfig/tesseroxide.pc             (pkg-config tesseroxide)
#
# With --compat, also the drop-in layout for programs and bindings that look for libtesseract by name
# (docs/bindings.md); kept in its own directory so that it never shadows a real Tesseract:
#
#   <prefix>/lib/tesseroxide/compat/libtesseract.so, .so.5, .so.5.5            (Linux; symlinks)
#   <prefix>/lib/tesseroxide/compat/libtesseract.dylib, .5.dylib, .5.5.dylib  (macOS; symlinks)
#   <prefix>/lib/tesseroxide/compat/include/tesseract/capi.h, publictypes.h    (-I.../compat/include)
#   <prefix>/lib/tesseroxide/compat/pkgconfig/tesseract.pc                     (Version 5.5.4, -ltesseract)
#
# The compat include directory ends in `include` (some bindings strip a last component that does not) and
# also holds a C++ `tesseract/publictypes.h` with Tesseract's enums (Rust `tesseract-sys` needs it on Linux).
#
# Usage: scripts/install_capi.sh --prefix DIR [--compat] [--target-dir DIR] [--destdir DIR]
#   --target-dir  cargo target directory (default: $CARGO_TARGET_DIR or <repo>/target); release profile
#   --destdir     staging root (packaging); the .pc files and install name still refer to --prefix
# On macOS the install name of the installed dylib is set to <prefix>/lib/libtesseroxide_c.dylib, so that
# programs linked against it (directly or through the compat names) find it there.
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
PREFIX="" COMPAT=0 TARGET=${CARGO_TARGET_DIR:-$REPO/target} DESTDIR=""
while [ $# -gt 0 ]; do
  case "$1" in
  --prefix)
    PREFIX=$2
    shift 2
    ;;
  --compat)
    COMPAT=1
    shift
    ;;
  --target-dir)
    TARGET=$2
    shift 2
    ;;
  --destdir)
    DESTDIR=$2
    shift 2
    ;;
  -h | --help)
    sed -n '2,19p' "$0"
    exit 0
    ;;
  *)
    echo "unknown argument: $1" >&2
    exit 2
    ;;
  esac
done
[ -n "$PREFIX" ] || {
  echo "--prefix is required" >&2
  exit 2
}
case "$PREFIX" in /*) ;; *) PREFIX=$(cd "$PREFIX" 2>/dev/null && pwd || echo "$PWD/$PREFIX") ;; esac
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/capi/Cargo.toml" | head -1)
REL=$TARGET/release
case "$(uname -s)" in
Darwin)
  EXT=dylib
  LIBS_PRIVATE="-lSystem -lc -lm"
  ;;
*)
  EXT=so
  LIBS_PRIVATE="-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc"
  ;;
esac
[ -f "$REL/libtesseroxide_c.$EXT" ] || {
  echo "$REL/libtesseroxide_c.$EXT not found (cargo build --release -p tesseroxide-capi)" >&2
  exit 1
}

D=$DESTDIR$PREFIX
mkdir -p "$D/lib/pkgconfig" "$D/include/tesseroxide/tesseract"
install -m 755 "$REL/libtesseroxide_c.$EXT" "$D/lib/"
[ -f "$REL/libtesseroxide_c.a" ] && install -m 644 "$REL/libtesseroxide_c.a" "$D/lib/"
install -m 644 "$REPO/capi/include/tesseract/capi.h" "$D/include/tesseroxide/tesseract/"
if [ "$EXT" = dylib ]; then
  install_name_tool -id "$PREFIX/lib/libtesseroxide_c.dylib" "$D/lib/libtesseroxide_c.dylib"
fi

cat >"$D/lib/pkgconfig/tesseroxide.pc" <<EOF
prefix=$PREFIX
libdir=\${prefix}/lib
includedir=\${prefix}/include/tesseroxide

Name: tesseroxide
Description: Tesseract-compatible OCR engine in Rust (C API: tesseract/capi.h)
URL: https://github.com/cafercangundogdu/tesseroxide
Version: $VERSION
Libs: -L\${libdir} -ltesseroxide_c
Libs.private: $LIBS_PRIVATE
Cflags: -I\${includedir}
EOF

if [ "$COMPAT" = 1 ]; then
  C=$D/lib/tesseroxide/compat
  mkdir -p "$C/pkgconfig" "$C/include/tesseract"
  install -m 644 "$REPO/capi/include/tesseract/capi.h" "$REPO/capi/include/compat/tesseract/publictypes.h" "$C/include/tesseract/"
  for n in libtesseract.$EXT $([ "$EXT" = so ] && echo libtesseract.so.5 libtesseract.so.5.5 || echo libtesseract.5.dylib libtesseract.5.5.dylib); do
    ln -sfn ../../libtesseroxide_c.$EXT "$C/$n"
  done
  cat >"$C/pkgconfig/tesseract.pc" <<EOF
prefix=$PREFIX
libdir=\${prefix}/lib/tesseroxide/compat
includedir=\${libdir}/include

Name: tesseract
Description: tesseroxide in place of libtesseract (C API only: tesseract/capi.h)
URL: https://github.com/cafercangundogdu/tesseroxide
Version: 5.5.4
Libs: -L\${libdir} -ltesseract
Libs.private: $LIBS_PRIVATE
Cflags: -I\${includedir}
EOF
fi
echo "installed libtesseroxide_c $VERSION to $D (compat layout: $COMPAT)"
