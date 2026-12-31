import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';
import 'package:hydroxy_torrent/backend/android_storage_channel.dart';
import 'package:hydroxy_torrent/src/rust/api/commands.dart' as rust_api;
import 'package:hydroxy_torrent/src/rust/api/lifecycle.dart' as rust_api;
import 'package:hydroxy_torrent/src/rust/api/queries.dart' as rust_api;
import 'package:hydroxy_torrent/src/rust/api/saf.dart' as rust_api;
import 'package:hydroxy_torrent/src/rust/api/types.dart' as rust_api;

class RustEngineBackend extends HydroxyBackend {
  final ValueNotifier<BackendConnectionState> _connectionState =
      ValueNotifier<BackendConnectionState>(BackendConnectionState.connecting);

  bool _initialized = false;
  StreamSubscription<rust_api.FrbSafRequest>? _safBridgeSub;

  @override
  String get appTitle => 'Hydroxide';

  @override
  String get appSubtitle => 'Standalone Client';

  @override
  late final CosmicConfig cosmicConfig = buildHydroxyCosmicConfig(
    appId: 'hydroxy_torrent',
    appName: appTitle,
    fallbackVersion: 'v$appVersion+6',
    flatpakId: 'io.gitlab.ForTheCommunity.hydroxy_torrent',
  );

  @override
  String get processMemoryLabel => 'App';

  @override
  bool get supportsLogout => false;

  @override
  bool get supportsAddTorrent => true;

  @override
  bool get supportsMagnet => true;

  // @override
  // bool get supportsResetStorage => Platform.isAndroid;

  // @override
  // Future<void> resetStorageLocation() async {
  //   await AndroidStorageChannel.clearSavedRootPath();
  // }

  @override
  String get shutdownLabel => 'Quit';

  @override
  String get shutdownDialogTitle => 'Quit Hydroxide';

  @override
  String get shutdownDialogMessage =>
      'Are you sure you want to quit Hydroxide?\n\n'
      'All active torrent transfers will save their progress and close cleanly.';

  @override
  bool get isReady => _initialized;

  @override
  ValueListenable<BackendConnectionState> get connectionStateNotifier =>
      _connectionState;

  Future<void> _handleSafRequest(
    String treeUri,
    rust_api.FrbSafRequest req,
  ) async {
    try {
      switch (req.op) {
        case 'open':
          final fd = await AndroidStorageChannel.openSafFile(
            treeUri: treeUri,
            relativePath: req.relativePath,
            write: req.write,
            create: req.create,
            truncate: req.truncate,
          );
          rust_api.completeSafRequest(
            requestId: req.requestId,
            fd: fd,
            boolResult: true,
            entries: const [],
          );
        case 'exists':
          final exists = await AndroidStorageChannel.safExists(
            treeUri: treeUri,
            relativePath: req.relativePath,
          );
          rust_api.completeSafRequest(
            requestId: req.requestId,
            fd: -1,
            boolResult: exists,
            entries: const [],
          );
        case 'mkdirs':
          final ok = await AndroidStorageChannel.safMkdirs(
            treeUri: treeUri,
            relativePath: req.relativePath,
          );
          rust_api.completeSafRequest(
            requestId: req.requestId,
            fd: -1,
            boolResult: ok,
            entries: const [],
          );
        case 'list_dir':
          final rawEntries = await AndroidStorageChannel.safListDir(
            treeUri: treeUri,
            relativePath: req.relativePath,
          );
          final entries = rawEntries
              .map(
                (e) => rust_api.FrbSafDirEntry(
                  name: e['name'] as String,
                  isDir: e['is_dir'] as bool,
                ),
              )
              .toList();
          rust_api.completeSafRequest(
            requestId: req.requestId,
            fd: -1,
            boolResult: true,
            entries: entries,
          );
        case 'delete':
          final deleted = await AndroidStorageChannel.safDelete(
            treeUri: treeUri,
            relativePath: req.relativePath,
          );
          rust_api.completeSafRequest(
            requestId: req.requestId,
            fd: -1,
            boolResult: deleted,
            entries: const [],
          );
        default:
          rust_api.completeSafRequest(
            requestId: req.requestId,
            fd: -1,
            boolResult: false,
            entries: const [],
            error: 'Unknown SAF op: ${req.op}',
          );
      }
    } catch (e, st) {
      debugPrint(
        '[HydroxideStorage] SAF op="${req.op}" failed for "${req.relativePath}": $e\n$st',
      );
      rust_api.completeSafRequest(
        requestId: req.requestId,
        fd: -1,
        boolResult: false,
        entries: const [],
        error: e.toString(),
      );
    }
  }

