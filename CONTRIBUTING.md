# Contributing to HydroxyTorrent

Thank you for your interest in contributing to **HydroxyTorrent**! This repository is a pure-Rust monorepo containing the BitTorrent engine, standalone clients, remote controllers, and shared Rune UI library.

---

## Workspace Components

| Component | Path | Description | Guide |
| :--- | :--- | :--- | :--- |
| **Hydroxide** | `hydroxy_clients/hydroxide` | Standalone GUI BitTorrent client (Linux, Windows, macOS, Android) with embedded engine | — |
| **Hydroxy Daemon** | `hydroxy_clients/hydroxy_daemon` | Headless BitTorrent background daemon with HTTP/SSE API & Web UI hosting | [hydroxy_clients/hydroxy_daemon/CONTRIBUTING.md](./hydroxy_clients/hydroxy_daemon/CONTRIBUTING.md) |
| **Hydroxy RC** | `hydroxy_controllers/hydroxy_rc` | Remote controller GUI & WebAssembly Web UI for `hydroxy_daemon` | — |
| **Hydroxy RC TUI** | `hydroxy_controllers/hydroxy_rc_tui` | Terminal UI (Ratatui) remote controller for `hydroxy_daemon` | [hydroxy_controllers/hydroxy_rc_tui/CONTRIBUTING.md](./hydroxy_controllers/hydroxy_rc_tui/CONTRIBUTING.md) |
| **Hydroxy CUI** | `hydroxy_cui/` (`hydroxy_ui_core`, `hydroxy_ui`) | Shared UI models/backend layer and Rune UI views used by Hydroxide & Hydroxy RC | — |
| **Hydroxy Core** | `hydroxy_core/*` | Core BitTorrent engine and protocol crates (bencode, tracker, DHT, PWP, storage, etc.) | [hydroxy_core/CONTRIBUTING.md](./hydroxy_core/CONTRIBUTING.md) |

---

## General Development Setup

### 1. Fork & Clone

```bash
git clone https://gitlab.com/<Your_Username>/Hydroxy_Torrent.git
cd Hydroxy_Torrent
```

### 2. Prerequisites

- **Rust & Cargo (Edition 2024):** Install via [rustup](https://rustup.rs/).
- **Just** *(recommended command runner)*: Install via [just](https://github.com/casey/just#installation).
- **WebAssembly Web UI** *(optional)*:
  ```bash
  rustup target add wasm32-unknown-unknown
  cargo install wasm-bindgen-cli --version 0.2.129 --locked
  ```
- **Android APKs** *(optional)*: Android SDK (`ANDROID_HOME`), Android NDK, `kotlinc`, JDK 17+, and Rust Android targets:
  ```bash
  rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
  ```

---

## Root Workspace Commands (`just`)

```bash
# List all available root recipes
just --list

# Run cargo check & clippy across the Rust workspace
just c

# Run all Rust workspace tests
just t

# Run UI unit tests only (hydroxy_ui_core + hydroxy_ui)
just test-ui

# Format all Rust code
just f

# Run desktop GUI apps
just hydroxide
just rc

# Build the WebAssembly Web UI bundle (served by hydroxy_daemon)
just web

# Build Android APKs (arm64-v8a, armeabi-v7a, x86_64, or universal)
just android-hydroxide arm64-v8a
just android-rc arm64-v8a

# Build Linux Flatpak bundles (offline sandboxed via flatpak-builder)
just flatpak-hydroxide
just flatpak-rc

# Install hydroxy_daemon, hydroxy_rc_tui, and build the hydroxy_rc Web UI
just install

# Clean Cargo build artifacts
just clean
```

---

## Versioning

All workspace crate versions are centralized in `[workspace.package]` inside the root [Cargo.toml](./Cargo.toml). Android APK builds, Windows installers, and macOS `.app` bundles automatically read the version from root `Cargo.toml`.

---

## Submitting Changes

1. Create a feature or fix branch (e.g., `git checkout -b fix/my-fix`).
2. Make sure checks pass (`just c`, `just t`, `just f`).
3. Open a Merge Request on [GitLab](https://gitlab.com/ForTheCommunity/Hydroxy_Torrent/-/merge_requests).

---

## Community & License

- **Issues & Feature Requests:** [GitLab Issues](https://gitlab.com/ForTheCommunity/Hydroxy_Torrent/-/issues)
- **Matrix Chat Space:** [`#HydroxyTorrent:matrix.org`](https://matrix.to/#/#HydroxyTorrent:matrix.org)
- **License:** This project is released into the public domain under **The Unlicense** (see [UNLICENSE](./UNLICENSE)). By contributing, you agree that your contributions are released under the same terms.
