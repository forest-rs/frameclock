#!/usr/bin/env bash
# Copyright 2026 the Frameclock Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

# Local verification. No publishing, Git changes or toolchain installation.
set -euo pipefail
cd "$(dirname "$0")/.."

portable=(-p frameclock -p mediaclock -p frameclock_web -p frameclock_footfall)
case "$(uname -s)" in
    Darwin) native=(-p frameclock_apple) ;;
    Linux) native=(-p frameclock_wayland -p frameclock_x11) ;;
    MINGW*|MSYS*) native=(-p frameclock_windows) ;;
    *) echo "Unsupported host" >&2; exit 2 ;;
esac

check_workspace() {
    local packages=("${portable[@]}" "${native[@]}" -p frameclock_android -p frameclock_vulkan
        -p platform_timing_probe -p frameclock_simulated -p frameclock_winit -p winit_paced_redraw -p frameclock_wgpu -p wgpu_paced_redraw)
    cargo fmt --all --check
    # Cargo's unpacked archives in target/package contain normalized TOML.
    taplo fmt --check --diff Cargo.toml .*.toml .cargo/*.toml */Cargo.toml examples/*/Cargo.toml
    typos
    bash .github/copyright.sh
    cargo clippy --locked "${packages[@]}" --all-features --all-targets -- -D warnings
    cargo test --locked "${packages[@]}" --all-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked "${packages[@]}" --all-features --no-deps
    cargo +1.88 check --locked "${portable[@]}" "${native[@]}" --all-features
    cargo run --locked -p frameclock_simulated
    cargo run --locked -p frameclock_simulated --bin pacing
    cargo run --locked -p platform_timing_probe
}

check_bevy() {
    local manifest=bevy_frameclock/Cargo.toml
    cargo fmt --manifest-path "$manifest" --check
    cargo test --manifest-path "$manifest" --locked --no-default-features
    cargo clippy --manifest-path "$manifest" --locked --all-targets -- -D warnings
    cargo test --manifest-path "$manifest" --locked
    RUSTDOCFLAGS="-D warnings" cargo doc --manifest-path "$manifest" --locked --no-deps
}

check_bevy_render() {
    local manifest=bevy_frameclock/Cargo.toml
    cargo fmt --manifest-path "$manifest" --all --check
    cargo clippy --manifest-path bevy_frameclock/demo/Cargo.toml --locked --all-targets -- -D warnings
    cargo clippy --manifest-path "$manifest" --locked --all-features --all-targets -- -D warnings
    cargo test --manifest-path "$manifest" --locked --all-features
    RUSTDOCFLAGS="-D warnings" cargo doc --manifest-path "$manifest" --locked --all-features --no-deps
}

check_cross() {
    local clocks=("${portable[@]}" -p frameclock_android -p frameclock_vulkan)
    for target in x86_64-unknown-none wasm32-unknown-unknown; do
        cargo clippy --locked "${clocks[@]}" --no-default-features --target "$target" -- -D warnings
    done
    cargo clippy --locked -p platform_timing_probe --target aarch64-linux-android -- -D warnings
    cargo clippy --locked -p frameclock_apple --all-features --target aarch64-apple-ios -- -D warnings
    cargo clippy --locked -p frameclock_windows --all-targets --target x86_64-pc-windows-msvc -- -D warnings
    cargo clippy --locked -p frameclock_wayland -p frameclock_x11 --all-targets --target x86_64-unknown-linux-gnu -- -D warnings
}

check_packages() {
    # Include the core in each batch so Cargo can verify unpublished siblings.
    cargo package --locked --all-features "${portable[@]}" "${native[@]}"
    cargo package --locked -p frameclock -p frameclock_x11 -p frameclock_wayland --target x86_64-unknown-linux-gnu
    cargo package --locked -p frameclock -p frameclock_windows --target x86_64-pc-windows-msvc
    cargo package --locked -p frameclock -p frameclock_web --target wasm32-unknown-unknown
}

capture_pacing() {
    if [[ "$(uname -s)" != Darwin ]]; then
        echo "The live MoltenVK capture requires macOS." >&2
        exit 2
    fi
    mkdir -p target
    local capture
    capture="$(mktemp -d target/pacing.XXXXXXXX)"
    echo "Saving the log and Footfall capture in $capture"
    FRAMECLOCK_CAPTURE="$capture/run.ffcap" cargo run --locked -p platform_timing_probe --bin moltenvk 2>&1 | tee "$capture/run.log"
}

if [[ $# -eq 0 ]]; then set -- host; fi
for check in "$@"; do
    case "$check" in
        host) check_workspace ;;
        bevy) check_bevy ;;
        bevy-render) check_bevy_render ;;
        cross) check_cross ;;
        package) check_packages ;;
        live) capture_pacing ;;
        *) echo "Usage: $0 [host] [bevy] [bevy-render] [cross] [package] [live]" >&2; exit 2 ;;
    esac
done
