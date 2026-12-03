# HydroxyTorrent

**HydroxyTorrent** is a high-performance, modular BitTorrent client and background daemon written in **Rust** (Tokio async runtime) paired with a reactive remote controller and Web UI built with **Flutter** (Mobile, Web & Desktop).


---

## Table of Contents

- [Disclaimer](#disclaimer)
- [Project Folder Structure](#project-structure)
- [BEP (BitTorrent Enhancement Proposal) Support](#bep-bittorrent-enhancement-proposal-support)
  - [Implemented BEPs](#implemented-beps)
  - [Not Implemented / Planned (TODO) BEPs](#not-implemented--planned-todo-beps)
- [License](#license)

---

## Disclaimer

> **⚠️ Warning: This software is under active development.**
>
> HydroxyTorrent is not stable yet. Components are actively being refined.

---

## BEP (BitTorrent Enhancement Proposal) Support

### Implemented BEPs

| BEP | Title |
|:---|:---|
| **[BEP 0003](https://www.bittorrent.org/beps/bep_0003.html)** | The BitTorrent Protocol Specification |
| **[BEP 0005](https://www.bittorrent.org/beps/bep_0005.html)** | DHT Protocol (Distributed Hash Table) |
| **[BEP 0006](https://www.bittorrent.org/beps/bep_0006.html)** | Fast Extension |
| **[BEP 0007](https://www.bittorrent.org/beps/bep_0007.html)** | IPv6 Tracker Extension |
| **[BEP 0010](https://www.bittorrent.org/beps/bep_0010.html)** | Extension Protocol |
| **[BEP 0011](https://www.bittorrent.org/beps/bep_0011.html)** | Peer Exchange (PEX) |
| **[BEP 0012](https://www.bittorrent.org/beps/bep_0012.html)** | Multitracker Metadata Extension |
| **[BEP 0014](https://www.bittorrent.org/beps/bep_0014.html)** | Local Peer/Service Discovery (LPD / LSD) |
| **[BEP 0015](https://www.bittorrent.org/beps/bep_0015.html)** | UDP Tracker Protocol |
| **[BEP 0019](https://www.bittorrent.org/beps/bep_0019.html)** | WebSeed - HTTP/FTP Seeding (GetRight-style) |
| **[BEP 0020](https://www.bittorrent.org/beps/bep_0020.html)** | Peer ID Conventions |
| **[BEP 0023](https://www.bittorrent.org/beps/bep_0023.html)** | Compact Peer List Format |
| **[BEP 0027](https://www.bittorrent.org/beps/bep_0027.html)** | Private Torrents |
| **[BEP 0032](https://www.bittorrent.org/beps/bep_0032.html)** | IPv6 Extension for DHT |
| **[BEP 0048](https://www.bittorrent.org/beps/bep_0048.html)** | Tracker Protocol Extension: Scrape |
| **WebSocket Trackers** | WebTorrent Tracker Extension |

---

### Not Implemented / Planned (TODO) BEPs

The following BEPs are planned or currently in research for future releases:

| BEP | Title |
|:---|:---|
| **[BEP 0009](https://www.bittorrent.org/beps/bep_0009.html)** | Extension for Peers to Send Metadata Files |
| **[BEP 0029](https://www.bittorrent.org/beps/bep_0029.html)** | Micro Transport Protocol (uTP) |
| **[BEP 0052](https://www.bittorrent.org/beps/bep_0052.html)** | BitTorrent v2 |
| **[BEP 0055](https://www.bittorrent.org/beps/bep_0055.html)** | Holepunching Extension |

---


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
