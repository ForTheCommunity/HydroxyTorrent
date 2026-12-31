import 'package:flutter/foundation.dart';
import 'package:ftc_updates/ftc_updates.dart';
import 'package:hydroxy_cui/models/models.dart';

enum BackendConnectionState {
  connecting,
  connected,
  disconnected,
}

/// Abstract backend interface decoupling Hydroxy UI widgets and blocs from
/// the underlying transport (HTTP REST for `hydroxy_rc`, Rust FFI for `hydroxide`).
abstract class HydroxyBackend {
  /// Display name shown in the top bar / app bar.
  String get appTitle => 'HydroxyTorrent';

  /// Subtitle shown in the mobile navigation drawer header.
  String get appSubtitle => 'BitTorrent Client';

  /// Fallback application version if Flutter's `version.json` asset is unavailable.
  String get appVersion => '0.1.0-beta.6';

  /// Configuration for `ftc_updates` (community announcements & app update checks).
  CosmicConfig? get cosmicConfig => null;

  /// Label prefix for process memory usage (e.g. 'Daemon' vs 'App').
  String get processMemoryLabel => 'App';

  /// Helper text displayed when no torrents have been added yet.
  String get emptyTorrentsMessage =>
      'Add a .torrent file or magnet link to start downloading.';

  /// Status text displayed while connecting to the backend / starting the engine.
  String get connectingMessage => 'Starting engine...';

  /// Whether this client uses remote session authentication (shows Logout button).
  bool get supportsLogout => false;

  /// Whether this client supports switching between multiple saved accounts
  /// without revoking the current session token on the server.
  bool get supportsSwitchAccount => false;

  /// Whether this client supports adding `.torrent` files directly through the UI.
  bool get supportsAddTorrent => false;

  /// Whether this client supports adding Magnet URIs (BEP 0009).
  bool get supportsMagnet => false;

  /// Whether this client supports creating and deleting categories via the UI.
  bool get supportsCategoryManagement => false;

  /// Custom label for the shutdown / quit button.
  String get shutdownLabel => 'Shutdown';

  /// Title for the shutdown / quit confirmation dialog.
  String get shutdownDialogTitle => 'Shutdown Daemon';

  /// Body text for the shutdown / quit confirmation dialog.
  String get shutdownDialogMessage =>
      'Are you sure you want to shut down the HydroxyTorrent daemon?\n\n'
      'All active torrent downloads, seeding, and connections will be terminated.';

  /// Whether the backend is ready to accept queries (e.g. authenticated or engine initialized).
  bool get isReady;

  /// Live connection/engine state notifier used by status bars.
  ValueListenable<BackendConnectionState> get connectionStateNotifier;

  // ---------------------------------------------------------------------------
  // Queries
  // ---------------------------------------------------------------------------

  Future<List<TorrentStructure>> getTorrents();

  Future<List<StorageTargetModel>> getStorages();

  Future<TorrentDetailApiItem> getTorrentDetail({required String infoHash});

  Future<SystemStatsModel> getSystemStats();

  Future<String> getMajorLogs();

  Future<List<String>> getMinorLogs({required String subId});

  Future<void> unsubscribeMinorLogs({required String subId});

  // ---------------------------------------------------------------------------
  // Torrent Actions
  // ---------------------------------------------------------------------------

  Future<bool> pauseTorrent({required String infoHash});

  Future<bool> resumeTorrent({required String infoHash});

  Future<bool> recheckTorrent({required String infoHash});

  Future<bool> reannounceTorrent({required String infoHash});

  Future<bool> setSequentialDownload({
    required String infoHash,
    required bool sequential,
  });

  /// Enables or disables BEP 0016 superseeding (initial seeding) mode.
  Future<bool> setSuperSeeding({
    required String infoHash,
    required bool superSeeding,
  });

  /// Updates per-torrent bandwidth & peer limits (`0` = unlimited / inherit global default).
  Future<bool> setTorrentLimits({
    required String infoHash,
    required int maxDownloadSpeedKbps,
    required int maxUploadSpeedKbps,
    required int maxPeers,
  }) async =>
      false;

  /// Updates per-file download priorities (`0 = Skip`, `1 = Normal`, `2 = High`, `3 = Maximum`).
  Future<bool> setFilePriorities({
    required String infoHash,
    required Map<int, int> priorities,
  }) async =>
      false;

  Future<bool> removeTorrent({
    required String infoHash,
    bool deleteFiles = false,
  });

  /// Adds a `.torrent` file from raw bytes into the specified storage & category.
  Future<String?> addTorrentBytes({
    required String fileName,
    required Uint8List bytes,
    String storage = 'default',
    String category = 'Uncategorized',
    bool sequential = false,
    List<int>? filePriorities,
  }) async {
    return 'Adding torrents is not supported by this backend.';
  }

  /// Adds a `.torrent` file from a local filesystem path into the specified storage & category.
  Future<String?> addTorrentFile({
    required String filePath,
    String storage = 'default',
    String category = 'Uncategorized',
    bool sequential = false,
  }) async {
    return 'Adding torrents is not supported by this backend.';
  }

  /// Fetches BEP 0009 metadata for a single Magnet URI without starting piece downloads,
  /// returning synthesized `.torrent` bytes or an error message.
  Future<({Uint8List? bytes, String? error})> fetchMagnetMetadata({
    required String magnetUri,
    int timeoutSecs = 30,
  }) async {
    return (
      bytes: null,
      error: 'Fetching magnet metadata is not supported by this backend.',
    );
  }

  /// Adds one or more Magnet URIs (BEP 0009) into the specified storage & category.
  /// Returns `null` on success, or an error message string on failure.
  Future<String?> addMagnet({
    required String magnetUri,
    String storage = 'default',
    required String category,
    bool sequential = false,
  }) async {
    return 'Adding magnet links is not supported by this backend.';
  }

  /// Creates a category (or nested subcategory) in the specified storage target.
  /// Returns `null` on success, or an error message string on failure.
  Future<String?> createCategory({
    required String storage,
    required String category,
  }) async {
    return 'Category management is not supported by this backend.';
  }

  /// Deletes a category (and optionally its torrents/files) from the specified storage target.
  /// Returns `null` on success, or an error message string on failure.
  Future<String?> deleteCategory({
    required String storage,
    required String category,
    bool removeTorrents = true,
    bool deleteFiles = false,
  }) async {
    return 'Category management is not supported by this backend.';
  }

  // ---------------------------------------------------------------------------
  // Lifecycle / Session Actions
  // ---------------------------------------------------------------------------

  Future<void> switchAccount() async {}

  Future<void> logout() async {}

  Future<bool> shutdown();

  String formatError(Object error) => error.toString();
}
