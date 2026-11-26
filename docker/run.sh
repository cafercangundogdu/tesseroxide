#!/usr/bin/env bash
# Runs the Linux reference container: the repo is mounted at /work, the reference root at /ref.
# Usage: docker/run.sh [ref_suite steps...]      (e.g. docker/run.sh tools dumps)
#           docker/run.sh --shell                       (interactive shell)
# Env:
#   REF_HOST   ref/ directory on the host   (default: ref/ searched upwards from the repo root)
#   PLATFORM   docker platform              (default: native; e.g. linux/amd64)
#   IMAGE      image name                   (default: tesseroxide-ref:linux-<arch>)
# Rust build output and the cargo registry cache are kept in named docker volumes (they do not clash with macOS target/).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
find_ref() {
  local d=$REPO
  while [ "$d" != "/" ]; do
    [ -d "$d/../ref/tessdata" ] && {
      (cd "$d/../ref" && pwd)
      return
    }
    d=$(dirname "$d")
  done
  echo "ERROR: ref/ not found (set REF_HOST)" >&2
  exit 1
}
REF_HOST=${REF_HOST:-$(find_ref)}
PLATFORM=${PLATFORM:-}
case "${PLATFORM:-$(uname -m)}" in *amd64* | *x86_64*) A=x86_64 ;; *) A=arm64 ;; esac
IMAGE=${IMAGE:-tesseroxide-ref:linux-$A}
PARGS=()
[ -n "$PLATFORM" ] && PARGS=(--platform "$PLATFORM")
if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  docker build ${PARGS[@]+"${PARGS[@]}"} -t "$IMAGE" "$HERE"
fi
TTY=(-i)
[ -t 0 ] && TTY=(-it)
COMMON=(--rm --cpus "${CPUS:-4}" ${PARGS[@]+"${PARGS[@]}"} -v "$REPO:/work" -v "$REF_HOST:/ref"
  -v "tesseroxide-target-linux-$A:/cargo-target" -v "tesseroxide-registry-linux-$A:/opt/cargo/registry"
  -e CARGO_TARGET_DIR=/cargo-target -e REF=/ref -e PLAT="linux-$A" -w /work)
if [ "${1:-}" = "--shell" ]; then
  exec docker run ${TTY[@]+"${TTY[@]}"} "${COMMON[@]}" "$IMAGE" bash
fi
exec nice docker run "${COMMON[@]}" "$IMAGE" bash /work/docker/ref_suite.sh "$@"
