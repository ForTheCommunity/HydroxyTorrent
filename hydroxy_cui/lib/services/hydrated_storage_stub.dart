import 'package:hydrated_bloc/hydrated_bloc.dart';

/// Initializes [HydratedBloc.storage] for Web targets.
Future<void> initHydroxyHydratedStorage() async {
  HydratedBloc.storage = await HydratedStorage.build(
    storageDirectory: HydratedStorageDirectory.web,
  );
}
