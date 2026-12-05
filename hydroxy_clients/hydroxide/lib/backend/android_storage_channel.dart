import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

class AndroidStorageRoots {
  /// e.g. `/storage/emulated/0/Hydroxy Torrent`
  final String? internalRoot;

  /// e.g. `/storage/<UUID>/Hydroxy Torrent` (null if no mounted SD card)
  final String? sdCardRoot;

  /// Whether direct POSIX writes to [sdCardRoot] succeeded on this device.
  final bool sdCardRootWritable;

  /// e.g. `/storage/<UUID>/Android/data/<pkg>/files/Hydroxy Torrent`
  /// Always writable on removable SD cards even when Android blocks SD root writes.
  final String? sdCardAppRoot;

  const AndroidStorageRoots({
    this.internalRoot,
    this.sdCardRoot,
    this.sdCardRootWritable = false,
    this.sdCardAppRoot,
  });

  bool get hasSdCard =>
      (sdCardRoot != null && sdCardRoot!.trim().isNotEmpty) ||
      (sdCardAppRoot != null && sdCardAppRoot!.trim().isNotEmpty);

  /// Best writable SD Card path on this device.
  String? get bestWritableSdCardRoot =>
      sdCardRootWritable ? sdCardRoot : (sdCardAppRoot ?? sdCardRoot);
}

class SafTreeSelection {
  final String treeUri;
  final String displayName;

  const SafTreeSelection({required this.treeUri, required this.displayName});
}

class AndroidStorageChannel {
  static const MethodChannel _channel = MethodChannel(
    'io.gitlab.ForTheCommunity.hydroxy_torrent',
  );

  // a pointer file used to point to real dir choosen by user.
  static File _pointerFile() {
    // On Android: Directory.systemTemp.path => /data/user/0/io.gitlab.ForTheCommunity.hydroxy_torrent/cache
    // .parent.path => /data/user/0/io.gitlab.ForTheCommunity.hydroxy_torrent
    return File(
      '${Directory.systemTemp.parent}/files/hydroxy_storage_root.txt',
    );
  }

  // A Pointer file for SAF Tree.
  // without this pointer file, user have to re-pick SD card folder
  // every time s/he open the app. Android remembers user's permission grant (takePersistableUriPermission),
  // but our app still has to pass that exact
  // content://com.android.externalstorage.documents/tree/<34A2-10F6%3A/SD Card's Mount Point>
  // URI back to Android on the next launch.
  // Kotlin cannot open any SAF file without it. Every SAF call (openSafFile, safExists, safMkdirs,
  // safListDir, safDelete)	starts with DocumentFile.fromTreeUri(this, Uri.parse(treeUri)) before walking into
  // <SD CARD>/Hydroxy Torrent/downloads/....
  // and Startup validation needs it. checkAndroidStorageBootstrap() passes the saved treeUri to
  // hasSafTreePermission(treeUri) to detect if the SD card was ejected or permission was revoked.
  static File _safTreePointerFile() {
    return File(
      '${Directory.systemTemp.parent.path}/files/hydroxy_saf_tree_uri.txt',
    );
  }

