import 'package:material_ui/material_ui.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_rc/network/api.dart';
import 'package:hydroxy_rc/routes/routes.dart';
import 'package:hydroxy_rc/routes/routes_name.dart';
import 'package:hydroxy_rc/state/auth_bloc/auth_bloc.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';

Future<void> main() async {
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
            ],
            child: BlocBuilder<ThemesBloc, ThemesState>(
              builder: (context, state) {
                return MaterialApp(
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
