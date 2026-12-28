import 'package:flutter/foundation.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:ftc_updates/ftc_updates.dart';
import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/themes/app_theme.dart';

const String kHydroxyGitLabTagsApiUrl =
    'https://gitlab.com/api/v4/projects/ForTheCommunity%2FHydroxy_Torrent/repository/tags';
const String kHydroxyGitHubTagsApiUrl =
    'https://api.github.com/repos/ForTheCommunity/Hydroxy_Torrent/tags';
const String kHydroxyGitLabChangelogUrl =
    'https://gitlab.com/ForTheCommunity/Hydroxy_Torrent/-/raw/main/CHANGELOG.md?ref_type=heads';
const String kHydroxyGitHubChangelogUrl =
    'https://raw.githubusercontent.com/ForTheCommunity/Hydroxy_Torrent/refs/heads/main/CHANGELOG.md';
const String kHydroxyGitLabReleasesUrl =
    'https://gitlab.com/ForTheCommunity/Hydroxy_Torrent/-/releases';
const String kHydroxyGitHubReleasesUrl =
    'https://github.com/ForTheCommunity/Hydroxy_Torrent/releases';
const String kHydroxyFlathubUrl =
    'https://flathub.org/apps/io.gitlab.ForTheCommunity.hydroxy_torrent';

/// Builds a [CosmicConfig] for HydroxyTorrent Flutter clients (`hydroxide` and
/// `hydroxy_rc`), using platform-aware install sources without importing
/// `dart:io`.
CosmicConfig buildHydroxyCosmicConfig({
  required String appId,
  required String appName,
  required String fallbackVersion,
  String? flatpakId,
  CosmicHttpGet? httpGet,
  Duration cacheTtl = const Duration(hours: 12),
}) {
  return CosmicConfig(
    appId: appId,
    httpGet: httpGet,
    cacheTtl: cacheTtl,
    updateConfig: AppUpdateConfig(
      appName: appName,
      fallbackVersion: fallbackVersion,
      tagsUrls: const [kHydroxyGitLabTagsApiUrl, kHydroxyGitHubTagsApiUrl],
      changelogUrls: const [
        kHydroxyGitLabChangelogUrl,
        kHydroxyGitHubChangelogUrl,
      ],
      fallbackChangelogText:
          'A new release of $appName is available with performance improvements and bug fixes.',
      bannerHelpTextBuilder: (detectedSource) {
        if (kIsWeb) {
          return 'Update your HydroxyTorrent daemon to get the latest Web UI.';
        }
        switch (detectedSource) {
          case InstallSourceGuess.fDroidOrApk:
            return 'Download the latest APK from GitLab or GitHub releases.';
          case InstallSourceGuess.flatpak:
            return 'Update via Flathub / Flatpak or download from GitLab releases.';
          case InstallSourceGuess.appImage:
          case InstallSourceGuess.linuxGeneral:
            return 'Update via Flatpak, AppImage, or download from GitLab releases.';
          case InstallSourceGuess.windows:
            return 'Download the latest Windows installer from GitLab or GitHub releases.';
          case InstallSourceGuess.other:
            return 'Download the latest release from GitLab or GitHub.';
        }
      },
      whereToUpdateHeaderBuilder: (detectedSource) {
        if (kIsWeb) {
          return 'This Web UI is bundled with the HydroxyTorrent daemon:';
        }
        switch (detectedSource) {
          case InstallSourceGuess.fDroidOrApk:
            return 'Download the latest Android APK from releases:';
          case InstallSourceGuess.flatpak:
          case InstallSourceGuess.appImage:
          case InstallSourceGuess.linuxGeneral:
            return 'Update from Flathub or GitLab / GitHub releases:';
          case InstallSourceGuess.windows:
            return 'Download the latest Windows installer from releases:';
          case InstallSourceGuess.other:
            return 'Choose your installation source below to update:';
        }
      },
      sourcesBuilder: (detectedSource) {
        if (kIsWeb) {
          return const [
            UpdateSourceItem(
              icon: Icons.dns_rounded,
              title: 'HydroxyTorrent Daemon Releases',
              isDetected: true,
              description:
                  'Update your HydroxyTorrent daemon binary to the latest release to receive the newest Web UI.',
              linkActionText: 'Open GitLab Releases',
              linkUrl: kHydroxyGitLabReleasesUrl,
            ),
          ];
        }

        switch (detectedSource) {
          case InstallSourceGuess.fDroidOrApk:
            return const [
              UpdateSourceItem(
                icon: Icons.install_mobile_rounded,
                title: 'Direct APK (GitLab Releases)',
                isDetected: true,
                description:
                    'Download the latest standalone .apk file directly from the official GitLab releases page.',
                linkActionText: 'Download APK from GitLab',
                linkUrl: kHydroxyGitLabReleasesUrl,
              ),
              UpdateSourceItem(
                icon: Icons.cloud_download_outlined,
                title: 'GitHub Mirror Releases',
                isDetected: false,
                description:
                    'Alternatively, download the latest .apk from the GitHub mirror releases page.',
                linkActionText: 'Open GitHub Releases',
                linkUrl: kHydroxyGitHubReleasesUrl,
              ),
            ];
          case InstallSourceGuess.flatpak:
          case InstallSourceGuess.appImage:
          case InstallSourceGuess.linuxGeneral:
            return [
              if (flatpakId != null)
                UpdateSourceItem(
                  icon: Icons.inventory_2_outlined,
                  title: 'Flathub (Flatpak)',
                  isDetected: detectedSource == InstallSourceGuess.flatpak,
                  description:
                      'If you installed $appName via Flatpak, update using your Software Center or run:',
                  command: 'flatpak update $flatpakId',
                  linkActionText: 'Open Flathub Page',
                  linkUrl: kHydroxyFlathubUrl,
                ),
              UpdateSourceItem(
                icon: Icons.cloud_download_outlined,
                title: 'GitLab Releases (AppImage / .flatpak / .tar)',
                isDetected: detectedSource == InstallSourceGuess.appImage,
                description:
                    'Download the latest AppImage, Flatpak bundle, or Linux archive directly from GitLab releases.',
                linkActionText: 'Download from GitLab Releases',
                linkUrl: kHydroxyGitLabReleasesUrl,
              ),
              const UpdateSourceItem(
                icon: Icons.code_rounded,
                title: 'GitHub Mirror Releases',
                isDetected: false,
                description:
                    'Download the latest Linux release package from the GitHub mirror.',
                linkActionText: 'Open GitHub Releases',
                linkUrl: kHydroxyGitHubReleasesUrl,
              ),
            ];
          case InstallSourceGuess.windows:
            return const [
              UpdateSourceItem(
                icon: Icons.window_rounded,
                title: 'GitLab Releases (.exe / .zip)',
                isDetected: true,
                description:
                    'Download the latest Windows installer or portable archive from the GitLab releases page.',
                linkActionText: 'Download from GitLab',
                linkUrl: kHydroxyGitLabReleasesUrl,
              ),
              UpdateSourceItem(
                icon: Icons.code_rounded,
                title: 'GitHub Mirror Releases',
                isDetected: false,
                description:
                    'Download the latest Windows release from the GitHub mirror.',
                linkActionText: 'Open GitHub Releases',
                linkUrl: kHydroxyGitHubReleasesUrl,
              ),
            ];
          case InstallSourceGuess.other:
            return const [
              UpdateSourceItem(
                icon: Icons.cloud_download_outlined,
                title: 'GitLab Releases',
                isDetected: true,
                description:
                    'Download the latest release package directly from official GitLab releases.',
                linkActionText: 'Open GitLab Releases',
                linkUrl: kHydroxyGitLabReleasesUrl,
              ),
              UpdateSourceItem(
                icon: Icons.code_rounded,
                title: 'GitHub Mirror Releases',
                isDetected: false,
                description:
                    'Download the latest release package from the GitHub mirror.',
                linkActionText: 'Open GitHub Releases',
                linkUrl: kHydroxyGitHubReleasesUrl,
              ),
            ];
        }
      },
    ),
  );
}