  /// Reads the previously chosen `Hydroxy Torrent` root path, or null if not set.
  static Future<String?> loadSavedRootPath() async {
    if (!Platform.isAndroid) return null;

    try {
      final f = _pointerFile();
      if (!await f.exists()) return null;
      final fileContent = (await f.readAsString()).trim();
      debugPrint('[Hydroxy Storage] loadSavedRootPath => "$fileContent"');
      return fileContent.isEmpty ? null : fileContent;
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] loadSavedRootPath ERROR: $e\n$st');
      return null;
    }
  }

  /// Persists a tiny pointer to the user's chosen `Hydroxy Torrent` root directory
  /// (Internal Storage or SD Card) so all actual downloads, `.torrent` files, and
  /// `.hot_state` resume data live outside private app storage.
  static Future<void> saveRootPath(String rootPath) async {
    if (!Platform.isAndroid) return;
    try {
      final f = _pointerFile();
      await f.parent.create(recursive: true);
      await f.writeAsString(rootPath.trim());
      debugPrint('[Hydroxy Storage] saveRootPath => "${rootPath.trim()}"');
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] saveRootPath ERROR: $e\n$st');
      rethrow;
    }
  }

  /// Reads the persisted Android SAF tree URI for SD card downloads, if any.
  static Future<String?> loadSavedSafTreeUri() async {
    if (!Platform.isAndroid) return null;
    try {
      final f = _safTreePointerFile();
      if (!await f.exists()) return null;
      final content = (await f.readAsString()).trim();
      debugPrint('[Hydroxy Storage] loadSavedSafTreeUri => "$content"');
      return content.isEmpty ? null : content;
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] loadSavedSafTreeUri ERROR: $e\n$st');
      return null;
    }
  }

  /// Persists the chosen Android SAF tree URI for SD card downloads.
  static Future<void> saveSafTreeUri(String treeUri) async {
    if (!Platform.isAndroid) return;
    try {
      final f = _safTreePointerFile();
      await f.parent.create(recursive: true);
      await f.writeAsString(treeUri.trim());
      debugPrint('[Hydroxy Storage] saveSafTreeUri => "${treeUri.trim()}"');
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] saveSafTreeUri ERROR: $e\n$st');
      rethrow;
    }
  }

  /// Clears only the saved SAF tree URI (used when switching back to POSIX storage).
  static Future<void> clearSavedSafTreeUri() async {
    if (!Platform.isAndroid) return;
    try {
      final f = _safTreePointerFile();
      if (await f.exists()) {
        await f.delete();
        debugPrint('[Hydroxy Storage] clearSavedSafTreeUri: deleted ${f.path}');
      }
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] clearSavedSafTreeUri ERROR: $e\n$st');
    }
  }

  /// Clears the saved `Hydroxy Torrent` root pointer and SAF tree URI so the
  /// storage setup screen appears again on the next launch.
  static Future<void> clearSavedRootPath() async {
    if (!Platform.isAndroid) return;
    try {
      final f = _pointerFile();
      if (await f.exists()) {
        await f.delete();
        debugPrint('[Hydroxy Storage] clearSavedRootPath: deleted ${f.path}');
      }
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] clearSavedRootPath ERROR: $e\n$st');
    }
    await clearSavedSafTreeUri();
  }

  /// Launches Android's system folder picker (`ACTION_OPEN_DOCUMENT_TREE`) so the
  /// user can grant persistent read/write access to any SD card folder.
  static Future<SafTreeSelection?> pickSafTree() async {
    if (!Platform.isAndroid) return null;
    try {
      final raw = await _channel.invokeMapMethod<String, String>('pickSafTree');
      debugPrint('[Hydroxy Storage] pickSafTree => $raw');
      if (raw == null) return null;
      final uri = raw['tree_uri'];
      if (uri == null || uri.trim().isEmpty) return null;
      return SafTreeSelection(
        treeUri: uri.trim(),
        displayName: (raw['display_name'] ?? uri).trim(),
      );
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] pickSafTree ERROR: $e\n$st');
      rethrow;
    }
  }

  /// Checks whether our persisted SAF permission for [treeUri] is still valid
  /// and writable (returns false if the SD card was ejected or revoked).
  static Future<bool> hasSafTreePermission(String treeUri) async {
    if (!Platform.isAndroid) return false;
    try {
      final ok = await _channel.invokeMethod<bool>('hasSafTreePermission', {
        'tree_uri': treeUri,
      });
      debugPrint('[Hydroxy Storage] hasSafTreePermission => $ok');
      return ok ?? false;
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] hasSafTreePermission ERROR: $e\n$st');
      return false;
    }
  }

  /// Opens (or creates) a file inside the SAF tree at [relativePath] and returns
  /// a detached Unix file descriptor (`fd`) for Rust to take ownership of.
  static Future<int> openSafFile({
    required String treeUri,
    required String relativePath,
    required bool write,
    required bool create,
    bool truncate = false,
  }) async {
    final fd = await _channel.invokeMethod<int>('openSafFile', {
      'tree_uri': treeUri,
      'relative_path': relativePath,
      'write': write,
      'create': create,
      'truncate': truncate,
    });
    if (fd == null || fd < 0) {
      throw StateError('Android openSafFile returned invalid fd: $fd');
    }
    return fd;
  }

  static Future<bool> safExists({
    required String treeUri,
    required String relativePath,
  }) async {
    final ok = await _channel.invokeMethod<bool>('safExists', {
      'tree_uri': treeUri,
      'relative_path': relativePath,
    });
    return ok ?? false;
  }

  static Future<bool> safMkdirs({
    required String treeUri,
    required String relativePath,
  }) async {
    final ok = await _channel.invokeMethod<bool>('safMkdirs', {
      'tree_uri': treeUri,
      'relative_path': relativePath,
    });
    return ok ?? false;
  }

  static Future<List<Map<String, dynamic>>> safListDir({
    required String treeUri,
    required String relativePath,
  }) async {
    final raw = await _channel.invokeListMethod<dynamic>('safListDir', {
      'tree_uri': treeUri,
      'relative_path': relativePath,
    });
    if (raw == null) return const [];
    return raw
        .whereType<Map<dynamic, dynamic>>()
        .map(
          (m) => <String, dynamic>{
            'name': (m['name'] ?? '').toString(),
            'is_dir': m['is_dir'] == true,
          },
        )
        .toList();
  }

  static Future<bool> safDelete({
    required String treeUri,
    required String relativePath,
  }) async {
    final ok = await _channel.invokeMethod<bool>('safDelete', {
      'tree_uri': treeUri,
      'relative_path': relativePath,
    });
    return ok ?? false;
  }

  /// Returns true if the app has `MANAGE_EXTERNAL_STORAGE` (Android 11+) or
  /// `WRITE_EXTERNAL_STORAGE` (Android <= 10). Always true on non-Android platforms.
  static Future<bool> hasAllFilesAccess() async {
    if (!Platform.isAndroid) return true;
    try {
      final granted = await _channel.invokeMethod<bool>('hasAllFilesAccess');
      debugPrint('[Hydroxy Storage] hasAllFilesAccess => $granted');
      return granted ?? false;
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] hasAllFilesAccess ERROR: $e\n$st');
      return false;
    }
  }

  /// Opens Android's "All Files Access" settings page (Android 11+) or legacy
  /// storage permission prompt (Android <= 10) and returns whether access was granted.
  static Future<bool> requestAllFilesAccess() async {
    if (!Platform.isAndroid) return true;
    try {
      final granted = await _channel.invokeMethod<bool>(
        'requestAllFilesAccess',
      );
      debugPrint('[Hydroxy Storage] requestAllFilesAccess => $granted');
      return granted ?? false;
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] requestAllFilesAccess ERROR: $e\n$st');
      return false;
    }
  }

  /// Returns candidate `Hydroxy Torrent` root folders on Internal Storage and SD Card.
  static Future<AndroidStorageRoots> getStorageRoots() async {
    if (!Platform.isAndroid) return const AndroidStorageRoots();
    try {
      final raw = await _channel.invokeMapMethod<String, String>(
        'getStorageRoots',
      );
      debugPrint('[Hydroxy Storage] getStorageRoots => $raw');
      return AndroidStorageRoots(
        internalRoot: raw?['internal_root'],
        sdCardRoot: raw?['sd_card_root'],
        sdCardRootWritable: raw?['sd_card_root_writable'] == 'true',
        sdCardAppRoot: raw?['sd_card_app_root'],
      );
    } catch (e, st) {
      debugPrint('[Hydroxy Storage] getStorageRoots ERROR: $e\n$st');
      return const AndroidStorageRoots();
    }
  }
}
