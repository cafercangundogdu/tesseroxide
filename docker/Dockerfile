# Linux reference environment: Leptonica 1.87.0 + Tesseract 5.5.4 built from source with the
# distribution's default GCC/libstdc++ and default flags (cmake Release), plus the Rust toolchain.
#
# Purpose: compare tesseroxide bit-exact against the Tesseract "a user/distribution would build on
# this platform". Therefore the build flags are NOT TOUCHED: on aarch64 GCC with the default
# -ffp-contract=fast may fuse different expressions into FMA than clang; this difference is
# mirrored in tesseroxide as a platform policy (src/act.rs `Site`/`fused`, src/cxxsort.rs).
#
# Build (from the repository root):
#   docker build -t tesseroxide-ref:linux-arm64 docker/
#   (native linux/arm64 on Apple Silicon; --platform linux/amd64 for x86_64)
# The GitHub ubuntu-26.04 x86_64 runner (GCC 15 from the amd64v3 package variant, default -march=x86-64-v3):
#   docker build --platform linux/amd64 --build-arg BASE=ubuntu:26.04 --build-arg APT_VARIANT=amd64v3 \
#     --build-arg ROSETTA_TAR=1 -t tesseroxide-ref:linux-x86_64-v3 docker/
#   (ROSETTA_TAR=1: under Apple's Rosetta, GNU tar 1.35 of 26.04 fails with "Cannot mkdir: Function not
#   implemented" on nested directories; bsdtar is used instead. Not needed on real x86_64 or arm64.)
# Run: docker/run.sh  (mounts the repo as /work and the ref/ directory as /ref; steps in docker/ref_suite.sh)
ARG BASE=ubuntu:24.04
FROM ${BASE}

ARG LEPT_VERSION=1.87.0
ARG TESS_VERSION=5.5.4
ARG RUST_VERSION=1.94.0
ARG OPJ_VERSION=2.5.4
ARG JOBS=4
ARG APT_VARIANT=
ARG ROSETTA_TAR=0

ENV DEBIAN_FRONTEND=noninteractive
RUN if [ -n "$APT_VARIANT" ]; then echo "APT::Architecture-Variants \"$APT_VARIANT\";" > /etc/apt/apt.conf.d/99-variants; fi
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential cmake pkg-config git curl ca-certificates xz-utils \
      libpng-dev libjpeg-dev libtiff-dev zlib1g-dev libwebp-dev libgif-dev libtiff-tools \
      libarchive-dev libcurl4-openssl-dev \
      python3 python3-pil python3-numpy fonts-dejavu-core binutils file \
    && rm -rf /var/lib/apt/lists/*

# Leptonica (-> /usr/local, shared) + Tesseract (source /opt/tesseract, static library with the
# internal API in /opt/tess-build; for harness/build.sh). Same script as CI: docker/build_tesseract.sh
COPY build_tesseract.sh /opt/build_tesseract.sh
RUN if [ "$ROSETTA_TAR" = 1 ]; then apt-get update && apt-get install -y --no-install-recommends libarchive-tools \
      && ln -sf /usr/bin/bsdtar /usr/local/bin/tar && rm -rf /var/lib/apt/lists/*; fi
# python3-pil pulls in the distribution's libopenjp2 2.5.0; make the source-built 2.5.4 (/usr/local/lib) be found first
RUN echo /usr/local/lib > /etc/ld.so.conf.d/00-usr-local.conf
RUN LEPT_PREFIX=/usr/local LEPT_VERSION=${LEPT_VERSION} TESS_VERSION=${TESS_VERSION} OPJ_VERSION=${OPJ_VERSION} JOBS=${JOBS} \
      bash /opt/build_tesseract.sh /opt \
    && ldconfig && rm -rf /opt/leptonica-${LEPT_VERSION} /opt/openjpeg-${OPJ_VERSION}

# Rust (pinned version; same as the macOS development environment)
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain ${RUST_VERSION} \
      -c clippy -c rustfmt \
    && rustc --version && cargo --version

ENV TESS_SRC=/opt/tesseract TESS_BUILD=/opt/tess-build PATH=/opt/tess-build/bin:$PATH
RUN { echo "leptonica ${LEPT_VERSION}"; echo "openjpeg ${OPJ_VERSION} (distribution flags)"; echo "tesseract ${TESS_VERSION}"; g++ --version | head -1; \
      gcc -Q --help=target | grep -E '^ +-march=' | tr -s ' \t' ' '; \
      ldd --version | head -1; rustc --version; uname -m; } > /opt/ref-env.txt && cat /opt/ref-env.txt
WORKDIR /work
