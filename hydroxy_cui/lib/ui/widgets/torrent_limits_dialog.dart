import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/models/models.dart';

class TorrentLimitsResult {
  final int maxDownloadSpeedKbps;
  final int maxUploadSpeedKbps;
  final int maxPeers;

  const TorrentLimitsResult({
    required this.maxDownloadSpeedKbps,
    required this.maxUploadSpeedKbps,
    required this.maxPeers,
  });
}

class TorrentLimitsDialog extends StatefulWidget {
  final String title;
  final String? subtitle;
  final int initialMaxDownloadKbps;
  final int initialMaxUploadKbps;
  final int initialMaxPeers;

  const TorrentLimitsDialog({
    super.key,
    required this.title,
    this.subtitle,
    this.initialMaxDownloadKbps = 0,
    this.initialMaxUploadKbps = 0,
    this.initialMaxPeers = 0,
  });

  static Future<TorrentLimitsResult?> showForTorrent(
    BuildContext context,
    TorrentStructure torrent,
  ) {
    return showDialog<TorrentLimitsResult>(
      context: context,
      builder: (ctx) => TorrentLimitsDialog(
        title: 'Torrent Limits',
        subtitle: torrent.name,
        initialMaxDownloadKbps: torrent.maxDownloadSpeedKbps,
        initialMaxUploadKbps: torrent.maxUploadSpeedKbps,
        initialMaxPeers: torrent.maxPeers,
      ),
    );
  }

  static Future<TorrentLimitsResult?> showForTorrents(
    BuildContext context,
    List<TorrentStructure> torrents,
  ) {
    if (torrents.length == 1) {
      return showForTorrent(context, torrents.first);
    }
    final first = torrents.first;
    final sameDl = torrents.every(
      (t) => t.maxDownloadSpeedKbps == first.maxDownloadSpeedKbps,
    );
    final sameUl = torrents.every(
      (t) => t.maxUploadSpeedKbps == first.maxUploadSpeedKbps,
    );
    final samePeers = torrents.every((t) => t.maxPeers == first.maxPeers);

    return showDialog<TorrentLimitsResult>(
      context: context,
      builder: (ctx) => TorrentLimitsDialog(
        title: 'Torrent Limits (${torrents.length} selected)',
        subtitle: 'Applies to all ${torrents.length} selected torrents',
        initialMaxDownloadKbps: sameDl ? first.maxDownloadSpeedKbps : 0,
        initialMaxUploadKbps: sameUl ? first.maxUploadSpeedKbps : 0,
        initialMaxPeers: samePeers ? first.maxPeers : 0,
      ),
    );
  }

  @override
  State<TorrentLimitsDialog> createState() => _TorrentLimitsDialogState();
}

class _TorrentLimitsDialogState extends State<TorrentLimitsDialog> {
  late final TextEditingController _dlController;
  late final TextEditingController _ulController;
  late final TextEditingController _peersController;

  @override
  void initState() {
    super.initState();
    _dlController = TextEditingController(
      text: widget.initialMaxDownloadKbps.toString(),
    );
    _ulController = TextEditingController(
      text: widget.initialMaxUploadKbps.toString(),
    );
    _peersController = TextEditingController(
      text: widget.initialMaxPeers.toString(),
    );
  }

  @override
  void dispose() {
    _dlController.dispose();
    _ulController.dispose();
    _peersController.dispose();
    super.dispose();
  }

  void _submit() {
    final dl = (int.tryParse(_dlController.text.trim()) ?? 0).clamp(0, 100000000);
    final ul = (int.tryParse(_ulController.text.trim()) ?? 0).clamp(0, 100000000);
    final peers = (int.tryParse(_peersController.text.trim()) ?? 0).clamp(0, 10000);
    Navigator.of(context).pop(
      TorrentLimitsResult(
        maxDownloadSpeedKbps: dl,
        maxUploadSpeedKbps: ul,
        maxPeers: peers,
      ),
    );
  }

