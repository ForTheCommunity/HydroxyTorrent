import 'dart:io';
import 'dart:ui';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';
import 'package:hydroxy_torrent/backend/rust_engine_backend.dart';

/// Root application widget hosting the shared [MainScreen] UI wired to the
/// in-process [RustEngineBackend].
class HydroxideApp extends StatefulWidget {
  final RustEngineBackend backend;

  const HydroxideApp({super.key, required this.backend});

  @override
  State<HydroxideApp> createState() => _HydroxideAppState();
}

class _HydroxideAppState extends State<HydroxideApp> {
  late final AppLifecycleListener _lifecycleListener;

  @override
  void initState() {
    super.initState();
    _lifecycleListener = AppLifecycleListener(
      onExitRequested: () async {
        await widget.backend.shutdown();
        return AppExitResponse.exit;
      },
    );
  }

  @override
  void dispose() {
    _lifecycleListener.dispose();
    super.dispose();
  }

  Future<void> _exitApp() async {
    if (Platform.isAndroid || Platform.isIOS) {
      await SystemNavigator.pop();
    } else {
      exit(0);
    }
  }

  @override
  Widget build(BuildContext context) {
    return RepositoryProvider<HydroxyBackend>.value(
      value: widget.backend,
      child: Builder(
        builder: (context) {
          return MultiBlocProvider(
            providers: [
              BlocProvider(create: (_) => ThemesBloc()),
              BlocProvider(
                create: (ctx) =>
                    TorrentsBloc(backend: ctx.read<HydroxyBackend>()),
              ),
              BlocProvider(
                create: (_) =>
                    CommunityUpdatesBloc(config: widget.backend.cosmicConfig),
              ),
              BlocProvider(
                create: (_) =>
                    AppUpdateCubit(config: widget.backend.cosmicConfig),
              ),
            ],
            child: BlocBuilder<ThemesBloc, ThemesState>(
              builder: (context, state) {
                return MaterialApp(
                  title: 'Hydroxide',
                  theme: context.appColors.toThemeData(),
                  debugShowCheckedModeBanner: false,
                  home: MainScreen(onShutDown: (_) => _exitApp()),
                );
              },
            ),
          );
        },
      ),
    );
  }
}
