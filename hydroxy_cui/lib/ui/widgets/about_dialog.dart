import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/configs/cosmic_updates.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/themes/app_theme.dart';
import 'package:hydroxy_cui/ui/widgets/hydroxy_app_logo.dart';

class HydroxyAboutDialog extends StatelessWidget {
  const HydroxyAboutDialog({super.key});

  static Future<void> show(BuildContext context) {
    return showDialog<void>(
      context: context,
      builder: (_) => const HydroxyAboutDialog(),
    );
  }

  static Future<String> _loadAppVersion(String fallback) async {
    try {
      final jsonStr = await rootBundle.loadString('version.json');
      final data = jsonDecode(jsonStr) as Map<String, dynamic>;
      final version = data['version']?.toString();
      final build = data['build_number']?.toString();
      if (version != null && version.isNotEmpty) {
        if (build != null && build.isNotEmpty) {
          return 'v$version+$build';
        }
        return 'v$version';
      }
    } catch (_) {}
    return 'v$fallback';
  }

  Future<void> _openLink(BuildContext context, String url) async {
    bool opened = false;
    try {
      opened = await launchUrl(
        Uri.parse(url),
        mode: LaunchMode.externalApplication,
      );
    } catch (_) {
      opened = false;
    }
    if (!opened && context.mounted) {
      await Clipboard.setData(ClipboardData(text: url));
      if (!context.mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text('Unable to open URL. Copied to clipboard: $url'),
          duration: const Duration(seconds: 3),
        ),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.appColors;
    final backend = context.read<HydroxyBackend>();
    final accentColor = colors.accentBlueColor;

    return FutureBuilder<String>(
      future: _loadAppVersion(backend.appVersion),
      builder: (context, snapshot) {
        final displayVersion = snapshot.data ?? 'v${backend.appVersion}';
        return AlertDialog(
      backgroundColor: colors.popupMenuBackgroundColor,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(20),
        side: BorderSide(
          color: colors.popupMenuBorderColor.withValues(alpha: 0.7),
          width: 1,
        ),
      ),
      contentPadding: const EdgeInsets.fromLTRB(18, 20, 18, 14),
      actionsPadding: const EdgeInsets.fromLTRB(18, 0, 18, 16),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              // Application Icon
              const HydroxyAppLogo(size: 60, borderRadius: 16),
              const SizedBox(height: 12),

              // App Name
              Text(
                backend.appTitle,
                style: TextStyle(
                  color: colors.tablePrimaryTextColor,
                  fontSize: 20,
                  fontWeight: FontWeight.bold,
                  letterSpacing: 0.5,
                ),
              ),
              const SizedBox(height: 4),
              Text(
                backend.appSubtitle,
                style: TextStyle(
                  color: colors.tableSecondaryTextColor,
                  fontSize: 12,
                ),
              ),
              const SizedBox(height: 8),

              // Version Pill
              Container(
                padding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 4.5,
                ),
                decoration: BoxDecoration(
                  color: colors.dataCardBackgroundColor,
                  borderRadius: BorderRadius.circular(20),
                  border: Border.all(color: colors.dividerColor),
                ),
                child: Text(
                  displayVersion,
                  style: TextStyle(
                    color: colors.tableSecondaryTextColor,
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
              const SizedBox(height: 20),

              if (backend.cosmicConfig != null) ...[
                _buildActionCard(
                  colors: colors,
                  children: [
                    _buildActionTile(
                      colors: colors,
                      accentColor: accentColor,
                      icon: Icons.system_update_rounded,
                      title: 'Check for Updates',
                      subtitle: 'Check GitLab & GitHub releases',
                      onTap: () => checkForUpdatesWithFeedback(context),
                    ),
                  ],
                ),
                const SizedBox(height: 12),
              ],

              // Source Repositories
              _buildActionCard(
                colors: colors,
                children: [
                  _buildActionTile(
                    colors: colors,
                    accentColor: accentColor,
                    icon: Icons.code_rounded,
                    title: 'Source Code (Main Repo)',
                    subtitle: 'GitLab • ForTheCommunity',
                    onTap: () => _openLink(
                      context,
                      'https://gitlab.com/ForTheCommunity/Hydroxy_Torrent',
                    ),
                  ),
                  Divider(height: 1, color: colors.dividerColor),
                  _buildActionTile(
                    colors: colors,
                    accentColor: accentColor,
                    icon: Icons.code_rounded,
                    title: 'Source Code (Mirror Repo)',
                    subtitle: 'GitHub • ForTheCommunity',
                    onTap: () => _openLink(
                      context,
                      'https://github.com/ForTheCommunity/Hydroxy_Torrent',
                    ),
                  ),
                ],
              ),

              const SizedBox(height: 12),

              // Issue Tracker
              _buildActionCard(
                colors: colors,
                children: [
                  _buildActionTile(
                    colors: colors,
                    accentColor: accentColor,
                    icon: Icons.bug_report_rounded,
                    title: 'Issue Tracker',
                    subtitle: 'Bug reports & feature requests',
                    onTap: () => _openLink(
                      context,
                      'https://github.com/ForTheCommunity/Hydroxy_Torrent/issues',
                    ),
                  ),
                  Divider(height: 1, color: colors.dividerColor),
                  _buildActionTile(
                    colors: colors,
                    accentColor: accentColor,
                    icon: Icons.chat_rounded,
                    title: 'Matrix Chat Room',
                    subtitle: '#HydroxyTorrent:matrix.org',
                    onTap: () => _openLink(
                      context,
                      'https://matrix.to/#/#HydroxyTorrent:matrix.org',
                    ),
                  ),
                ],
              ),

              const SizedBox(height: 12),

              // Licenses
              _buildActionCard(
                colors: colors,
                children: [
                  _buildActionTile(
                    colors: colors,
                    accentColor: accentColor,
                    icon: Icons.gavel_rounded,
                    title: 'Project License',
                    subtitle: 'Unlicense • Public Domain',
                    onTap: () => _openLink(
                      context,
                      'https://gitlab.com/ForTheCommunity/Hydroxy_Torrent/-/blob/main/UNLICENSE',
                    ),
                  ),
                  Divider(height: 1, color: colors.dividerColor),
                  _buildActionTile(
                    colors: colors,
                    accentColor: accentColor,
                    icon: Icons.description_rounded,
                    title: 'Other Licenses',
                    subtitle: 'Third-party libraries & tools',
                    onTap: () => showLicensePage(
                      context: context,
                      applicationName: backend.appTitle,
                      applicationVersion: 'Version: $displayVersion',
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
      actions: [
        Center(
          child: TextButton(
            style: TextButton.styleFrom(
              backgroundColor: colors.dataCardBackgroundColor,
              padding: const EdgeInsets.symmetric(horizontal: 28, vertical: 10),
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(12),
                side: BorderSide(color: colors.dividerColor),
              ),
            ),
            onPressed: () => Navigator.pop(context),
            child: Text(
              'Close',
              style: TextStyle(
                color: colors.tablePrimaryTextColor,
                fontSize: 13.5,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
        ),
      ],
    );
      },
    );
  }

  Widget _buildActionCard({
    required AppTheme colors,
    required List<Widget> children,
  }) {
    return Container(
      decoration: BoxDecoration(
        color: colors.dataCardBackgroundColor,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: colors.dividerColor),
      ),
      child: Column(children: children),
    );
  }

  Widget _buildActionTile({
    required AppTheme colors,
    required Color accentColor,
    required IconData icon,
    required String title,
    required String subtitle,
    required VoidCallback onTap,
  }) {
    return Material(
      color: Colors.transparent,
      child: InkWell(
        borderRadius: BorderRadius.circular(14),
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
          child: Row(
            children: [
              Container(
                padding: const EdgeInsets.all(7),
                decoration: BoxDecoration(
                  color: accentColor.withValues(alpha: 0.14),
                  borderRadius: BorderRadius.circular(8),
                ),
                child: Icon(icon, size: 17, color: accentColor),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      title,
                      style: TextStyle(
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                        color: colors.tablePrimaryTextColor,
                      ),
                    ),
                    const SizedBox(height: 1.5),
                    Text(
                      subtitle,
                      style: TextStyle(
                        fontSize: 11,
                        color: colors.tableSecondaryTextColor,
                      ),
                    ),
                  ],
                ),
              ),
              Icon(
                Icons.open_in_new_rounded,
                size: 15,
                color: colors.tableSecondaryTextColor.withValues(alpha: 0.7),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
