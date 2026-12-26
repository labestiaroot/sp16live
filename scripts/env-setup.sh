#!/usr/bin/env bash
# Repeatable Antigravity Cloud Remote Agent /env-setup script for labestiaroot/sp16live.
# Installs ARMv7 hard-float cross-compilation, QEMU user-mode emulation, Rust stable,
# and workspace QA/coverage/mutation tooling on Ubuntu/Debian sandboxes.
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive

if [ "$(id -u)" -eq 0 ]; then
  SUDO=""
elif command -v sudo >/dev/null 2>&1; then
  SUDO="sudo"
else
  echo "env-setup: root privileges or sudo required to install system packages" >&2
  exit 1
fi

echo "== [1/5] Installing Ubuntu/Debian cross-build and QEMU dependencies =="
${SUDO} apt-get update
${SUDO} apt-get install -y --no-install-recommends \
  binutils-arm-linux-gnueabihf \
  build-essential \
  ca-certificates \
  curl \
  gcc-arm-linux-gnueabihf \
  git \
  libc6-dev-armhf-cross \
  pkg-config \
  python3 \
  qemu-user \
  shellcheck \
  unzip \
  zip

echo "== [2/5] Ensuring rustup and stable toolchain =="
if ! command -v rustup >/dev/null 2>&1; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --default-toolchain stable --profile default
fi

if [ -f "${HOME}/.cargo/env" ]; then
  # shellcheck disable=SC1091
  . "${HOME}/.cargo/env"
fi

export PATH="${HOME}/.cargo/bin:${PATH}"

rustup toolchain install stable --profile default --no-self-update
rustup default stable
rustup component add rustfmt clippy llvm-tools-preview --toolchain stable
rustup target add armv7-unknown-linux-gnueabihf --toolchain stable

echo "== [3/5] Installing Cargo QA, coverage, mutation, and caching tools =="
ensure_cargo_tool() {
  local bin_name="$1"
  local crate_name="$2"
  if command -v "${bin_name}" >/dev/null 2>&1; then
    echo "already installed: ${bin_name}"
  else
    cargo install --locked "${crate_name}"
  fi
}

ensure_cargo_tool "cargo-nextest" "cargo-nextest"
ensure_cargo_tool "cargo-llvm-cov" "cargo-llvm-cov"
ensure_cargo_tool "cargo-mutants" "cargo-mutants"
ensure_cargo_tool "cargo-deny" "cargo-deny"
ensure_cargo_tool "sccache" "sccache"

echo "== [4/5] Configuring sccache environment defaults =="
if [ -n "${GITHUB_ENV:-}" ]; then
  echo "RUSTC_WRAPPER=sccache" >> "${GITHUB_ENV}"
fi

echo "== [5/5] Verification summary =="
printf '  rustc:                  %s\n' "$(rustc --version)"
printf '  cargo:                  %s\n' "$(cargo --version)"
printf '  rustfmt:                %s\n' "$(rustfmt --version)"
printf '  clippy:                 %s\n' "$(cargo clippy --version)"
printf '  arm-linux-gnueabihf-gcc:%s\n' " $(arm-linux-gnueabihf-gcc --version | head -n 1)"
printf '  qemu-arm:               %s\n' "$(qemu-arm --version | head -n 1)"
printf '  cargo-nextest:          %s\n' "$(cargo nextest --version | head -n 1)"
printf '  cargo-llvm-cov:         %s\n' "$(cargo llvm-cov --version)"
printf '  cargo-mutants:          %s\n' "$(cargo mutants --version)"
printf '  cargo-deny:             %s\n' "$(cargo deny --version)"
printf '  sccache:                %s\n' "$(sccache --version)"
echo "env-setup: READY"
