import 'dart:io';

import 'package:hydrated_bloc/hydrated_bloc.dart';
import 'package:path_provider/path_provider.dart';

/// Initializes [HydratedBloc.storage] inside `<ApplicationSupportDir>/hydration`
/// (matching TorrentsDigger's hydration layout across Linux, Flatpak, Android,
/// Windows, and macOS).
Future<void> initHydroxyHydratedStorage() async {
  final supportDir = await getApplicationSupportDirectory();
  final hydrationDir = Directory(
    '${supportDir.path}${Platform.pathSeparator}hydration',
  );
  if (!hydrationDir.existsSync()) {
    await hydrationDir.create(recursive: true);
  }
  HydratedBloc.storage = await HydratedStorage.build(
    storageDirectory: HydratedStorageDirectory(hydrationDir.path),
  );
}
