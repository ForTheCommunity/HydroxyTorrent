import 'dart:convert';

import 'package:dio/dio.dart';
import 'package:flutter/foundation.dart';
import 'package:hydroxy_rc/session/session_storage.dart';
import 'package:hydroxy_rc/configs/web_provider.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';

typedef DaemonConnectionState = BackendConnectionState;

enum ServerPingStatus {
  /// Server is reachable and the supplied session/token is valid.
  authenticated,

  /// Server is reachable, but no valid session/token is active.
  unauthenticated,

  /// Server could not be reached (offline, timeout, or non-200).
  unreachable,
}

class ServerPingResult {
  final ServerPingStatus status;
  final String? username;
  final Object? error;

  const ServerPingResult({
    required this.status,
    this.username,
    this.error,
  });

  bool get isOnline => status != ServerPingStatus.unreachable;
  bool get isAuthenticated => status == ServerPingStatus.authenticated;
}

class HttpDaemonBackend extends HydroxyBackend {
  @override
  String get appTitle => 'Hydroxy RC';

  @override
  String get appSubtitle => 'Remote Client';

  @override
  late final CosmicConfig cosmicConfig = buildHydroxyCosmicConfig(
    appId: 'hydroxy_torrent',
    appName: appTitle,
    fallbackVersion: 'v$appVersion+6',
    httpGet: (url) async {
      final response = await Dio(
        BaseOptions(
          connectTimeout: const Duration(seconds: 8),
          receiveTimeout: const Duration(seconds: 8),
          responseType: ResponseType.plain,
        ),
      ).get<String>(url);
      final code = response.statusCode ?? 0;
      if (code >= 200 && code < 300 && response.data != null) {
        return response.data!;
      }
      throw Exception('HTTP status $code');
    },
  );

  @override
  String get processMemoryLabel => 'Daemon';

  @override
  String get emptyTorrentsMessage =>
      'Torrents downloaded via daemon will appear here.';

  @override
  String get connectingMessage => 'Connecting to daemon...';

  @override
  bool get supportsLogout => true;

  @override
  bool get supportsSwitchAccount => !kIsWeb && !kIsWasm;

  @override
  bool get supportsAddTorrent => true;

  @override
  bool get supportsMagnet => true;

  @override
  bool get supportsCategoryManagement => true;

  @override
  String get shutdownLabel => 'Shutdown';

  @override
  String get shutdownDialogTitle => 'Shutdown Daemon';

  @override
  String get shutdownDialogMessage =>
      'Are you sure you want to shut down the HydroxyTorrent daemon?\n\n'
      'All active torrent downloads, seeding, and connections will be terminated.';

  @override
  bool get isReady => ApiClient.instance.isAuthenticated;

  @override
  ValueListenable<BackendConnectionState> get connectionStateNotifier =>
      ApiClient.instance.connectionStateNotifier;

  @override
  Future<List<TorrentStructure>> getTorrents() async {
    final data = await _getTorrentsHttp();
    ApiClient.instance.markConnected();
    return data;
  }

  @override
  Future<List<StorageTargetModel>> getStorages() => _getStoragesHttp();

  @override
  Future<TorrentDetailApiItem> getTorrentDetail({required String infoHash}) =>
      _getTorrentDetailHttp(infoHash: infoHash);

  @override
  Future<SystemStatsModel> getSystemStats() => _getSystemStatsHttp();

  @override
  Future<String> getMajorLogs() => getDaemonLogs();

  @override
  Future<List<String>> getMinorLogs({required String subId}) =>
      _getMinorLogsHttp(subId: subId);

  @override
  Future<void> unsubscribeMinorLogs({required String subId}) =>
      _unsubscribeMinorLogsHttp(subId: subId);

  @override
  Future<bool> pauseTorrent({required String infoHash}) =>
      _pauseTorrentHttp(infoHash: infoHash);

  @override
  Future<bool> resumeTorrent({required String infoHash}) =>
      _resumeTorrentHttp(infoHash: infoHash);

