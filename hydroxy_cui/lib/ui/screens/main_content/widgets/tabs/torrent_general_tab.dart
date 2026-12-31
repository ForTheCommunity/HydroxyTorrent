import 'dart:math' as math;

import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/configs/converter.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/models/models.dart';
import 'package:hydroxy_cui/state/torrents_bloc/torrents_bloc.dart';
import 'package:hydroxy_cui/ui/screens/main_content/models/torrent_structure_ext.dart';
import 'package:hydroxy_cui/ui/screens/main_content/widgets/torrent_piece_map.dart';
import 'package:hydroxy_cui/ui/widgets/torrent_limits_dialog.dart';

class TorrentGeneralTab extends StatelessWidget {
  final TorrentStructure torrent;

  const TorrentGeneralTab({super.key, required this.torrent});

  @override
  Widget build(BuildContext context) {
    final colors = context.appColors;
    final pieceLength = torrent.totalPiecesCount > 0
        ? (torrent.sizeBytes / torrent.totalPiecesCount).round()
        : 0;
    final remainingBytes = math.max(
      0,
      torrent.sizeBytes - torrent.downloadedBytes,
    );

    return SingleChildScrollView(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // Progress Section
          Row(
            children: [
              SizedBox(
                width: 80,
                child: Text(
                  'Progress:',
                  style: TextStyle(
                    color: colors.dataLabelTextColor,
                    fontSize: 12,
                  ),
                ),
              ),
              Expanded(
                child: ClipRRect(
                  borderRadius: BorderRadius.circular(2.0),
                  child: LinearProgressIndicator(
                    value: torrent.progressValue,
                    backgroundColor: colors.tableProgressBarTrackColor,
                    color: colors.tableProgressBarProgressColor,
                    minHeight: 14,
                  ),
                ),
              ),
              const SizedBox(width: 12),
              Text(
                torrent.progressPercentage,
                style: TextStyle(
                  color: colors.tablePrimaryTextColor,
                  fontSize: 12,
                  fontWeight: FontWeight.bold,
                ),
              ),
            ],
          ),
          const SizedBox(height: 4),
          Row(
            children: [
              const SizedBox(width: 80),
              Expanded(
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    Text(
                      '${formatBytesDynamic(torrent.downloadedBytes.toString())} of ${formatBytesDynamic(torrent.size)}',
                      style: TextStyle(
                        color: colors.tableSecondaryTextColor,
                        fontSize: 11,
                      ),
                    ),
                    Text(
                      torrent.progressValue >= 1.0
                          ? 'Completed'
                          : '${formatBytesDynamic(remainingBytes.toString())} left',
                      style: TextStyle(
                        color: colors.tableSecondaryTextColor,
                        fontSize: 11,
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
          const SizedBox(height: 10),

          // Horizontal Piece Map Section
          Row(
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              SizedBox(
                width: 80,
                child: Text(
                  'Pieces Map:',
                  style: TextStyle(
                    color: colors.dataLabelTextColor,
                    fontSize: 12,
                  ),
                ),
              ),
              Expanded(
                child: TorrentPieceMap(
                  infoHash: torrent.infoHash,
                  totalPieces: torrent.totalPiecesCount,
                  completedPieces: torrent.completedPiecesCount,
                  height: 16,
                  showStats: true,
                ),
              ),
            ],
          ),
          if (pieceLength > 0) ...[
            const SizedBox(height: 4),
            Row(
              children: [
                const SizedBox(width: 80),
                Expanded(
                  child: Text(
                    'Piece size: ${formatBytesDynamic(pieceLength.toString())}  •  ${torrent.totalPieces} total pieces',
                    style: TextStyle(
                      color: colors.tableSecondaryTextColor,
                      fontSize: 10.5,
                    ),
                  ),
                ),
              ],
            ),
          ],
          const SizedBox(height: 16),

          // Transfer Section
          Row(
            children: [
              Text(
                'Transfer',
                style: TextStyle(
                  color: colors.tablePrimaryTextColor,
                  fontWeight: FontWeight.bold,
                  fontSize: 12,
                ),
              ),
              const Spacer(),
              InkWell(
                borderRadius: BorderRadius.circular(4),
                onTap: () async {
                  final result = await TorrentLimitsDialog.showForTorrent(
                    context,
                    torrent,
                  );
                  if (result == null || !context.mounted) return;
                  await context.read<HydroxyBackend>().setTorrentLimits(
                    infoHash: torrent.infoHash,
                    maxDownloadSpeedKbps: result.maxDownloadSpeedKbps,
                    maxUploadSpeedKbps: result.maxUploadSpeedKbps,
                    maxPeers: result.maxPeers,
                  );
                  if (context.mounted) {
                    context.read<TorrentsBloc>().add(
                      const TorrentsEvent.fetch(),
                    );
                  }
                },
                child: Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 6,
                    vertical: 2,
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(
                        Icons.speed_rounded,
                        size: 13,
                        color: colors.accentBlueColor,
                      ),
                      const SizedBox(width: 4),
                      Text(
                        'Edit Limits',
                        style: TextStyle(
                          color: colors.accentBlueColor,
                          fontSize: 11,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ],
          ),
          Divider(color: colors.dividerColor, height: 12),
          Row(
            children: [
              Expanded(
                child: _DetailRow(label: 'Status:', value: torrent.status),
              ),
              Expanded(
                child: _DetailRow(label: 'ETA:', value: torrent.etaString),
              ),
              Expanded(
                child: _DetailRow(label: 'Ratio:', value: torrent.ratioString),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(
                  label: 'Downloaded:',
                  value: formatBytesDynamic(torrent.downloaded),
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Uploaded:',
                  value: formatBytesDynamic(torrent.uploaded),
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Pieces:',
                  value: '${torrent.completedPieces} / ${torrent.totalPieces}',
                ),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(
                  label: 'Down Speed:',
                  value: formatBytesDynamic(
                    torrent.downloadSpeed,
                    isSpeed: true,
                  ),
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Up Speed:',
                  value: formatBytesDynamic(torrent.uploadSpeed, isSpeed: true),
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Peers:',
                  value: '${torrent.peers} connected',
                ),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(
                  label: 'Down Limit:',
                  value: formatTorrentSpeedLimit(torrent.maxDownloadSpeedKbps),
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Up Limit:',
                  value: formatTorrentSpeedLimit(torrent.maxUploadSpeedKbps),
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Max Peers:',
                  value: formatTorrentPeerLimit(torrent.maxPeers),
                ),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(
                  label: 'Data Remaining:',
                  value: formatBytesDynamic(remainingBytes.toString()),
                ),
              ),
              const Expanded(child: SizedBox()),
              const Expanded(child: SizedBox()),
            ],
          ),
          const SizedBox(height: 14),

          // Information Section
          Text(
            'Information',
            style: TextStyle(
              color: colors.tablePrimaryTextColor,
              fontWeight: FontWeight.bold,
              fontSize: 12,
            ),
          ),
          Divider(color: colors.dividerColor, height: 12),
          Row(
            children: [
              Expanded(
                child: _DetailRow(label: 'Name:', value: torrent.name),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(
                  label: 'Storage Target:',
                  value: torrent.storage.isNotEmpty
                      ? torrent.storage
                      : 'default',
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Category:',
                  value: torrent.category.isNotEmpty
                      ? torrent.category
                      : 'None (Uncategorized)',
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Total Size:',
                  value: formatBytesDynamic(torrent.size),
                ),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(
                  label: 'Piece Size:',
                  value: pieceLength > 0
                      ? formatBytesDynamic(pieceLength.toString())
                      : '—',
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Completed:',
                  value: torrent.completedPieces,
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Total Pieces:',
                  value: torrent.totalPieces,
                ),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(
                  label: 'Sequential:',
                  value: torrent.sequential
                      ? 'Enabled (Sequential Order)'
                      : 'Disabled (Rarest-First)',
                ),
              ),
              Expanded(
                child: _DetailRow(
                  label: 'Superseeding:',
                  value: torrent.superSeeding
                      ? 'Enabled (Initial Seeding)'
                      : 'Disabled',
                ),
              ),
            ],
          ),
          Row(
            children: [
              Expanded(
                child: _DetailRow(label: 'Info Hash:', value: torrent.infoHash),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class _DetailRow extends StatelessWidget {
  final String label;
  final String value;

  const _DetailRow({required this.label, required this.value});

  @override
  Widget build(BuildContext context) {
    final colors = context.appColors;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2.0),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(
            '$label ',
            style: TextStyle(color: colors.dataLabelTextColor, fontSize: 11),
          ),
          Expanded(
            child: SelectableText(
              value,
              maxLines: 1,
              style: TextStyle(
                color: colors.tablePrimaryTextColor,
                fontSize: 11,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