  static String _joinDownloads(String rootDir) {
    if (rootDir == 'saf://') return 'saf://downloads';
    return '$rootDir/downloads';
  }

  Future<void> initialize({
    String? customRootDir,
    String? customDownloadDir,
    String? externalRootDir,
    String? safTreeUri,
  }) async {
    String? fallbackRootDir = customRootDir;
    String? defaultDownloadDir = customDownloadDir;
    String? effectiveExternalRoot = externalRootDir?.trim();

    if (Platform.isAndroid) {
      final effectiveSafTree =
          (safTreeUri != null && safTreeUri.trim().isNotEmpty)
          ? safTreeUri.trim()
          : await AndroidStorageChannel.loadSavedSafTreeUri();

      if (effectiveSafTree != null && effectiveSafTree.isNotEmpty) {
        await _safBridgeSub?.cancel();
        debugPrint(
          '[HydroxideStorage] Registering SAF bridge for tree="$effectiveSafTree"',
        );
        final safReady = Completer<void>();
        _safBridgeSub = rust_api.registerSafBridge().listen(
          (req) {
            if (req.op == 'ready') {
              if (!safReady.isCompleted) safReady.complete();
              return;
            }
            unawaited(_handleSafRequest(effectiveSafTree, req));
          },
          onError: (Object err, StackTrace st) {
            debugPrint('[HydroxideStorage] SAF bridge stream ERROR: $err\n$st');
            if (!safReady.isCompleted) safReady.completeError(err, st);
          },
        );
        await safReady.future.timeout(const Duration(seconds: 5));
      }

      if (fallbackRootDir == null || fallbackRootDir.trim().isEmpty) {
        final savedRoot = await AndroidStorageChannel.loadSavedRootPath();
        if (savedRoot != null) {
          fallbackRootDir = savedRoot;
        } else {
          final hasAllFiles = await AndroidStorageChannel.hasAllFilesAccess();
          if (hasAllFiles) {
            final roots = await AndroidStorageChannel.getStorageRoots();
            fallbackRootDir = roots.internalRoot;
          }
        }
      }

      if (fallbackRootDir == null || fallbackRootDir.trim().isEmpty) {
        fallbackRootDir =
            '${Directory.systemTemp.parent.path}/files/Hydroxy Torrent';
      }

      if (!fallbackRootDir.startsWith('saf://')) {
        await Directory(fallbackRootDir).create(recursive: true);
      }
      defaultDownloadDir ??= _joinDownloads(fallbackRootDir);

      if (effectiveExternalRoot != null && effectiveExternalRoot.isNotEmpty) {
        if (!effectiveExternalRoot.startsWith('saf://')) {
          await Directory(effectiveExternalRoot).create(recursive: true);
        }
        defaultDownloadDir =
            '$defaultDownloadDir|external:$effectiveExternalRoot';
      }
    } else if (Platform.isIOS) {
      final base = Directory(
        '${Directory.systemTemp.parent.path}/Documents/Hydroxide',
      );
      await base.create(recursive: true);
      fallbackRootDir ??= base.path;
      defaultDownloadDir ??= '${base.path}/Downloads';
    }

    debugPrint(
      '[HydroxideStorage] Starting Rust engine with root="$fallbackRootDir", downloads="$defaultDownloadDir"',
    );
    await rust_api.startHydroxideEngine(
      fallbackRootDir: fallbackRootDir,
      defaultDownloadDir: defaultDownloadDir,
    );

    _initialized = true;
    _connectionState.value = BackendConnectionState.connected;
  }

  @override
  Future<List<TorrentStructure>> getTorrents() async {
    final items = await rust_api.listTorrents();
    if (_connectionState.value != BackendConnectionState.connected) {
      _connectionState.value = BackendConnectionState.connected;
    }
    return items
        .map(
          (t) => TorrentStructure(
            infoHash: t.infoHash,
            name: t.name,
            storage: t.storage.isEmpty ? 'default' : t.storage,
            category: t.category,
            size: t.size.toString(),
            downloaded: t.downloaded.toString(),
            uploaded: t.uploaded.toString(),
            progress: t.progress.toString(),
            status: t.status,
            downloadSpeed: t.downloadSpeed.toString(),
            uploadSpeed: t.uploadSpeed.toString(),
            peers: t.peers.toString(),
            totalPieces: t.totalPieces.toString(),
            completedPieces: t.completedPieces.toString(),
            sequential: t.sequential,
            superSeeding: t.superSeeding,
            maxDownloadSpeedKbps: t.maxDownloadSpeedKbps.toInt(),
            maxUploadSpeedKbps: t.maxUploadSpeedKbps.toInt(),
            maxPeers: t.maxPeers.toInt(),
          ),
        )
        .toList();
  }