  @override
  Future<bool> recheckTorrent({required String infoHash}) =>
      _recheckTorrentHttp(infoHash: infoHash);

  @override
  Future<bool> reannounceTorrent({required String infoHash}) =>
      _reannounceTorrentHttp(infoHash: infoHash);

  @override
  Future<bool> setSequentialDownload({
    required String infoHash,
    required bool sequential,
  }) =>
      _setSequentialDownloadHttp(infoHash: infoHash, sequential: sequential);

  @override
  Future<bool> setSuperSeeding({
    required String infoHash,
    required bool superSeeding,
  }) =>
      _setSuperSeedingHttp(infoHash: infoHash, superSeeding: superSeeding);

  @override
  Future<bool> setTorrentLimits({
    required String infoHash,
    required int maxDownloadSpeedKbps,
    required int maxUploadSpeedKbps,
    required int maxPeers,
  }) =>
      _setTorrentLimitsHttp(
        infoHash: infoHash,
        maxDownloadSpeedKbps: maxDownloadSpeedKbps,
        maxUploadSpeedKbps: maxUploadSpeedKbps,
        maxPeers: maxPeers,
      );

  @override
  Future<bool> setFilePriorities({
    required String infoHash,
    required Map<int, int> priorities,
  }) =>
      _setFilePrioritiesHttp(infoHash: infoHash, priorities: priorities);

  @override
  Future<bool> removeTorrent({
    required String infoHash,
    bool deleteFiles = false,
  }) =>
      _removeTorrentHttp(infoHash: infoHash, deleteFiles: deleteFiles);

  @override
  Future<({Uint8List? bytes, String? error})> fetchMagnetMetadata({
    required String magnetUri,
    int timeoutSecs = 30,
  }) => _fetchMagnetMetadataHttp(
    magnetUri: magnetUri,
    timeoutSecs: timeoutSecs,
  );

  @override
  Future<String?> addMagnet({
    required String magnetUri,
    String storage = 'default',
    required String category,
    bool sequential = false,
  }) =>
      _addMagnetHttp(
        magnetUri: magnetUri,
        storage: storage,
        category: category,
        sequential: sequential,
      );

  @override
  Future<String?> addTorrentBytes({
    required String fileName,
    required Uint8List bytes,
    String storage = 'default',
    String category = 'Uncategorized',
    bool sequential = false,
    List<int>? filePriorities,
  }) =>
      _uploadTorrentHttp(
        fileName: fileName,
        bytes: bytes,
        storage: storage,
        category: category,
        sequential: sequential,
        filePriorities: filePriorities,
      );

  @override
  Future<String?> createCategory({
    required String storage,
    required String category,
  }) =>
      _createCategoryHttp(storage: storage, category: category);

  @override
  Future<String?> deleteCategory({
    required String storage,
    required String category,
    bool removeTorrents = true,
    bool deleteFiles = false,
  }) =>
      _deleteCategoryHttp(
        storage: storage,
        category: category,
        removeTorrents: removeTorrents,
        deleteFiles: deleteFiles,
      );

  @override
  Future<void> switchAccount() => ApiClient.instance.switchAccount();

  @override
  Future<void> logout() => ApiClient.instance.logout();

  @override
  Future<bool> shutdown() => shutdownDaemon();

  @override
  String formatError(Object error) => formatConnectionError(error);
}

class ApiClient {
  static final ApiClient _instance = ApiClient._internal();
  static ApiClient get instance => _instance;

  String? _authToken;
  bool _isSessionAuthenticated = false;
  String _baseUrl = 'http://127.0.0.1:10000';
  String? _username;
  late final Dio dio;

  bool _hasEverConnected = false;
  int _consecutiveFailures = 0;
  final ValueNotifier<DaemonConnectionState> connectionStateNotifier =
      ValueNotifier<DaemonConnectionState>(DaemonConnectionState.connecting);

  DaemonConnectionState get connectionState => connectionStateNotifier.value;
  bool get isConnected => connectionState == DaemonConnectionState.connected;

