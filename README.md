<p align="left">
  <img src="assets/logo/hydroxy_torrent_logo.svg" alt="HydroxyTorrent Logo" width="128" />
</p>

# HydroxyTorrent

**Hydroxy Torrent** is a universal, cross-platform BitTorrent client and protocol implementation.

---

## Table of Contents

- [Available Binaries & Downloads](#available-binaries--downloads)
- [Project Folder Structure](#project-structure)
- [BEP (BitTorrent Enhancement Proposal) Support](#bep-bittorrent-enhancement-proposal-support)
  - [Implemented BEPs](#implemented-beps)
  - [Not Implemented / Planned (TODO) BEPs](#not-implemented--planned-todo-beps)
- [License](#license)

---
---

## Available Binaries & Downloads

All binaries are published on **[GitHub Releases](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest)**. Verify downloads using **[`SHA256SUMS.txt`](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/SHA256SUMS.txt)**.

### Hydroxide (Standalone GUI Client)
All-in-one BitTorrent client with built-in Rust engine.

| Platform | Available Formats |
| :--- | :--- |
| **Linux (`x86_64`)** | [Flatpak (`.flatpak`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_x86_64.flatpak) · [AppImage (`.AppImage`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_x86_64_linux.AppImage) · [Tarball (`.tar.gz`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_x86_64_linux.tar.gz) |
| **Windows (`x86_64`)** | [Installer (`.exe`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_x86_64_windows_setup.exe) |
| **macOS (Universal)** | [Disk Image (`.dmg`, Apple Silicon & Intel)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_universal_macos.dmg) |
| **Android** | [Universal APK](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_universal.apk) · [`arm64-v8a`](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_arm64-v8a.apk) · [`armeabi-v7a`](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_armeabi-v7a.apk) · [`x86_64`](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_torrent_x86_64.apk) |

### Hydroxy Daemon (Headless Background Server)
Lightweight BitTorrent daemon for servers and desktops. Automatically downloads the Web UI when `web_ui_enabled = true`.

| Platform | Available Formats |
| :--- | :--- |
| **Linux (`x86_64`)** | [Binary (`.tar.gz`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_daemon_x86_64_linux.tar.gz) |
| **Windows (`x86_64`)** | [Binary (`.zip`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_daemon_x86_64_windows.zip) |
| **macOS** | [Apple Silicon (`aarch64`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_daemon_aarch64_macos.tar.gz) · [Intel (`x86_64`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_daemon_x86_64_macos.tar.gz) |

### Hydroxy RC (Remote GUI Controller & Web UI)
Control a running Hydroxy Daemon remotely from desktop, mobile, or browser.

| Platform | Available Formats |
| :--- | :--- |
| **Linux (`x86_64`)** | [Flatpak (`.flatpak`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_x86_64.flatpak) · [AppImage (`.AppImage`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_x86_64_linux.AppImage) · [Tarball (`.tar.gz`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_x86_64_linux.tar.gz) |
| **Windows (`x86_64`)** | [Installer (`.exe`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_x86_64_windows_setup.exe) |
| **macOS (Universal)** | [Disk Image (`.dmg`, Apple Silicon & Intel)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_universal_macos.dmg) |
| **Android** | [Universal APK](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_universal.apk) · [`arm64-v8a`](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_arm64-v8a.apk) · [`armeabi-v7a`](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_armeabi-v7a.apk) · [`x86_64`](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_x86_64.apk) |
| **Web** | [Web UI Bundle (`.tar.gz`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_web_ui.tar.gz) |

### Hydroxy RC TUI (Terminal Remote Controller)
Fast, keyboard-driven terminal interface for controlling a Hydroxy Daemon locally or over SSH.

| Platform | Available Formats |
| :--- | :--- |
| **Linux (`x86_64`)** | [Binary (`.tar.gz`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_tui_x86_64_linux.tar.gz) |
| **Windows (`x86_64`)** | [Binary (`.zip`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_tui_x86_64_windows.zip) |
| **macOS** | [Apple Silicon (`aarch64`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_tui_aarch64_macos.tar.gz) · [Intel (`x86_64`)](https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/latest/download/hydroxy_rc_tui_x86_64_macos.tar.gz) |

---

## BEP (BitTorrent Enhancement Proposal) Support

### Implemented BEPs

| BEP | Title |
|:---|:---|
| **[BEP 0003](https://www.bittorrent.org/beps/bep_0003.html)** | The BitTorrent Protocol Specification |
| **[BEP 0005](https://www.bittorrent.org/beps/bep_0005.html)** | DHT Protocol (Distributed Hash Table) |
| **[BEP 0006](https://www.bittorrent.org/beps/bep_0006.html)** | Fast Extension |
| **[BEP 0007](https://www.bittorrent.org/beps/bep_0007.html)** | IPv6 Tracker Extension |
| **[BEP 0009](https://www.bittorrent.org/beps/bep_0009.html)** | Extension for Peers to Send Metadata Files |
| **[BEP 0010](https://www.bittorrent.org/beps/bep_0010.html)** | Extension Protocol |
| **[BEP 0011](https://www.bittorrent.org/beps/bep_0011.html)** | Peer Exchange (PEX) |
| **[BEP 0012](https://www.bittorrent.org/beps/bep_0012.html)** | Multitracker Metadata Extension |
| **[BEP 0014](https://www.bittorrent.org/beps/bep_0014.html)** | Local Peer/Service Discovery (LPD / LSD) |
| **[BEP 0015](https://www.bittorrent.org/beps/bep_0015.html)** | UDP Tracker Protocol |
| **[BEP 0019](https://www.bittorrent.org/beps/bep_0019.html)** | WebSeed - HTTP/FTP Seeding (GetRight-style) |
| **[BEP 0020](https://www.bittorrent.org/beps/bep_0020.html)** | Peer ID Conventions |
| **[BEP 0021](https://www.bittorrent.org/beps/bep_0021.html)** | Extension for partial seeds |
| **[BEP 0023](https://www.bittorrent.org/beps/bep_0023.html)** | Compact Peer List Format |
| **[BEP 0024](https://www.bittorrent.org/beps/bep_0024.html)** | Tracker Returns External IP |
| **[BEP 0027](https://www.bittorrent.org/beps/bep_0027.html)** | Private Torrents |
| **[BEP 0032](https://www.bittorrent.org/beps/bep_0032.html)** | IPv6 Extension for DHT |
| **[BEP 0040](https://www.bittorrent.org/beps/bep_0040.html)** | Canonical Peer Priority |
| **[BEP 0042](https://www.bittorrent.org/beps/bep_0042.html)** | DHT Security extension |
| **[BEP 0043](https://www.bittorrent.org/beps/bep_0043.html)** | Read-only DHT Nodes |
| **[BEP 0047](https://www.bittorrent.org/beps/bep_0047.html)** | Padding Files & Extended File Attributes |
| **[BEP 0048](https://www.bittorrent.org/beps/bep_0048.html)** | Tracker Protocol Extension: Scrape |
| **[BEP 0053](https://www.bittorrent.org/beps/bep_0053.html)** | Magnet URI Extension |
| **WebSocket Trackers** | WebTorrent Tracker Extension |

---

### Not Implemented / Planned (TODO) BEPs

The following BEPs are planned or currently in research for future releases:

| BEP | Title | Task Assigned To |
|:---|:---|:---|
| **MSE / PE** | Message Stream Encryption / Protocol Encryption | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0016](https://www.bittorrent.org/beps/bep_0016.html)** | Superseeding | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0017](https://www.bittorrent.org/beps/bep_0017.html)** | HTTP Seeding (Hoffman-style) | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0029](https://www.bittorrent.org/beps/bep_0029.html)** | Micro Transport Protocol (uTP) | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0041](https://www.bittorrent.org/beps/bep_0041.html)** | UDP Tracker Protocol Extensions | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0044](https://www.bittorrent.org/beps/bep_0044.html)** | Storing Arbitrary Data in the DHT | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0045](https://www.bittorrent.org/beps/bep_0045.html)** | Multiple-address Operation for the BitTorrent DHT | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0051](https://www.bittorrent.org/beps/bep_0051.html)** | DHT Infohash Indexing | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0052](https://www.bittorrent.org/beps/bep_0052.html)** | BitTorrent v2 | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |
| **[BEP 0055](https://www.bittorrent.org/beps/bep_0055.html)** | Holepunching Extension | [ShaswotNepal](https://gitlab.com/ShaswotNepal) |

---

## Project Structure

```text
HydroxyTorrent
├── hydroxy_core            # BitTorrent Protocol Implementation
│
├── hydroxy_clients         # Hydroxy Torrent Clients
│   ├── hydroxy_daemon      # Headless background daemon for linux(servers).
│   └── hydroxide           # Standalone GUI client (Android, Windows & Linux)
│
├── hydroxy_controllers     # Remote Controllers for controlling Hydroxy Torrent Instance.
│   ├── hydroxy_rc          # Remote Web-UI & GUI Controllers for Android, Windows & Linux. 
│   └── hydroxy_rc_tui      # TUI remote controller
│
└── hydroxy_cui              # Common Flutter UI package used by both `Hydroxy Torrent (GUI)` & `Hydroxy Remote Controllers (GUI)`
```

---



## License

This project is released into the public domain under the **[Unlicense](https://unlicense.org)**. See the [UNLICENSE](./UNLICENSE) file for details.