  @override
  Future<List<StorageTargetModel>> getStorages() async {
    final items = await rust_api.getStoragesList();
    return items
        .map(
          (s) => StorageTargetModel(
            name: s.name,
            watchDirectory: s.watchDirectory,
            downloadDirectory: s.downloadDirectory,
            tempDirectory: s.tempDirectory,
            categories: s.categories,
          ),
        )
        .toList();
  }

  @override
  Future<TorrentDetailApiItem> getTorrentDetail({
    required String infoHash,
  }) async {
    final detail = await rust_api.getTorrentDetails(infoHash: infoHash);
    if (detail == null) {
      throw Exception('Torrent $infoHash not found');
    }

    return TorrentDetailApiItem(
      infoHash: detail.infoHash,
      name: detail.name,
      category: detail.category,
      size: detail.size.toInt(),
      downloaded: detail.downloaded.toInt(),
      uploaded: detail.uploaded.toInt(),
      progress: detail.progress,
      status: detail.status,
      downloadSpeed: detail.downloadSpeed,
      uploadSpeed: detail.uploadSpeed,
      peers: detail.peers.toInt(),
      totalPieces: detail.totalPieces.toInt(),
      completedPieces: detail.completedPieces.toInt(),
      sequential: detail.sequential,
      superSeeding: detail.superSeeding,
      maxDownloadSpeedKbps: detail.maxDownloadSpeedKbps.toInt(),
      maxUploadSpeedKbps: detail.maxUploadSpeedKbps.toInt(),
      maxPeers: detail.maxPeers.toInt(),
      pieces: detail.pieces,
      peerList: detail.peerList
          .map(
            (p) => PeerStatsSnapshot(
              ipAddr: p.ipAddr,
              port: p.port,
              clientId: p.clientId,
              countryCode: p.countryCode,
              state: p.state,
              progress: p.progress,
              downloadedBytes: p.downloadedBytes.toInt(),
              uploadedBytes: p.uploadedBytes.toInt(),
              downloadSpeed: p.downloadSpeed,
              uploadSpeed: p.uploadSpeed,
              piecesReceived: p.piecesReceived.toInt(),
              connectedDurationSecs: p.connectedDurationSecs.toInt(),
            ),
          )
          .toList(),
      trackers: detail.trackers
          .map(
            (tr) => TrackerStatsSnapshot(
              tier: tr.tier.toInt(),
              url: tr.url,
              status: tr.status,
              peers: tr.peers.toInt(),
              interval: tr.interval.toInt(),
              nextAnnounce: tr.nextAnnounce.toInt(),
            ),
          )
          .toList(),
      files: detail.files
          .map(
            (f) => TorrentFileItem(
              id: f.id.toInt(),
              name: f.name,
              path: f.path,
              size: f.size.toInt(),
              progress: f.progress,
              priority: f.priority,
            ),
          )
          .toList(),
    );
  }

  @override
  Future<SystemStatsModel> getSystemStats() async {
    final s = await rust_api.getSystemStatsSnapshot();
    return SystemStatsModel(
      systemTotalBytes: s.systemTotalBytes.toInt(),
      systemUsedBytes: s.systemUsedBytes.toInt(),
      processRssBytes: s.processRssBytes.toInt(),
      dhtEnabled: s.dhtEnabled,
      dhtPort: s.dhtPort,
      dhtNodes: s.dhtNodes.toInt(),
      dhtGoodNodes: s.dhtGoodNodes.toInt(),
    );
  }

  @override
  Future<String> getMajorLogs() => rust_api.getMajorLogs();

  @override
  Future<List<String>> getMinorLogs({required String subId}) =>
      rust_api.pollMinorLogs(subId: subId);

  @override
  Future<void> unsubscribeMinorLogs({required String subId}) =>
      rust_api.unsubscribeMinorLogs(subId: subId);

  @override
  Future<bool> pauseTorrent({required String infoHash}) =>
      rust_api.pauseTorrentCmd(infoHash: infoHash);

  @override
  Future<bool> resumeTorrent({required String infoHash}) =>
      rust_api.resumeTorrentCmd(infoHash: infoHash);

