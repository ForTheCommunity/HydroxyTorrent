import 'dart:io';

import 'package:flutter/widgets.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';
import 'package:hydroxy_torrent/app/hydroxide_app.dart';
import 'package:hydroxy_torrent/backend/rust_engine_backend.dart';
import 'package:hydroxy_torrent/bootstrap/android_storage_bootstrap.dart';
import 'package:hydroxy_torrent/src/rust/frb_generated.dart';
import 'package:hydroxy_torrent/ui/android_storage_setup/android_storage_bootstrap_app.dart';

Future<void> main(List<String> args) async {
  WidgetsFlutterBinding.ensureInitialized();
  if (await IncomingLinkService.instance.initialize(
    appId: 'hydroxy_torrent',
    args: args,
  )) {
    return;
  }
  await RustLib.init();
  await initHydroxyHydratedStorage();

  if (Platform.isAndroid) {
    final status = await checkAndroidStorageBootstrap();
    if (!status.isReady) {
      runApp(
        AndroidStorageBootstrapApp(
          initialHasAccess: status.hasAllFilesAccess,
          missingRootWarning: status.missingRootWarning,
        ),
      );
      return;
    }

    final backend = RustEngineBackend();
    await backend.initialize(
      customRootDir: status.rootDir,
      customDownloadDir: status.downloadDir,
      externalRootDir: status.externalRootDir,
      safTreeUri: status.safTreeUri,
    );
    runApp(HydroxideApp(backend: backend));
    return;
  }

  final backend = RustEngineBackend();
  await backend.initialize();

  runApp(HydroxideApp(backend: backend));
}
