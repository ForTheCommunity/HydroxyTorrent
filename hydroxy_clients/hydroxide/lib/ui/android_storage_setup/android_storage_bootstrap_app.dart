import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';
import 'package:hydroxy_torrent/app/hydroxide_app.dart';
import 'package:hydroxy_torrent/backend/android_storage_channel.dart';
import 'package:hydroxy_torrent/backend/rust_engine_backend.dart';
import 'package:hydroxy_torrent/ui/android_storage_setup/widgets/storage_setup_widgets.dart';

/// Shown on Android during initial setup (or if a previously selected SD card
/// is unmounted) to grant All Files Access and let the user choose where the
/// `Hydroxy Torrent` folder should live (Internal Storage or SD Card).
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

enum _AndroidStorageChoice {
  internalPosix,
  sdCardDirectPosix,
  sdCardSaf,
}

class _AndroidStorageBootstrapAppState
    extends State<AndroidStorageBootstrapApp> {
  RustEngineBackend? _readyBackend;
  AndroidStorageRoots _roots = const AndroidStorageRoots();
  late bool _hasAllFilesAccess;
  bool _isStarting = false;
  _AndroidStorageChoice _choice = _AndroidStorageChoice.internalPosix;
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
          _choice = _AndroidStorageChoice.sdCardSaf;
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

  bool get _canLaunch {
    if (_isStarting) return false;
    switch (_choice) {
      case _AndroidStorageChoice.internalPosix:
        return _roots.internalRoot != null;
      case _AndroidStorageChoice.sdCardDirectPosix:
        return _roots.sdCardRootWritable && _roots.sdCardRoot != null;
      case _AndroidStorageChoice.sdCardSaf:
        return _selectedSafTree != null;
    }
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

    String chosenRoot = '';
    String? chosenSafTree;

    try {
      switch (_choice) {
        case _AndroidStorageChoice.internalPosix:
          chosenRoot = _roots.internalRoot!;
          await Directory(chosenRoot).create(recursive: true);
          await AndroidStorageChannel.clearSavedSafTreeUri();
          await AndroidStorageChannel.saveRootPath(chosenRoot);
        case _AndroidStorageChoice.sdCardDirectPosix:
          chosenRoot = _roots.sdCardRoot!;
          await Directory(chosenRoot).create(recursive: true);
          await AndroidStorageChannel.clearSavedSafTreeUri();
          await AndroidStorageChannel.saveRootPath(chosenRoot);
        case _AndroidStorageChoice.sdCardSaf:
          // Store everything (downloads, dottorrents, state, config, logs) inside
          // "<Picked SD Folder>/Hydroxy Torrent" via Android SAF.
          chosenSafTree = _selectedSafTree!.treeUri;
          chosenRoot = _computeSafRootForSelection(_selectedSafTree!);
          await AndroidStorageChannel.saveRootPath(chosenRoot);
          await AndroidStorageChannel.saveSafTreeUri(chosenSafTree);
      }

      final downloadDir =
          chosenRoot == 'saf://' ? 'saf://downloads' : '$chosenRoot/downloads';
      final backend = RustEngineBackend();
      await backend.initialize(
        customRootDir: chosenRoot,
        customDownloadDir: downloadDir,
        safTreeUri: chosenSafTree,
      );

      if (!mounted) return;
      setState(() {
        _readyBackend = backend;
      });
    } catch (e, st) {
      debugPrint(
        '[HydroxideStorage] Failed to initialize storage (root="$chosenRoot", saf="$chosenSafTree"): $e\n$st',
      );
      if (!mounted) return;
      setState(() {
        _isStarting = false;
        _errorMessage = 'Could not initialize storage at "$chosenRoot": $e';
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_readyBackend != null) {
      return HydroxideApp(backend: _readyBackend!);
    }

    final dark = DarkTheme();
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
                      'Choose Storage Location',
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        color: dark.tablePrimaryTextColor,
                        fontSize: 21,
                        fontWeight: FontWeight.bold,
                      ),
                    ),
                    const SizedBox(height: 8),
                    Text(
                      'Hydroxide creates a single self-contained "Hydroxy Torrent" folder on the storage you choose—never hiding your downloads or resume state inside private app storage.',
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
                            'Previously selected storage "${widget.missingRootWarning}" is unavailable (SD card may be ejected). Re-insert it or choose another location.',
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
                        'SELECT WHERE TO CREATE "Hydroxy Torrent"',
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
                          title: 'Internal Storage',
                          subtitle: 'Fast built-in phone storage',
                          path: _roots.internalRoot!,
                          selected:
                              _choice == _AndroidStorageChoice.internalPosix,
                          onTap: () => setState(
                            () => _choice = _AndroidStorageChoice.internalPosix,
                          ),
                        ),
                      if (_roots.sdCardRootWritable &&
                          _roots.sdCardRoot != null) ...[
                        const SizedBox(height: 10),
                        StorageOptionCard(
                          colors: dark,
                          icon: Icons.sd_card_rounded,
                          title: 'SD Card (Removable)',
                          subtitle:
                              'Portable — survives reinstalls and SD card swaps',
                          path: _roots.sdCardRoot!,
                          selected: _choice ==
                              _AndroidStorageChoice.sdCardDirectPosix,
                          onTap: () => setState(
                            () => _choice =
                                _AndroidStorageChoice.sdCardDirectPosix,
                          ),
                        ),
                      ] else ...[
                        const SizedBox(height: 10),
                        StorageOptionCard(
                          colors: dark,
                          icon: Icons.sd_card_rounded,
                          title: _roots.hasSdCard
                              ? 'SD Card (Pick Folder Directly)'
                              : 'SD Card / Custom Folder (Pick Folder)',
                          subtitle:
                              'Grants direct write access to any SD card folder (e.g. ${_roots.sdCardRoot ?? '/storage/<SD>/Hydroxy Torrent'}) via Android\'s folder picker — survives reinstalls, just like Flud.',
                          path: _selectedSafTree != null
                              ? _formatSafPreviewPath(_selectedSafTree!)
                              : 'Tap to pick your SD card folder...',
                          selected:
                              _choice == _AndroidStorageChoice.sdCardSaf,
                          onTap: _pickSafFolder,
                        ),
                        if (_selectedSafTree != null &&
                            _choice == _AndroidStorageChoice.sdCardSaf) ...[
                          const SizedBox(height: 6),
                          Align(
                            alignment: Alignment.centerRight,
                            child: TextButton.icon(
                              onPressed: _isStarting ? null : _pickSafFolder,
                              icon: const Icon(
                                Icons.drive_file_move_outlined,
                                size: 16,
                              ),
                              label: const Text('Change SD Card Folder'),
                            ),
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
                                  : const Text(
                                      'Create Folder & Start',
                                      style: TextStyle(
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
