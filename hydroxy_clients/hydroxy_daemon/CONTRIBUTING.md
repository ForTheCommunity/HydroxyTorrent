# Contributing to Hydroxy Daemon

Hydroxy Daemon (`hydroxy_clients/hydroxy_daemon`) is the lightweight, headless BitTorrent background daemon written in **Rust** (Tokio + Axum).

---

## Development Setup

1. Install [Rust](https://www.rust-lang.org/tools/install).
2. Install [Just](https://just.systems) (optional).
3. Run the daemon in foreground mode for live terminal logs:
   ```bash
   cargo run -p hydroxy_daemon -- --foreground
   ```
4. Or run in background daemon mode (prints config path, ports, generated credentials on first run, and background PID):
   ```bash
   cargo run -p hydroxy_daemon
   ```

## Installing Locally
Inside `hydroxy_clients/hydroxy_daemon`:
```bash
just install
# equivalent to: cargo install --path .
```

## Checks & Tests
From the repository root:
```bash
cargo check -p hydroxy_daemon
cargo clippy -p hydroxy_daemon
cargo test -p hydroxy_daemon
cargo fmt --check
```

## Web UI Integration
When `web_ui_enabled = true` in `hydroxy_config.toml`:
- In local development, the daemon automatically serves `target/hydroxy_rc_web_ui/` (built via `just web`) if present, falling back to `hydroxy_controllers/hydroxy_rc/build/web/`.
- In production installs, if `<data_dir>/web_ui/index.html` is missing, `hydroxy_daemon` automatically downloads `hydroxy_rc_web_ui.tar.gz` from GitHub Releases and extracts it into `<data_dir>/web_ui/`.
