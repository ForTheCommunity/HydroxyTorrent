import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';

/// Educational card explaining the `Hydroxy Torrent/` directory layout so users
/// understand where downloads, `.torrent` files, resume state, and logs live.
class FolderGuideCard extends StatelessWidget {
  final AppTheme colors;

  const FolderGuideCard({super.key, required this.colors});

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: colors.dataCardBackgroundColor,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: colors.dividerColor),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Icon(
                Icons.info_outline_rounded,
                size: 16,
                color: colors.accentBlueColor,
              ),
              const SizedBox(width: 6),
              Text(
                'How "Hydroxy Torrent" Storage Works',
                style: TextStyle(
                  color: colors.tablePrimaryTextColor,
                  fontSize: 13,
                  fontWeight: FontWeight.bold,
                ),
              ),
            ],
          ),
          const SizedBox(height: 10),
          _folderRow(
            folder: 'downloads/',
            desc: 'All completed & active torrent files, visible in any file manager.',
          ),
          const SizedBox(height: 6),
          _folderRow(
            folder: 'dottorrents/',
            desc: 'Add .torrent files in category folders (e.g. General/) to auto-start.',
          ),
          const SizedBox(height: 6),
          _folderRow(
            folder: 'state/',
            desc: 'Saves piece progress (.hot_state) so downloads resume even after reinstalling.',
          ),
          const SizedBox(height: 6),
          _folderRow(
            folder: 'config/ & logs/',
            desc:
                'Portable settings and activity logs kept alongside your data.',
          ),
        ],
      ),
    );
  }

  Widget _folderRow({required String folder, required String desc}) {
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(Icons.folder_outlined, size: 14, color: colors.accentAmberColor),
        const SizedBox(width: 6),
        Expanded(
          child: RichText(
            text: TextSpan(
              style: TextStyle(
                color: colors.tableSecondaryTextColor,
                fontSize: 11.5,
                height: 1.35,
              ),
              children: [
                TextSpan(
                  text: '$folder ',
                  style: TextStyle(
                    color: colors.tablePrimaryTextColor,
                    fontFamily: 'monospace',
                    fontWeight: FontWeight.bold,
                  ),
                ),
                TextSpan(text: desc),
              ],
            ),
          ),
        ),
      ],
    );
  }
}

/// Warning or error banner displayed on the Android storage setup screen.
class StorageStatusBanner extends StatelessWidget {
  final AppTheme colors;
  final Color accent;
  final IconData icon;
  final String text;

  const StorageStatusBanner({
    super.key,
    required this.colors,
    required this.accent,
    required this.icon,
    required this.text,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: accent.withValues(alpha: 0.12),
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: accent.withValues(alpha: 0.5)),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(icon, size: 18, color: accent),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              text,
              style: TextStyle(
                color: colors.tablePrimaryTextColor,
                fontSize: 12,
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// Selectable card representing an Internal Storage or SD Card destination.
class StorageOptionCard extends StatelessWidget {
  final AppTheme colors;
  final IconData icon;
  final String title;
  final String subtitle;
  final String path;
  final bool selected;
  final VoidCallback onTap;

  const StorageOptionCard({
    super.key,
    required this.colors,
    required this.icon,
    required this.title,
    required this.subtitle,
    required this.path,
    required this.selected,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    return InkWell(
      borderRadius: BorderRadius.circular(8),
      onTap: onTap,
      child: Container(
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: colors.dataCardBackgroundColor,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(
            color: selected ? colors.accentGreenColor : colors.dividerColor,
            width: selected ? 1.5 : 1.0,
          ),
        ),
        child: Row(
          children: [
            Icon(
              icon,
              color: selected
                  ? colors.accentGreenColor
                  : colors.tableSecondaryTextColor,
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    title,
                    style: TextStyle(
                      color: colors.tablePrimaryTextColor,
                      fontWeight: FontWeight.bold,
                      fontSize: 14,
                    ),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    subtitle,
                    style: TextStyle(
                      color: colors.tableSecondaryTextColor,
                      fontSize: 11.5,
                    ),
                  ),
                  const SizedBox(height: 3),
                  Text(
                    path,
                    style: TextStyle(
                      color: colors.accentBlueColor,
                      fontSize: 11,
                      fontFamily: 'monospace',
                    ),
                  ),
                ],
              ),
            ),
            Icon(
              selected ? Icons.check_circle : Icons.circle_outlined,
              color: selected
                  ? colors.accentGreenColor
                  : colors.tableSecondaryTextColor,
              size: 20,
            ),
          ],
        ),
      ),
    );
  }
}
