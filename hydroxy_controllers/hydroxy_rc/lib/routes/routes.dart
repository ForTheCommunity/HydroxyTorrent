import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_rc/routes/routes_name.dart';
import 'package:hydroxy_rc/ui/screens/initial_screen.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';

class Routes {
  static Route<dynamic> generateRoute(RouteSettings settings) {
    switch (settings.name) {
      case RoutesName.initialScreen:
        final statusMessage = settings.arguments as String?;
        return MaterialPageRoute(
          builder: (context) => InitialScreen(statusMessage: statusMessage),
        );

      case RoutesName.mainScreen:
        return MaterialPageRoute(
          builder: (context) => MainScreen(
            onLoggedOut: () {
              Navigator.of(context).pushNamedAndRemoveUntil(
                RoutesName.initialScreen,
                (route) => false,
              );
            },
            onShutDown: (message) {
              Navigator.of(context).pushNamedAndRemoveUntil(
                RoutesName.initialScreen,
                (route) => false,
                arguments: message,
              );
            },
          ),
        );

      default:
        return MaterialPageRoute(
          builder: (context) {
            return const Scaffold(
              body: Center(child: Text("No Route Found..")),
            );
          },
        );
    }
  }
}
