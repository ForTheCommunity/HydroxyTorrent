import 'dart:io';

import 'package:hydroxy_torrent/backend/android_storage_channel.dart';

/// Result of checking whether Android storage permissions and a previously
/// selected `Hydroxy Torrent` folder (POSIX or SAF) are ready to launch.
class AndroidBootstrapStatus {
  final bool isReady;
  final bool hasAllFilesAccess;
  final String? rootDir;
  final String? downloadDir;
  final String? safTreeUri;
  final String? missingRootWarning;

  const AndroidBootstrapStatus({
    required this.isReady,
    required this.hasAllFilesAccess,
    this.rootDir,
    this.downloadDir,
    this.safTreeUri,
    this.missingRootWarning,
  });
}

/// Evaluates saved Android storage state before starting the Rust engine.
Future<AndroidBootstrapStatus> checkAndroidStorageBootstrap() async {
  final hasAccess = await AndroidStorageChannel.hasAllFilesAccess();
  final savedRoot = await AndroidStorageChannel.loadSavedRootPath();
  final savedSafTree = await AndroidStorageChannel.loadSavedSafTreeUri();

  final isSafRoot = savedRoot != null && savedRoot.startsWith('saf://');
  final savedRootAccessible =
      savedRoot != null && (isSafRoot || await Directory(savedRoot).exists());
  final safAccessible = (savedSafTree == null && !isSafRoot) ||
      (savedSafTree != null &&
          await AndroidStorageChannel.hasSafTreePermission(savedSafTree));

  if (!hasAccess || !savedRootAccessible || !safAccessible) {
    String? missingWarning;
    if (savedRoot != null && !savedRootAccessible) {
      missingWarning = savedRoot;
    } else if ((savedSafTree != null || isSafRoot) && !safAccessible) {
      missingWarning =
          'Selected SD Card folder (permission revoked or SD card ejected)';
    }
    return AndroidBootstrapStatus(
      isReady: false,
      hasAllFilesAccess: hasAccess,
      missingRootWarning: missingWarning,
    );
  }

  final downloadDir =
      savedRoot == 'saf://' ? 'saf://downloads' : '$savedRoot/downloads';

  return AndroidBootstrapStatus(
    isReady: true,
    hasAllFilesAccess: hasAccess,
    rootDir: savedRoot,
    downloadDir: downloadDir,
    safTreeUri: savedSafTree,
  );
}