  Widget _buildNumberField({
    required TextEditingController controller,
    required String label,
    required String helper,
    required String suffix,
    required IconData icon,
    required Color iconColor,
  }) {
    final colors = context.appColors;
    return TextField(
      controller: controller,
      keyboardType: TextInputType.number,
      inputFormatters: [FilteringTextInputFormatter.digitsOnly],
      style: TextStyle(color: colors.tablePrimaryTextColor, fontSize: 13),
      onSubmitted: (_) => _submit(),
      decoration: InputDecoration(
        labelText: label,
        helperText: helper,
        helperStyle: TextStyle(
          color: colors.tableSecondaryTextColor,
          fontSize: 11,
        ),
        labelStyle: TextStyle(
          color: colors.dataLabelTextColor,
          fontSize: 12.5,
        ),
        suffixText: suffix,
        suffixStyle: TextStyle(
          color: colors.tableSecondaryTextColor,
          fontSize: 12,
        ),
        prefixIcon: Icon(icon, size: 18, color: iconColor),
        filled: true,
        fillColor: colors.searchBarBackgroundColor,
        contentPadding: const EdgeInsets.symmetric(
          horizontal: 12,
          vertical: 10,
        ),
        border: OutlineInputBorder(
          borderRadius: BorderRadius.circular(8),
          borderSide: BorderSide(color: colors.dividerColor),
        ),
        enabledBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(8),
          borderSide: BorderSide(color: colors.dividerColor),
        ),
        focusedBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(8),
          borderSide: BorderSide(color: colors.accentBlueColor),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.appColors;

    return AlertDialog(
      backgroundColor: colors.popupMenuBackgroundColor,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(12),
        side: BorderSide(color: colors.popupMenuBorderColor),
      ),
      title: Row(
        children: [
          Icon(Icons.speed_rounded, color: colors.accentBlueColor, size: 22),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              widget.title,
              style: TextStyle(
                color: colors.tablePrimaryTextColor,
                fontSize: 16,
                fontWeight: FontWeight.bold,
              ),
              overflow: TextOverflow.ellipsis,
            ),
          ),
        ],
      ),
      content: SizedBox(
        width: 360,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (widget.subtitle != null && widget.subtitle!.isNotEmpty) ...[
                Text(
                  widget.subtitle!,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: colors.tableSecondaryTextColor,
                    fontSize: 12,
                  ),
                ),
                const SizedBox(height: 14),
              ],
              _buildNumberField(
                controller: _dlController,
                label: 'Max Download Speed',
                helper: '0 = Unlimited (uses global limit)',
                suffix: 'KB/s',
                icon: Icons.arrow_downward_rounded,
                iconColor: colors.downloadSpeedColor,
              ),
              const SizedBox(height: 14),
              _buildNumberField(
                controller: _ulController,
                label: 'Max Upload Speed',
                helper: '0 = Unlimited (uses global limit)',
                suffix: 'KB/s',
                icon: Icons.arrow_upward_rounded,
                iconColor: colors.uploadSpeedColor,
              ),
              const SizedBox(height: 14),
              _buildNumberField(
                controller: _peersController,
                label: 'Max Peer Connections',
                helper: '0 = Inherit global per-torrent default',
                suffix: 'peers',
                icon: Icons.people_outline_rounded,
                iconColor: colors.accentBlueColor,
              ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () {
            _dlController.text = '0';
            _ulController.text = '0';
            _peersController.text = '0';
          },
          child: Text(
            'Reset',
            style: TextStyle(color: colors.tableSecondaryTextColor),
          ),
        ),
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: Text(
            'Cancel',
            style: TextStyle(color: colors.tableSecondaryTextColor),
          ),
        ),
        ElevatedButton(
          style: ElevatedButton.styleFrom(
            backgroundColor: colors.accentBlueColor,
            foregroundColor: Colors.white,
          ),
          onPressed: _submit,
          child: const Text('Save'),
        ),
      ],
    );
  }
}

/// Formats a per-torrent speed limit (KB/s) for display.
String formatTorrentSpeedLimit(int kbps) {
  if (kbps <= 0) return '∞ (Global)';
  if (kbps >= 1024) {
    final mbps = kbps / 1024.0;
    return '${mbps.toStringAsFixed(mbps == mbps.roundToDouble() ? 0 : 1)} MB/s';
  }
  return '$kbps KB/s';
}

/// Formats a per-torrent peer limit for display.
String formatTorrentPeerLimit(int maxPeers) {
  if (maxPeers <= 0) return 'Default (Global)';
  return '$maxPeers peers';
}
