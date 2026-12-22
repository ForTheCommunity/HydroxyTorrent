import 'package:material_ui/material_ui.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_cui/state/themes_bloc/themes_bloc.dart';
import 'package:hydroxy_cui/themes/app_theme.dart';
import 'package:hydroxy_cui/themes/pure_black_theme.dart';

extension AppThemeExtension on BuildContext {
  AppTheme get appColors {
    try {
      return watch<ThemesBloc>().state.currentAppTheme;
    } catch (_) {
      return PureBlackTheme();
    }
  }
}