  @override
  Future<bool> recheckTorrent({required String infoHash}) =>
      rust_api.recheckTorrentCmd(infoHash: infoHash);

  @override
  Future<bool> reannounceTorrent({required String infoHash}) =>
      rust_api.reannounceTorrentCmd(infoHash: infoHash);

  @override
  Future<bool> setSequentialDownload({
    required String infoHash,
    required bool sequential,
  }) => rust_api.setSequentialCmd(infoHash: infoHash, sequential: sequential);

  @override
  Future<bool> setSuperSeeding({
    required String infoHash,
    required bool superSeeding,
  }) => rust_api.setSuperSeedingCmd(
    infoHash: infoHash,
    superSeeding: superSeeding,
  );

  @override
  Future<bool> setTorrentLimits({
    required String infoHash,
    required int maxDownloadSpeedKbps,
    required int maxUploadSpeedKbps,
    required int maxPeers,
  }) => rust_api.setTorrentLimitsCmd(
    infoHash: infoHash,
    maxDownloadSpeedKbps: BigInt.from(maxDownloadSpeedKbps),
    maxUploadSpeedKbps: BigInt.from(maxUploadSpeedKbps),
    maxPeers: maxPeers,
  );

  @override
  Future<bool> setFilePriorities({
    required String infoHash,
    required Map<int, int> priorities,
  }) async {
    if (priorities.isEmpty) return true;
    final ids = <int>[];
    final levels = <int>[];
    priorities.forEach((id, level) {
      ids.add(id);
      levels.add(level);
    });
    return rust_api.setFilePrioritiesCmd(
      infoHash: infoHash,
      fileIds: ids,
      priorities: levels,
    );
  }

  @override
  Future<bool> removeTorrent({
    required String infoHash,
    bool deleteFiles = false,
  }) => rust_api.removeTorrentCmd(infoHash: infoHash, deleteFiles: deleteFiles);

  @override
  Future<String?> addTorrentBytes({
    required String fileName,
    required Uint8List bytes,
    String storage = 'default',
    String category = 'Uncategorized',
    bool sequential = false,
    List<int>? filePriorities,
  }) async {
    try {
      await rust_api.addTorrentBytesCmd(
        fileName: fileName,
        bytes: bytes,
        storage: storage,
        category: category,
        sequential: sequential,
        filePriorities: filePriorities != null
            ? Uint8List.fromList(filePriorities)
            : null,
      );
      return null;
    } catch (e, st) {
      debugPrint(
        '[HydroxideStorage] addTorrentBytes ERROR (file="$fileName"): $e\n$st',
      );
      return e.toString();
    }
  }

  @override
  Future<String?> addTorrentFile({
    required String filePath,
    String storage = 'default',
    String category = 'Uncategorized',
    bool sequential = false,
  }) async {
    try {
      await rust_api.addTorrentFileCmd(
        filePath: filePath,
        storage: storage,
        category: category,
      );
      return null;
    } catch (e, st) {
      debugPrint(
        '[HydroxideStorage] addTorrentFile ERROR (path="$filePath"): $e\n$st',
      );
      return e.toString();
    }
  }

  @override
  Future<({Uint8List? bytes, String? error})> fetchMagnetMetadata({
    required String magnetUri,
    int timeoutSecs = 30,
  }) async {
    try {
      final raw = await rust_api.fetchMagnetMetadataCmd(
        magnetUri: magnetUri,
        timeoutSecs: timeoutSecs,
      );
      return (bytes: Uint8List.fromList(raw), error: null);
    } catch (e, st) {
      debugPrint('[HydroxideStorage] fetchMagnetMetadata ERROR: $e\n$st');
      return (bytes: null, error: e.toString());
    }
  }

  @override
  Future<String?> addMagnet({
    required String magnetUri,
    String storage = 'default',
    required String category,
    bool sequential = false,
  }) async {
    try {
      await rust_api.addMagnetCmd(
        magnetUri: magnetUri,
        storage: storage,
        category: category,
        sequential: sequential,
      );
      return null;
    } catch (e, st) {
      debugPrint('[HydroxideStorage] addMagnet ERROR: $e\n$st');
      return e.toString();
    }
  }

  @override
  Future<bool> shutdown() async {
    await _safBridgeSub?.cancel();
    _safBridgeSub = null;
    final ok = await rust_api.shutdownHydroxideEngine();
    _connectionState.value = BackendConnectionState.disconnected;
    return ok;
  }
}
