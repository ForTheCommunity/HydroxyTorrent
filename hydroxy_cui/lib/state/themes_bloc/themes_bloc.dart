import 'package:bloc/bloc.dart';
import 'package:hydroxy_cui/themes/app_theme.dart';
import 'package:hydroxy_cui/themes/dark_theme.dart';
import 'package:hydroxy_cui/themes/dracula_theme.dart';
import 'package:hydroxy_cui/themes/light_theme.dart';
import 'package:hydroxy_cui/themes/matrix_theme.dart';
import 'package:hydroxy_cui/themes/nord_theme.dart';
import 'package:hydroxy_cui/themes/pure_black_theme.dart';

part 'themes_event.dart';
part 'themes_state.dart';

class ThemesBloc extends Bloc<ThemesEvent, ThemesState> {
  static final List<AppTheme> availableThemes = [
    PureBlackTheme(),
    DarkTheme(),
    MatrixTheme(),
    NordTheme(),
    DraculaTheme(),
    LightTheme(),
  ];

  static AppTheme themeForCode(String code) {
    for (final theme in availableThemes) {
      if (theme.themeCode == code) return theme;
    }
    return PureBlackTheme();
  }

  ThemesBloc() : super(ThemesState.fromTheme(PureBlackTheme())) {
    on<ChangeThemeEvent>((event, emit) {
      emit(ThemesState.fromTheme(event.appTheme));
    });

    on<ChangeThemeByCodeEvent>((event, emit) {
      final theme = themeForCode(event.themeCode);
      emit(ThemesState.fromTheme(theme));
    });
  }
}
