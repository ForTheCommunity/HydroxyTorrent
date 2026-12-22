import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';
import 'package:hydroxy_torrent/app/hydroxide_app.dart';
import 'package:hydroxy_torrent/backend/android_storage_channel.dart';
import 'package:hydroxy_torrent/backend/rust_engine_backend.dart';
import 'package:hydroxy_torrent/ui/android_storage_setup/widgets/storage_setup_widgets.dart';

/// Shown on Android during initial setup to grant All Files Access and configure
/// dual-storage (`Internal Storage` + optional `External Storage` SD Card).
class AndroidStorageBootstrapApp extends StatefulWidget {
  final bool initialHasAccess;
  final String? missingRootWarning;

  const AndroidStorageBootstrapApp({
    super.key,
    required this.initialHasAccess,
    this.missingRootWarning,
  });

  @override
  State<AndroidStorageBootstrapApp> createState() =>
      _AndroidStorageBootstrapAppState();
}

class _AndroidStorageBootstrapAppState
    extends State<AndroidStorageBootstrapApp> {
  RustEngineBackend? _readyBackend;
  AndroidStorageRoots _roots = const AndroidStorageRoots();
  late bool _hasAllFilesAccess;
  bool _isStarting = false;
  bool _enableDirectSdCard = true;
  SafTreeSelection? _selectedSafTree;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    _hasAllFilesAccess = widget.initialHasAccess;
    _refreshStorageInfo();
  }

  Future<void> _refreshStorageInfo() async {
    final granted = await AndroidStorageChannel.hasAllFilesAccess();
    final roots = await AndroidStorageChannel.getStorageRoots();
    if (!mounted) return;
    setState(() {
      _hasAllFilesAccess = granted;
      _roots = roots;
    });
  }

  Future<void> _requestPermission() async {
    final granted = await AndroidStorageChannel.requestAllFilesAccess();
    final roots = await AndroidStorageChannel.getStorageRoots();
    if (!mounted) return;

    setState(() {
      _hasAllFilesAccess = granted;
      _roots = roots;
      _errorMessage = granted
          ? null
          : 'All Files Access was not granted. Enable it in Settings to store your "Hydroxy Torrent" folder on Internal Storage or SD Card.';
    });
  }

  Future<void> _pickSafFolder() async {
    if (_isStarting) return;
    setState(() => _errorMessage = null);
    try {
      final picked = await AndroidStorageChannel.pickSafTree();
      if (!mounted) return;
      if (picked != null) {
        setState(() {
          _selectedSafTree = picked;
        });
      }
    } catch (e, st) {
      debugPrint('[HydroxideStorage] _pickSafFolder ERROR: $e\n$st');
      if (!mounted) return;
      setState(() {
        _errorMessage = 'Could not open Android folder picker: $e';
      });
    }
  }

  bool get _canLaunch => !_isStarting && _roots.internalRoot != null;

  bool get _hasExternalConfigured {
    if (_roots.sdCardRootWritable && _roots.sdCardRoot != null) {
      return _enableDirectSdCard;
    }
    return _selectedSafTree != null;
  }

  static String _computeSafRootForSelection(SafTreeSelection sel) {
    final clean = sel.displayName.trim().replaceAll(RegExp(r'/+$'), '');
    final lower = clean.toLowerCase();
    if (lower == 'hydroxy torrent' || lower.endsWith('/hydroxy torrent')) {
      return 'saf://';
    }
    return 'saf://Hydroxy Torrent';
  }

  static String _formatSafPreviewPath(SafTreeSelection sel) {
    final clean = sel.displayName.trim().replaceAll(RegExp(r'/+$'), '');
    final lower = clean.toLowerCase();
    if (lower == 'hydroxy torrent' || lower.endsWith('/hydroxy torrent')) {
      return clean;
    }
    return '$clean/Hydroxy Torrent';
  }

  Future<void> _confirmAndLaunch() async {
    if (!_canLaunch) return;
    setState(() {
      _isStarting = true;
      _errorMessage = null;
    });

    final internalRoot = _roots.internalRoot!;
    String? externalRoot;
    String? chosenSafTree;

    try {
      await Directory(internalRoot).create(recursive: true);
      await AndroidStorageChannel.saveRootPath(internalRoot);

      if (_roots.sdCardRootWritable &&
          _roots.sdCardRoot != null &&
          _enableDirectSdCard) {
        externalRoot = _roots.sdCardRoot!;
        await Directory(externalRoot).create(recursive: true);
        await AndroidStorageChannel.clearSavedSafTreeUri();
        await AndroidStorageChannel.saveExternalRootPath(externalRoot);
      } else if (_selectedSafTree != null) {
        chosenSafTree = _selectedSafTree!.treeUri;
        externalRoot = _computeSafRootForSelection(_selectedSafTree!);
        await AndroidStorageChannel.saveExternalRootPath(externalRoot);
        await AndroidStorageChannel.saveSafTreeUri(chosenSafTree);
      } else {
        await AndroidStorageChannel.clearSavedExternalRootPath();
        await AndroidStorageChannel.clearSavedSafTreeUri();
      }

      final backend = RustEngineBackend();
      await backend.initialize(
        customRootDir: internalRoot,
        customDownloadDir: '$internalRoot/downloads',
        externalRootDir: externalRoot,
        safTreeUri: chosenSafTree,
      );

      if (!mounted) return;
      setState(() {
        _readyBackend = backend;
      });
    } catch (e, st) {
      debugPrint(
        '[HydroxideStorage] Failed to initialize storage (internal="$internalRoot", external="$externalRoot", saf="$chosenSafTree"): $e\n$st',
      );
      if (!mounted) return;
      setState(() {
        _isStarting = false;
        _errorMessage = 'Could not initialize storage: $e';
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_readyBackend != null) {
      return HydroxideApp(backend: _readyBackend!);
    }

    final dark = PureBlackTheme();
    return MaterialApp(
      title: 'Hydroxide',
      theme: dark.toThemeData(),
      debugShowCheckedModeBanner: false,
      home: Scaffold(
        backgroundColor: dark.scaffoldBackgroundColor,
        body: SafeArea(
          child: Center(
            child: SingleChildScrollView(
              padding: const EdgeInsets.all(20),
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 460),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Icon(
                      Icons.sd_storage_rounded,
                      size: 52,
                      color: dark.accentGreenColor,
                    ),
                    const SizedBox(height: 12),
                    Text(
                      'Configure Storage Locations',
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        color: dark.tablePrimaryTextColor,
                        fontSize: 21,
                        fontWeight: FontWeight.bold,
                      ),
                    ),
                    const SizedBox(height: 8),
                    Text(
                      'Hydroxide uses Internal Storage as your primary "Hydroxy Torrent" folder and can also enable External Storage (SD Card) so you can choose where each torrent downloads.',
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        color: dark.tableSecondaryTextColor,
                        fontSize: 13,
                        height: 1.45,
                      ),
                    ),
                    const SizedBox(height: 16),

                    FolderGuideCard(colors: dark),
                    const SizedBox(height: 16),

                    if (widget.missingRootWarning != null) ...[
                      StorageStatusBanner(
                        colors: dark,
                        accent: dark.accentAmberColor,
                        icon: Icons.warning_amber_rounded,
                        text:
                            'Previously selected storage "${widget.missingRootWarning}" is unavailable. Review your storage locations below.',
                      ),
                      const SizedBox(height: 12),
                    ],

                    if (_errorMessage != null) ...[
                      StorageStatusBanner(
                        colors: dark,
                        accent: dark.accentRedColor,
                        icon: Icons.error_outline_rounded,
                        text: _errorMessage!,
                      ),
                      const SizedBox(height: 12),
                    ],

                    if (!_hasAllFilesAccess) ...[
                      ElevatedButton.icon(
                        style: ElevatedButton.styleFrom(
                          backgroundColor: dark.accentGreenColor,
                          foregroundColor: Colors.black,
                          padding: const EdgeInsets.symmetric(vertical: 14),
                          shape: RoundedRectangleBorder(
                            borderRadius: BorderRadius.circular(8),
                          ),
                        ),
                        onPressed: _isStarting ? null : _requestPermission,
                        icon: const Icon(Icons.folder_open_rounded, size: 18),
                        label: const Text(
                          'Grant All Files Access',
                          style: TextStyle(fontWeight: FontWeight.bold),
                        ),
                      ),
                      const SizedBox(height: 8),
                      Text(
                        'Required by Android so Hydroxide can write directly to Internal Storage or an SD Card.',
                        textAlign: TextAlign.center,
                        style: TextStyle(
                          color: dark.tableSecondaryTextColor,
                          fontSize: 11,
                        ),
                      ),
                    ] else ...[
                      Text(
                        'STORAGE TARGETS',
                        style: TextStyle(
                          color: dark.tableSecondaryTextColor,
                          fontSize: 11,
                          fontWeight: FontWeight.bold,
                          letterSpacing: 0.6,
                        ),
                      ),
                      const SizedBox(height: 8),
                      if (_roots.internalRoot != null)
                        StorageOptionCard(
                          colors: dark,
                          icon: Icons.phone_android_rounded,
                          title: 'Internal Storage (Primary)',
                          subtitle:
                              'Always enabled — stores config, state, logs & internal downloads',
                          path: _roots.internalRoot!,
                          selected: true,
                          onTap: () {},
                        ),
                      if (_roots.sdCardRootWritable &&
                          _roots.sdCardRoot != null) ...[
                        const SizedBox(height: 10),
                        StorageOptionCard(
                          colors: dark,
                          icon: Icons.sd_card_rounded,
                          title: 'External Storage (SD Card)',
                          subtitle: _enableDirectSdCard
                              ? 'Enabled — available as a download target alongside Internal Storage'
                              : 'Tap to enable SD Card as an additional download target',
                          path: _roots.sdCardRoot!,
                          selected: _enableDirectSdCard,
                          onTap: () => setState(
                            () => _enableDirectSdCard = !_enableDirectSdCard,
                          ),
                        ),
                      ] else if (_roots.hasSdCard) ...[
                        const SizedBox(height: 10),
                        StorageOptionCard(
                          colors: dark,
                          icon: Icons.sd_card_rounded,
                          title: 'External Storage (SD Card — Optional)',
                          subtitle: _selectedSafTree != null
                              ? 'Enabled via Android folder access — available alongside Internal Storage'
                              : 'Tap to pick your SD Card folder to enable External Storage downloads',
                          path: _selectedSafTree != null
                              ? _formatSafPreviewPath(_selectedSafTree!)
                              : 'Tap to grant SD Card folder access...',
                          selected: _selectedSafTree != null,
                          onTap: _pickSafFolder,
                        ),
                        if (_selectedSafTree != null) ...[
                          const SizedBox(height: 6),
                          Row(
                            mainAxisAlignment: MainAxisAlignment.end,
                            children: [
                              TextButton.icon(
                                onPressed: _isStarting
                                    ? null
                                    : () => setState(
                                        () => _selectedSafTree = null,
                                      ),
                                icon: const Icon(
                                  Icons.close_rounded,
                                  size: 16,
                                ),
                                label: const Text('Disable SD Card'),
                              ),
                              TextButton.icon(
                                onPressed: _isStarting ? null : _pickSafFolder,
                                icon: const Icon(
                                  Icons.drive_file_move_outlined,
                                  size: 16,
                                ),
                                label: const Text('Change Folder'),
                              ),
                            ],
                          ),
                        ],
                      ],
                      const SizedBox(height: 18),
                      Row(
                        children: [
                          OutlinedButton.icon(
                            style: OutlinedButton.styleFrom(
                              foregroundColor: dark.tableSecondaryTextColor,
                              side: BorderSide(color: dark.dividerColor),
                              padding: const EdgeInsets.symmetric(
                                horizontal: 14,
                                vertical: 14,
                              ),
                              shape: RoundedRectangleBorder(
                                borderRadius: BorderRadius.circular(8),
                              ),
                            ),
                            onPressed:
                                _isStarting ? null : _refreshStorageInfo,
                            icon: const Icon(Icons.refresh_rounded, size: 18),
                            label: const Text('Refresh'),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            child: ElevatedButton(
                              style: ElevatedButton.styleFrom(
                                backgroundColor: dark.accentGreenColor,
                                foregroundColor: Colors.black,
                                padding:
                                    const EdgeInsets.symmetric(vertical: 14),
                                shape: RoundedRectangleBorder(
                                  borderRadius: BorderRadius.circular(8),
                                ),
                              ),
                              onPressed: _canLaunch ? _confirmAndLaunch : null,
                              child: _isStarting
                                  ? const SizedBox(
                                      width: 18,
                                      height: 18,
                                      child: CircularProgressIndicator(
                                        strokeWidth: 2,
                                      ),
                                    )
                                  : Text(
                                      _hasExternalConfigured
                                          ? 'Create Folders & Start'
                                          : 'Create Folder & Start',
                                      style: const TextStyle(
                                        fontWeight: FontWeight.bold,
                                      ),
                                    ),
                            ),
                          ),
                        ],
                      ),
                    ],
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