  void markConnected() {
    _hasEverConnected = true;
    _consecutiveFailures = 0;
    if (connectionStateNotifier.value != DaemonConnectionState.connected) {
      connectionStateNotifier.value = DaemonConnectionState.connected;
    }
  }

  void markDisconnected() {
    _consecutiveFailures++;
    if (_hasEverConnected && _consecutiveFailures < 2) {
      return;
    }
    final next = _hasEverConnected
        ? DaemonConnectionState.disconnected
        : DaemonConnectionState.connecting;
    if (connectionStateNotifier.value != next) {
      connectionStateNotifier.value = next;
    }
  }

  void resetConnectionState() {
    _hasEverConnected = false;
    _consecutiveFailures = 0;
    connectionStateNotifier.value = DaemonConnectionState.connecting;
  }

  ApiClient._internal() {
    _baseUrl = _detectInitialBaseUrl();
    dio = Dio(BaseOptions(
      baseUrl: _baseUrl,
      connectTimeout: const Duration(seconds: 15),
      receiveTimeout: const Duration(seconds: 15),
    ));

    dio.interceptors.add(InterceptorsWrapper(
      onRequest: (options, handler) {
        options.extra['withCredentials'] = true;
        if (_authToken != null && _authToken!.isNotEmpty) {
          options.headers['Authorization'] = 'Bearer $_authToken';
          options.headers['X-Hydroxy-Token'] = _authToken;
        }
        return handler.next(options);
      },
      onResponse: (response, handler) {
        if (response.statusCode != null && response.statusCode! < 400) {
          markConnected();
        }
        return handler.next(response);
      },
      onError: (DioException error, handler) {
        if (error.type == DioExceptionType.connectionTimeout ||
            error.type == DioExceptionType.sendTimeout ||
            error.type == DioExceptionType.receiveTimeout ||
            error.type == DioExceptionType.connectionError ||
            error.type == DioExceptionType.unknown) {
          markDisconnected();
        }
        return handler.next(error);
      },
    ));
  }

  String get baseUrl => _baseUrl;
  String? get authToken => _authToken;
  String? get username => _username;
  bool get isAuthenticated =>
      _isSessionAuthenticated || (_authToken != null && _authToken!.isNotEmpty);

  static String _detectInitialBaseUrl() {
    if (kIsWeb) {
      try {
        final origin = WebUrlDetails.current().origin;
        if (origin.isNotEmpty && origin != 'null') {
          return origin;
        }
      } catch (_) {}
    }
    return 'http://127.0.0.1:10000';
  }

  static String normalizeBaseUrl(String url) {
    var trimmed = url.trim();
    if (!trimmed.startsWith('http://') && !trimmed.startsWith('https://')) {
      trimmed = 'http://$trimmed';
    }
    while (trimmed.endsWith('/')) {
      trimmed = trimmed.substring(0, trimmed.length - 1);
    }
    return trimmed;
  }

  void setBaseUrl(String url) {
    _baseUrl = normalizeBaseUrl(url);
    dio.options.baseUrl = _baseUrl;
  }

  void restoreSession({
    required String serverHostUrl,
    required String authToken,
    required String username,
  }) {
    setBaseUrl(serverHostUrl);
    _authToken = authToken;
    _isSessionAuthenticated = authToken.isNotEmpty;
    _username = username;
  }

  Future<bool> login({
    String? serverHostUrl,
    required String username,
    required String password,
  }) async {
    if (serverHostUrl != null && serverHostUrl.trim().isNotEmpty && serverHostUrl != 'serverHostUrl') {
      setBaseUrl(serverHostUrl);
    }

    final loginUrl = '$_baseUrl/api/auth/login';
    try {
      final response = await dio.post(
        loginUrl,
        data: {
          'username': username,
          'password': password,
        },
        options: Options(
          headers: {'Content-Type': 'application/json'},
          validateStatus: (status) => status != null && status < 500,
        ),
      );

      if (response.statusCode == 200 && response.data is Map<String, dynamic>) {
        final data = response.data as Map<String, dynamic>;
        _authToken = data['token']?.toString();
        _isSessionAuthenticated = true;
        _username = data['username']?.toString() ?? username;
        return true;
      }

      return false;
    } on DioException catch (e) {
      if (e.response?.statusCode == 401) {
        return false;
      }
      rethrow;
    }
  }