/// Maps HydroxyTorrent's [AppTheme] onto `ftc_updates`'s [CosmicTheme].
CosmicTheme cosmicThemeFromAppTheme(AppTheme colors) {
  final primaryAccent = colors.tabBarActiveIndicatorColor;
  return CosmicTheme(
    dialogBackgroundColor: colors.popupMenuBackgroundColor,
    cardColor: colors.dataCardBackgroundColor,
    accentColor: primaryAccent,
    warningColor: colors.accentAmberColor,
    primaryTextColor: colors.tablePrimaryTextColor,
    secondaryTextColor: colors.tableSecondaryTextColor,
    borderColor: colors.popupMenuBorderColor,
    ctaBackgroundColor: colors.authButtonBackgroundColor,
    ctaForegroundColor: colors.authButtonTextColor,
    ctaBorderColor: colors.authButtonBackgroundColor,
  );
}

/// Shared themed [CosmicOrbButton] for HydroxyTorrent top bars.
class HydroxyCosmicOrb extends StatelessWidget {
  final double size;
  final EdgeInsetsGeometry padding;

  const HydroxyCosmicOrb({
    super.key,
    this.size = 28,
    this.padding = EdgeInsets.zero,
  });

  @override
  Widget build(BuildContext context) {
    return CosmicOrbButton(
      size: size,
      padding: padding,
      theme: cosmicThemeFromAppTheme(context.appColors),
    );
  }
}

/// Triggers startup community updates fetch + silent app update check if the
/// corresponding BLoCs are present in the widget tree.
void triggerHydroxyStartupUpdateChecks(BuildContext context) {
  try {
    context.read<CommunityUpdatesBloc>().add(
      const CommunityUpdatesEvent.fetchIfStale(),
    );
  } catch (_) {}

  try {
    context.read<AppUpdateCubit>().checkOnStartup();
  } catch (_) {}
}

/// Manually checks for app updates and shows the update dialog or a snackbar.
Future<void> checkForUpdatesWithFeedback(BuildContext context) async {
  final backend = context.read<HydroxyBackend>();
  final config = backend.cosmicConfig;
  if (config == null) return;

  AppUpdateCubit? cubit;
  try {
    cubit = context.read<AppUpdateCubit>();
  } catch (_) {}

  final messenger = ScaffoldMessenger.maybeOf(context);
  final theme = cosmicThemeFromAppTheme(context.appColors);

  try {
    final result = cubit != null
        ? await cubit.checkForUpdate(silent: false, resetDismissed: true)
        : await checkForAppUpdate(config);
    if (!context.mounted || result == null) return;

    if (result.isUpdateAvailable) {
      await showUpdateAvailableDialog(
        context,
        config: config,
        currentVersion: result.currentVersion,
        latestVersion: result.latestVersion,
        theme: theme,
        onDismissForSession: cubit != null
            ? () => cubit!.dismissForSession()
            : null,
      );
    } else {
      messenger?.showSnackBar(
        SnackBar(
          content: Text(
            '${backend.appTitle} is up to date (${result.currentVersion}).',
          ),
          duration: const Duration(seconds: 3),
        ),
      );
    }
  } catch (_) {
    if (!context.mounted) return;
    messenger?.showSnackBar(
      const SnackBar(
        content: Text('Unable to check for updates right now.'),
        duration: Duration(seconds: 3),
      ),
    );
  }
}
