import 'package:material_ui/material_ui.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_rc/network/api.dart';
import 'package:hydroxy_rc/routes/routes.dart';
import 'package:hydroxy_rc/routes/routes_name.dart';
import 'package:hydroxy_rc/state/auth_bloc/auth_bloc.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';

Future<void> main(List<String> args) async {
  WidgetsFlutterBinding.ensureInitialized();
  HydroxyAppLogo.useRemoteLogo = true;
  if (await IncomingLinkService.instance.initialize(
    appId: 'hydroxy_rc',
    args: args,
  )) {
    return;
  }
  await initHydroxyHydratedStorage();
  runApp(const MyApp());
}

class MyApp extends StatelessWidget {
  const MyApp({super.key});

  @override
  Widget build(BuildContext context) {
    return RepositoryProvider<HydroxyBackend>(
      create: (_) => HttpDaemonBackend(),
      child: Builder(
        builder: (context) {
          return MultiBlocProvider(
            providers: [
              BlocProvider(create: (_) => ThemesBloc()),
              BlocProvider(create: (_) => AuthBloc()),
              BlocProvider(
                create: (ctx) =>
                    TorrentsBloc(backend: ctx.read<HydroxyBackend>()),
              ),
              BlocProvider(
                create: (ctx) => CommunityUpdatesBloc(
                  config: ctx.read<HydroxyBackend>().cosmicConfig!,
                ),
              ),
              BlocProvider(
                create: (ctx) => AppUpdateCubit(
                  config: ctx.read<HydroxyBackend>().cosmicConfig!,
                ),
              ),
            ],
            child: BlocBuilder<ThemesBloc, ThemesState>(
              builder: (context, state) {
                return MaterialApp(
                  title: 'Hydroxy RC',
                  theme: context.appColors.toThemeData(),
                  debugShowCheckedModeBanner: false,
                  initialRoute: RoutesName.initialScreen,
                  onGenerateRoute: Routes.generateRoute,
                );
              },
            ),
          );
        },
      ),
    );
  }
}