  /// Disconnects locally without revoking the token on the server so the user
  /// can switch back to this saved account in one click.
  Future<void> switchAccount() async {
    _authToken = null;
    _isSessionAuthenticated = false;
    _username = null;
    resetConnectionState();
    await SessionStorage.setActiveAccount(null);
  }

  Future<void> logout() async {
    try {
      if (isAuthenticated) {
        await dio.post(
          '$_baseUrl/api/auth/logout',
          options: Options(validateStatus: (_) => true),
        );
      }
    } catch (_) {
      // Ignore network errors on logout
    } finally {
      _authToken = null;
      _isSessionAuthenticated = false;
      _username = null;
      resetConnectionState();
      await SessionStorage.clearActiveSession();
    }
  }

  /// Pings `GET /api/test` on the currently configured server to check both
  /// server reachability and whether the current session/token is valid.
  Future<ServerPingResult> testConnection({
    Duration timeout = const Duration(seconds: 5),
  }) async {
    try {
      final response = await dio.get(
        '$_baseUrl/api/test',
        options: Options(
          sendTimeout: timeout,
          receiveTimeout: timeout,
          validateStatus: (status) => status != null && status < 500,
          extra: {'withCredentials': true},
        ),
      );
      if (response.statusCode == 200 && response.data is Map<String, dynamic>) {
        final data = response.data as Map<String, dynamic>;
        final isAuth = data['authenticated'] == true;
        if (isAuth) {
          _isSessionAuthenticated = true;
          final user = data['username']?.toString();
          if (user != null && user.isNotEmpty) {
            _username = user;
          }
          return ServerPingResult(
            status: ServerPingStatus.authenticated,
            username: _username,
          );
        }
        _isSessionAuthenticated = false;
        return const ServerPingResult(status: ServerPingStatus.unauthenticated);
      }
      return ServerPingResult(
        status: ServerPingStatus.unreachable,
        error: 'HTTP ${response.statusCode}',
      );
    } catch (e) {
      return ServerPingResult(
        status: ServerPingStatus.unreachable,
        error: e,
      );
    }
  }

  /// Pings `GET /api/test` on an arbitrary server without mutating the active
  /// [ApiClient] state (used for probing saved accounts in the background).
  Future<ServerPingResult> pingEndpoint({
    required String serverHostUrl,
    String? authToken,
    Duration timeout = const Duration(seconds: 4),
  }) async {
    final normalized = normalizeBaseUrl(serverHostUrl);
    final probeDio = Dio(BaseOptions(
      connectTimeout: timeout,
      receiveTimeout: timeout,
      sendTimeout: timeout,
    ));
    try {
      final headers = <String, dynamic>{};
      if (authToken != null && authToken.isNotEmpty) {
        headers['Authorization'] = 'Bearer $authToken';
        headers['X-Hydroxy-Token'] = authToken;
      }
      final response = await probeDio.get(
        '$normalized/api/test',
        options: Options(
          headers: headers,
          validateStatus: (status) => status != null && status < 500,
        ),
      );
      if (response.statusCode == 200 && response.data is Map<String, dynamic>) {
        final data = response.data as Map<String, dynamic>;
        final isAuth = data['authenticated'] == true;
        if (isAuth) {
          return ServerPingResult(
            status: ServerPingStatus.authenticated,
            username: data['username']?.toString(),
          );
        }
        return const ServerPingResult(status: ServerPingStatus.unauthenticated);
      }
      return ServerPingResult(
        status: ServerPingStatus.unreachable,
        error: 'HTTP ${response.statusCode}',
      );
    } catch (e) {
      return ServerPingResult(
        status: ServerPingStatus.unreachable,
        error: e,
      );
    } finally {
      probeDio.close();
    }
  }

  Future<bool> checkAuthStatus() async {
    final result = await testConnection();
    return result.isAuthenticated;
  }
}

Future<List<TorrentStructure>> _getTorrentsHttp({
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  final response = await client.dio.get('${client.baseUrl}/api/torrents');
  final List<dynamic> data = response.data as List<dynamic>;

  return data
      .map((item) => TorrentStructure.fromJson(item as Map<String, dynamic>))
      .toList();
}

Future<List<StorageTargetModel>> _getStoragesHttp({
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.get('${client.baseUrl}/api/storages');
    final List<dynamic> data = response.data as List<dynamic>;

    return data
        .map((item) => StorageTargetModel.fromJson(item as Map<String, dynamic>))
        .toList();
  } catch (_) {
    return [];
  }
}

Future<TorrentDetailApiItem> _getTorrentDetailHttp({
  required String infoHash,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  final response = await client.dio.get('${client.baseUrl}/api/torrent/$infoHash');
  return TorrentDetailApiItem.fromJson(response.data as Map<String, dynamic>);
}

Future<String> getDaemonLogs({String? serverHostUrl}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  final response = await client.dio.get('${client.baseUrl}/api/logs');
  if (response.data is Map<String, dynamic>) {
    return (response.data as Map<String, dynamic>)['logs']?.toString() ?? '';
  }
  return response.data?.toString() ?? '';
}

Future<List<String>> _getMinorLogsHttp({
  required String subId,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  final response = await client.dio.get(
    '${client.baseUrl}/api/logs/minor',
    queryParameters: {'sub_id': subId},
  );
  if (response.data is Map<String, dynamic>) {
    final rawList = (response.data as Map<String, dynamic>)['logs'];
    if (rawList is List) {
      return rawList.map((e) => e.toString()).toList();
    }
  }
  return const [];
}

Future<void> _unsubscribeMinorLogsHttp({
  required String subId,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    await client.dio.delete(
      '${client.baseUrl}/api/logs/minor',
      queryParameters: {'sub_id': subId},
    );
  } catch (_) {}
}

Future<bool> shutdownDaemon({String? serverHostUrl}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/shutdown',
      options: Options(receiveTimeout: const Duration(seconds: 3)),
    );
    return response.statusCode == 200;
  } catch (_) {
    // If connection was abruptly closed because daemon terminated immediately, treat as success
    return true;
  }
}

Future<SystemStatsModel> _getSystemStatsHttp({String? serverHostUrl}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  final response = await client.dio.get(
    '${client.baseUrl}/api/system/stats',
    options: Options(
      receiveTimeout: const Duration(seconds: 10),
      headers: const {'Cache-Control': 'no-cache'},
    ),
  );
  if (response.data is Map) {
    return SystemStatsModel.fromJson(
      Map<String, dynamic>.from(response.data as Map),
    );
  }
  throw Exception('Invalid system stats response');
}

Future<bool> _pauseTorrentHttp({
  required String infoHash,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post('${client.baseUrl}/api/torrent/$infoHash/pause');
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _resumeTorrentHttp({
  required String infoHash,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post('${client.baseUrl}/api/torrent/$infoHash/resume');
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _recheckTorrentHttp({
  required String infoHash,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post('${client.baseUrl}/api/torrent/$infoHash/recheck');
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _reannounceTorrentHttp({
  required String infoHash,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post('${client.baseUrl}/api/torrent/$infoHash/reannounce');
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _setSequentialDownloadHttp({
  required String infoHash,
  required bool sequential,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrent/$infoHash/sequential',
      data: {'sequential': sequential},
      options: Options(headers: {'Content-Type': 'application/json'}),
    );
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _setSuperSeedingHttp({
  required String infoHash,
  required bool superSeeding,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrent/$infoHash/super_seeding',
      data: {'super_seeding': superSeeding},
      options: Options(headers: {'Content-Type': 'application/json'}),
    );
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _setTorrentLimitsHttp({
  required String infoHash,
  required int maxDownloadSpeedKbps,
  required int maxUploadSpeedKbps,
  required int maxPeers,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrent/$infoHash/limits',
      data: {
        'max_download_speed_kbps': maxDownloadSpeedKbps,
        'max_upload_speed_kbps': maxUploadSpeedKbps,
        'max_peers': maxPeers,
      },
      options: Options(headers: {'Content-Type': 'application/json'}),
    );
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _setFilePrioritiesHttp({
  required String infoHash,
  required Map<int, int> priorities,
}) async {
  if (priorities.isEmpty) return true;
  final client = ApiClient.instance;
  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrent/$infoHash/files/priority',
      data: {
        'priorities': priorities.entries
            .map((e) => {'id': e.key, 'priority': e.value})
            .toList(),
      },
      options: Options(headers: {'Content-Type': 'application/json'}),
    );
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

Future<bool> _removeTorrentHttp({
  required String infoHash,
  bool deleteFiles = false,
  String? serverHostUrl,
}) async {
  final client = ApiClient.instance;
  if (serverHostUrl != null &&
      serverHostUrl.trim().isNotEmpty &&
      serverHostUrl != 'serverHostUrl') {
    client.setBaseUrl(serverHostUrl);
  }

  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrent/$infoHash/remove',
      data: {'delete_files': deleteFiles},
      options: Options(
        headers: {'Content-Type': 'application/json'},
        validateStatus: (status) => status != null && status < 500,
      ),
    );
    return response.statusCode == 200;
  } catch (_) {
    return false;
  }
}

String? _extractApiError(Response<dynamic> response, String fallback) {
  final status = response.statusCode ?? 0;
  if (status >= 200 && status < 300) {
    return null;
  }
  final data = response.data;
  if (data is Map && data['error'] != null) {
    return data['error'].toString();
  }
  return '$fallback (HTTP $status)';
}

Future<({Uint8List? bytes, String? error})> _fetchMagnetMetadataHttp({
  required String magnetUri,
  int timeoutSecs = 30,
}) async {
  final client = ApiClient.instance;
  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrents/magnet/metadata',
      data: {
        'magnet_uri': magnetUri,
        'timeout_secs': timeoutSecs,
      },
      options: Options(
        headers: {'Content-Type': 'application/json'},
        sendTimeout: const Duration(seconds: 15),
        receiveTimeout: Duration(seconds: timeoutSecs + 10),
        validateStatus: (status) => status != null && status < 500,
      ),
    );
    final err = _extractApiError(
      response,
      'Failed to fetch magnet metadata',
    );
    if (err != null) return (bytes: null, error: err);
    final data = response.data;
    if (data is Map && data['torrent_base64'] is String) {
      final b64 = (data['torrent_base64'] as String).trim();
      if (b64.isNotEmpty) {
        return (bytes: base64Decode(b64), error: null);
      }
    }
    return (bytes: null, error: 'Daemon returned empty metadata.');
  } catch (e) {
    return (bytes: null, error: formatConnectionError(e));
  }
}

Future<String?> _addMagnetHttp({
  required String magnetUri,
  required String storage,
  required String category,
  bool sequential = false,
}) async {
  final client = ApiClient.instance;
  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrents/magnet',
      data: {
        'magnet': magnetUri,
        'storage': storage,
        'category': category,
        'sequential': sequential,
      },
      options: Options(
        headers: {'Content-Type': 'application/json'},
        validateStatus: (status) => status != null && status < 500,
      ),
    );
    return _extractApiError(response, 'Failed to add magnet');
  } catch (e) {
    return formatConnectionError(e);
  }
}

Future<String?> _uploadTorrentHttp({
  required String fileName,
  required Uint8List bytes,
  required String storage,
  required String category,
  bool sequential = false,
  List<int>? filePriorities,
}) async {
  final client = ApiClient.instance;
  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/torrents/upload',
      data: {
        'filename': fileName,
        'torrent_base64': base64Encode(bytes),
        'storage': storage,
        'category': category,
        'sequential': sequential,
        'file_priorities': ?filePriorities,
      },
      options: Options(
        headers: {'Content-Type': 'application/json'},
        sendTimeout: const Duration(seconds: 60),
        receiveTimeout: const Duration(seconds: 60),
        validateStatus: (status) => status != null && status < 500,
      ),
    );
    return _extractApiError(response, 'Failed to upload .torrent file');
  } catch (e) {
    return formatConnectionError(e);
  }
}

Future<String?> _createCategoryHttp({
  required String storage,
  required String category,
}) async {
  final client = ApiClient.instance;
  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/categories',
      data: {
        'storage': storage,
        'category': category,
      },
      options: Options(
        headers: {'Content-Type': 'application/json'},
        validateStatus: (status) => status != null && status < 500,
      ),
    );
    return _extractApiError(response, 'Failed to create category');
  } catch (e) {
    return formatConnectionError(e);
  }
}

Future<String?> _deleteCategoryHttp({
  required String storage,
  required String category,
  bool removeTorrents = true,
  bool deleteFiles = false,
}) async {
  final client = ApiClient.instance;
  try {
    final response = await client.dio.post(
      '${client.baseUrl}/api/categories/delete',
      data: {
        'storage': storage,
        'category': category,
        'remove_torrents': removeTorrents,
        'delete_files': deleteFiles,
      },
      options: Options(
        headers: {'Content-Type': 'application/json'},
        validateStatus: (status) => status != null && status < 500,
      ),
    );
    return _extractApiError(response, 'Failed to delete category');
  } catch (e) {
    return formatConnectionError(e);
  }
}

String formatConnectionError(dynamic error, [String? fallbackHostUrl]) {
  String target = (fallbackHostUrl != null &&
          fallbackHostUrl.trim().isNotEmpty &&
          fallbackHostUrl != 'serverHostUrl')
      ? fallbackHostUrl.trim()
      : ApiClient.instance.baseUrl;

  if (error is DioException) {
    final uri = error.requestOptions.uri;
    final host = uri.host.isNotEmpty ? uri.host : '127.0.0.1';
    final port = uri.port != 0 ? uri.port : 10000;
    final endpoint = '$host:$port';

    if (error.type == DioExceptionType.connectionTimeout) {
      return 'Connection timed out to $endpoint. The HydroxyTorrent daemon may not be running or reachable.';
    }
    if (error.type == DioExceptionType.receiveTimeout ||
        error.type == DioExceptionType.sendTimeout) {
      return 'Request timed out waiting for daemon response at $endpoint.';
    }
    if (error.type == DioExceptionType.connectionError) {
      return 'Could not connect to HydroxyTorrent daemon at $endpoint.\n'
          'Please verify that hydroxy_daemon is running and listening on that host and port.';
    }
    if (error.response?.statusCode != null) {
      final code = error.response!.statusCode;
      if (code == 401) return 'Invalid username or password.';
      if (code == 404) return 'Daemon API endpoint not found at $endpoint.';
      if (code == 500) return 'Internal server error from daemon at $endpoint.';
      return 'Server error ($code) from daemon at $endpoint.';
    }
  }

  final msg = error.toString();
  if (msg.contains('Connection refused') || msg.contains('SocketException')) {
    try {
      var normalized = target;
      if (!normalized.startsWith('http://') && !normalized.startsWith('https://')) {
        normalized = 'http://$normalized';
      }
      final parsed = Uri.parse(normalized);
      final host = parsed.host.isNotEmpty ? parsed.host : '127.0.0.1';
      final port = parsed.port != 0 ? parsed.port : 10000;
      return 'Could not connect to HydroxyTorrent daemon at $host:$port.\n'
          'Please verify that hydroxy_daemon is running and listening on that host and port.';
    } catch (_) {
      return 'Could not connect to HydroxyTorrent daemon at $target.\n'
          'Please verify that hydroxy_daemon is running and listening on that host and port.';
    }
  }

  return 'Connection failed: $msg';
}
