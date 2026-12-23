import 'dart:math' as math;

import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/configs/converter.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/configs/torrent_parser.dart';
import 'package:hydroxy_cui/models/models.dart';
import 'package:hydroxy_cui/state/torrents_bloc/torrents_bloc.dart';
import 'package:hydroxy_cui/themes/app_theme.dart';

enum AddTorrentSourceMode { magnet, torrentFile }

class _AddFileTreeNode {
  final String name;
  final String fullPath;
  final bool isDirectory;
  final ParsedTorrentFileEntry? file;
  final List<_AddFileTreeNode> children = [];

  _AddFileTreeNode({
    required this.name,
    required this.fullPath,
    required this.isDirectory,
    this.file,
  });

  int get totalSize {
    if (!isDirectory && file != null) return file!.size;
    return children.fold<int>(0, (sum, c) => sum + c.totalSize);
  }

  List<int> get fileIds {
    if (!isDirectory && file != null) return [file!.id];
    return [for (final c in children) ...c.fileIds];
  }

  /// `true` = all selected, `false` = all skipped, `null` = mixed.
  bool? selectionState(List<int> priorities) {
    if (!isDirectory && file != null) {
      final p = file!.id < priorities.length ? priorities[file!.id] : 1;
      return p != 0;
    }
    if (children.isEmpty) return true;
    bool hasEnabled = false;
    bool hasSkipped = false;
    for (final child in children) {
      final s = child.selectionState(priorities);
      if (s == null) return null;
      if (s) {
        hasEnabled = true;
      } else {
        hasSkipped = true;
      }
      if (hasEnabled && hasSkipped) return null;
    }
    return hasEnabled;
  }

  String priorityLabel(List<int> priorities) {
    if (!isDirectory && file != null) {
      final p = file!.id < priorities.length ? priorities[file!.id] : 1;
      return _AddTorrentDialogState._priorityLabelFor(p);
    }
    final ids = fileIds;
    if (ids.isEmpty) return 'Normal';
    final first = ids.first < priorities.length ? priorities[ids.first] : 1;
    final allSame = ids.every(
      (id) => (id < priorities.length ? priorities[id] : 1) == first,
    );
    return allSame ? _AddTorrentDialogState._priorityLabelFor(first) : 'Mixed';
  }
}

class _VisibleAddTreeItem {
  final _AddFileTreeNode node;
  final int depth;

  _VisibleAddTreeItem(this.node, this.depth);
}

class AddTorrentDialog extends StatefulWidget {
  final String? initialStorage;
  final String? initialCategory;
  final AddTorrentSourceMode? initialMode;
  final String? initialMagnetUri;
  final PickedTorrentFile? initialTorrentFile;

  const AddTorrentDialog({
    super.key,
    this.initialStorage,
    this.initialCategory,
    this.initialMode,
    this.initialMagnetUri,
    this.initialTorrentFile,
  });

  static Future<bool?> show(
    BuildContext context, {
    String? initialStorage,
    String? initialCategory,
    AddTorrentSourceMode? initialMode,
    String? initialMagnetUri,
    PickedTorrentFile? initialTorrentFile,
  }) {
    return showDialog<bool>(
      context: context,
      builder: (_) => AddTorrentDialog(
        initialStorage: initialStorage,
        initialCategory: initialCategory,
        initialMode: initialMode,
        initialMagnetUri: initialMagnetUri,
        initialTorrentFile: initialTorrentFile,
      ),
    );
  }

  @override
  State<AddTorrentDialog> createState() => _AddTorrentDialogState();
}

class _AddTorrentDialogState extends State<AddTorrentDialog> {
  static const List<(int, String)> _priorityOptions = [
    (0, 'Skip'),
    (1, 'Normal'),
    (2, 'High'),
    (3, 'Maximum'),
  ];

  static String _priorityLabelFor(int level) {
    switch (level) {
      case 0:
        return 'Skip';
      case 2:
        return 'High';
      case 3:
        return 'Maximum';
      default:
        return 'Normal';
    }
  }

  final TextEditingController _magnetController = TextEditingController();
  final TextEditingController _categoryController = TextEditingController();
  final TextEditingController _fileSearchController = TextEditingController();

  late AddTorrentSourceMode _mode;
  PickedTorrentFile? _pickedFile;
  ParsedTorrentPreview? _parsedPreview;
  List<_AddFileTreeNode> _treeRoots = [];
  List<int> _filePriorities = [];
  final Set<String> _expandedPaths = {};
  String _fileSearchQuery = '';

  bool _isFetchingMagnetMeta = false;
  Uint8List? _fetchedMagnetTorrentBytes;
  String? _fetchedMagnetForUri;
  int _fetchGeneration = 0;

  List<StorageTargetModel> _storages = [];
  String _selectedStorage = 'default';
  bool _sequential = false;
  bool _isSubmitting = false;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    final backend = context.read<HydroxyBackend>();
    if (widget.initialTorrentFile != null) {
      _applyPickedFile(widget.initialTorrentFile!, notify: false);
      _mode = AddTorrentSourceMode.torrentFile;
    } else if (widget.initialMagnetUri != null &&
        widget.initialMagnetUri!.trim().isNotEmpty) {
      _magnetController.text = widget.initialMagnetUri!.trim();
      _mode = AddTorrentSourceMode.magnet;
    } else {
      _mode =
          widget.initialMode ??
          (backend.supportsMagnet
              ? AddTorrentSourceMode.magnet
              : AddTorrentSourceMode.torrentFile);
    }
    if (!backend.supportsMagnet) {
      _mode = AddTorrentSourceMode.torrentFile;
    }

    if (widget.initialStorage != null &&
        widget.initialStorage!.trim().isNotEmpty) {
      _selectedStorage = widget.initialStorage!.trim();
    }
    if (widget.initialCategory != null &&
        widget.initialCategory!.trim().isNotEmpty) {
      _categoryController.text = widget.initialCategory!.trim();
    } else if (!backend.supportsCategoryManagement) {
      _categoryController.text = 'Uncategorized';
    }

    _loadStorages();
  }

  @override
  void dispose() {
    _magnetController.dispose();
    _categoryController.dispose();
    _fileSearchController.dispose();
    super.dispose();
  }

  String? get _singleMagnetUri {
    final lines = _magnetController.text
        .split('\n')
        .map((l) => l.trim())
        .where((l) => l.isNotEmpty)
        .toList();
    if (lines.length != 1) return null;
    final uri = lines.first;
    if (!uri.toLowerCase().startsWith('magnet:?')) return null;
    return uri;
  }

  void _clearTreeState() {
    _parsedPreview = null;
    _treeRoots = [];
    _filePriorities = [];
    _expandedPaths.clear();
    _fileSearchQuery = '';
    _fileSearchController.clear();
  }

  /// Parses BEP 0053 `so=` file index/range selections from a magnet URI (e.g. `so=0,2,4-6`).
  Set<int>? _parseBep53SelectOnly(String magnetUri) {
    final qIdx = magnetUri.indexOf('?');
    if (qIdx == -1 || qIdx + 1 >= magnetUri.length) return null;
    final query = magnetUri.substring(qIdx + 1);
    final selected = <int>{};
    for (final part in query.split('&')) {
      final eq = part.indexOf('=');
      if (eq <= 0) continue;
      final rawKey = part.substring(0, eq).trim().toLowerCase();
      final baseKey = rawKey.contains('.')
          ? rawKey.substring(0, rawKey.indexOf('.'))
          : rawKey;
      if (baseKey != 'so') continue;
      final rawVal = Uri.decodeQueryComponent(part.substring(eq + 1).trim());
      for (final token in rawVal.split(',')) {
        final tok = token.trim();
        if (tok.isEmpty) continue;
        final dash = tok.indexOf('-');
        if (dash != -1) {
          final start = int.tryParse(tok.substring(0, dash).trim());
          final end = int.tryParse(tok.substring(dash + 1).trim());
          if (start != null && end != null && start >= 0 && start <= end) {
            final limit = math.min(end, start + 65535);
            for (int i = start; i <= limit; i++) {
              selected.add(i);
            }
          }
        } else {
          final idx = int.tryParse(tok);
          if (idx != null && idx >= 0) {
            selected.add(idx);
          }
        }
      }
    }
    return selected.isEmpty ? null : selected;
  }

  void _applyTorrentBytesPreview(
    Uint8List bytes, {
    bool notify = true,
    Set<int>? selectOnlyIndices,
  }) {
    final preview = parseTorrentPreview(bytes);
    final priorities = preview != null
        ? List<int>.filled(preview.totalFileCount, 0)
        : <int>[];
    if (preview != null) {
      final hasMatchingSo =
          selectOnlyIndices != null &&
          preview.files.any((f) => selectOnlyIndices.contains(f.id));
      for (final f in preview.files) {
        if (f.id >= 0 && f.id < priorities.length) {
          priorities[f.id] =
              (!hasMatchingSo || selectOnlyIndices.contains(f.id)) ? 1 : 0;
        }
      }
    }
    final expanded = <String>{};
    final roots = preview != null
        ? _buildTree(preview, expanded)
        : <_AddFileTreeNode>[];

    void assign() {
      _parsedPreview = preview;
      _treeRoots = roots;
      _filePriorities = priorities;
      _expandedPaths
        ..clear()
        ..addAll(expanded);
      _fileSearchQuery = '';
      _fileSearchController.clear();
      _errorMessage = null;
    }

    if (notify) {
      setState(assign);
    } else {
      assign();
    }
  }

  void _applyPickedFile(PickedTorrentFile file, {bool notify = true}) {
    void assign() {
      _pickedFile = file;
      _applyTorrentBytesPreview(file.bytes, notify: false);
    }

    if (notify) {
      setState(assign);
    } else {
      assign();
    }
  }

  Future<void> _fetchMagnetFiles() async {
    final uri = _singleMagnetUri;
    if (uri == null || _isFetchingMagnetMeta || _isSubmitting) return;

    final gen = ++_fetchGeneration;
    setState(() {
      _isFetchingMagnetMeta = true;
      _errorMessage = null;
    });

    final backend = context.read<HydroxyBackend>();
    final result = await backend.fetchMagnetMetadata(
      magnetUri: uri,
      timeoutSecs: 30,
    );

    if (!mounted || gen != _fetchGeneration) return;

    if (result.bytes == null) {
      setState(() {
        _isFetchingMagnetMeta = false;
        _errorMessage = result.error ?? 'Failed to fetch magnet metadata.';
      });
      return;
    }

    final preview = parseTorrentPreview(result.bytes!);
    if (preview == null) {
      setState(() {
        _isFetchingMagnetMeta = false;
        _errorMessage = 'Fetched metadata could not be parsed.';
      });
      return;
    }

    setState(() {
      _isFetchingMagnetMeta = false;
      _fetchedMagnetTorrentBytes = result.bytes;
      _fetchedMagnetForUri = uri;
      _applyTorrentBytesPreview(
        result.bytes!,
        notify: false,
        selectOnlyIndices: _parseBep53SelectOnly(uri),
      );
    });
  }

  void _cancelMagnetFetch() {
    setState(() {
      _fetchGeneration++;
      _isFetchingMagnetMeta = false;
    });
  }

  List<_AddFileTreeNode> _buildTree(
    ParsedTorrentPreview preview,
    Set<String> autoExpand,
  ) {
    final rootNodes = <_AddFileTreeNode>[];

    _AddFileTreeNode findOrCreateDir(
      List<_AddFileTreeNode> list,
      String dirName,
      String fullPath,
    ) {
      for (final item in list) {
        if (item.isDirectory && item.name == dirName) return item;
      }
      final created = _AddFileTreeNode(
        name: dirName,
        fullPath: fullPath,
        isDirectory: true,
      );
      list.add(created);
      return created;
    }

    for (final file in preview.files) {
      final segments = file.path
          .replaceAll(r'\', '/')
          .split('/')
          .map((s) => s.trim())
          .where((s) => s.isNotEmpty)
          .toList();

      if (segments.isEmpty) {
        rootNodes.add(
          _AddFileTreeNode(
            name: file.name,
            fullPath: file.path,
            isDirectory: false,
            file: file,
          ),
        );
        continue;
      }

      List<_AddFileTreeNode> currentList = rootNodes;
      String currentPath = '';
      for (int i = 0; i < segments.length; i++) {
        final seg = segments[i];
        currentPath = currentPath.isEmpty ? seg : '$currentPath/$seg';
        if (i == segments.length - 1) {
          currentList.add(
            _AddFileTreeNode(
              name: seg,
              fullPath: currentPath,
              isDirectory: false,
              file: file,
            ),
          );
        } else {
          final dir = findOrCreateDir(currentList, seg, currentPath);
          currentList = dir.children;
        }
      }
    }

    void sortNodes(List<_AddFileTreeNode> nodes) {
      nodes.sort((a, b) {
        if (a.isDirectory != b.isDirectory) {
          return a.isDirectory ? -1 : 1;
        }
        return a.name.toLowerCase().compareTo(b.name.toLowerCase());
      });
      for (final n in nodes) {
        if (n.isDirectory && n.children.isNotEmpty) sortNodes(n.children);
      }
    }

    sortNodes(rootNodes);

    if (rootNodes.length == 1 && rootNodes.first.isDirectory) {
      autoExpand.add(rootNodes.first.fullPath);
    }

    return rootNodes;
  }

  bool _nodeMatchesSearch(_AddFileTreeNode node) {
    if (_fileSearchQuery.isEmpty) return true;
    final q = _fileSearchQuery.toLowerCase();
    if (node.name.toLowerCase().contains(q)) return true;
    if (node.isDirectory) {
      return node.children.any(_nodeMatchesSearch);
    }
    return false;
  }

  List<_VisibleAddTreeItem> _getVisibleItems() {
    final result = <_VisibleAddTreeItem>[];
    void walk(List<_AddFileTreeNode> nodes, int depth) {
      for (final node in nodes) {
        if (!_nodeMatchesSearch(node)) continue;
        result.add(_VisibleAddTreeItem(node, depth));
        if (node.isDirectory &&
            (_expandedPaths.contains(node.fullPath) ||
                _fileSearchQuery.isNotEmpty)) {
          walk(node.children, depth + 1);
        }
      }
    }

    walk(_treeRoots, 0);
    return result;
  }

  void _setNodePriority(_AddFileTreeNode node, int level) {
    final ids = node.fileIds;
    if (ids.isEmpty) return;
    setState(() {
      for (final id in ids) {
        if (id >= 0 && id < _filePriorities.length) {
          _filePriorities[id] = level;
        }
      }
      _errorMessage = null;
    });
  }

  void _toggleNodeSelection(_AddFileTreeNode node) {
    final nextLevel = node.selectionState(_filePriorities) == false ? 1 : 0;
    _setNodePriority(node, nextLevel);
  }

  void _setAllFilesPriority(int level) {
    final preview = _parsedPreview;
    if (_filePriorities.isEmpty || preview == null) return;
    setState(() {
      for (final f in preview.files) {
        if (f.id >= 0 && f.id < _filePriorities.length) {
          _filePriorities[f.id] = level;
        }
      }
      _errorMessage = null;
    });
  }

  Future<void> _loadStorages() async {
    try {
      final items = await context.read<HydroxyBackend>().getStorages();
      if (mounted && items.isNotEmpty) {
        setState(() {
          _storages = items;
          final hasSelected = items.any((s) => s.name == _selectedStorage);
          if (!hasSelected) {
            _selectedStorage = items.first.name;
          }
          final current = items.firstWhere((s) => s.name == _selectedStorage);
          if (_categoryController.text.trim().isEmpty &&
              current.categories.isNotEmpty) {
            _categoryController.text = current.categories.first;
          }
        });
      }
    } catch (_) {}
  }

  Future<void> _browseFile() async {
    try {
      // On Android/iOS, MIME filtering for `.torrent` can grey out files in
      // some file managers, so allow picking any file and validate on submit.
      final isMobile =
          !kIsWeb &&
          (defaultTargetPlatform == TargetPlatform.android ||
              defaultTargetPlatform == TargetPlatform.iOS);
      final picked = await FilePicker.pickFile(
        dialogTitle: 'Select .torrent file',
        type: isMobile ? FileType.any : FileType.custom,
        allowedExtensions: isMobile ? null : const ['torrent'],
      );
      if (picked == null) return;
      final bytes = await picked.readAsBytes();
      if (mounted) {
        _applyPickedFile(PickedTorrentFile(fileName: picked.name, bytes: bytes));
      }
    } catch (e, st) {
      debugPrint('[AddTorrentDialog] pickFile ERROR: $e\n$st');
      if (mounted) {
        setState(() {
          _errorMessage = 'Failed to read selected file.';
        });
      }
    }
  }

  Future<void> _submit() async {
    final backend = context.read<HydroxyBackend>();
    final rawCategory = _categoryController.text.trim();
    final category = rawCategory.isEmpty
        ? (backend.supportsCategoryManagement ? '' : 'Uncategorized')
        : rawCategory;

    if (category.isEmpty) {
      setState(() {
        _errorMessage =
            'Category is required (choose an existing one or type a new folder name).';
      });
      return;
    }

    if (_mode == AddTorrentSourceMode.magnet) {
      final magnetText = _magnetController.text.trim();
      if (magnetText.isEmpty) {
        setState(() {
          _errorMessage = 'Please paste a magnet:? URI.';
        });
        return;
      }

      // Cancel any in-flight metadata fetch if user submits immediately
      _fetchGeneration++;
      _isFetchingMagnetMeta = false;

      // If metadata was fetched for this magnet, submit as synthesized .torrent
      // bytes so user-selected file priorities are applied before downloading.
      if (_fetchedMagnetTorrentBytes != null &&
          _parsedPreview != null &&
          _singleMagnetUri == _fetchedMagnetForUri) {
        if (_filePriorities.isNotEmpty &&
            _filePriorities.every((p) => p == 0)) {
          setState(() {
            _errorMessage = 'Select at least one file to download.';
          });
          return;
        }

        final hasCustomPriorities =
            _filePriorities.isNotEmpty && _filePriorities.any((p) => p != 1);
        final safeName = _parsedPreview!.name
            .replaceAll(RegExp(r'[\\/:*?"<>|]'), '_')
            .trim();
        final fileName =
            '${safeName.isEmpty ? 'magnet' : safeName}.torrent';

        setState(() {
          _isSubmitting = true;
          _errorMessage = null;
        });

        final err = await backend.addTorrentBytes(
          fileName: fileName,
          bytes: _fetchedMagnetTorrentBytes!,
          storage: _selectedStorage,
          category: category,
          sequential: _sequential,
          filePriorities: hasCustomPriorities ? _filePriorities : null,
        );

        if (!mounted) return;
        if (err == null) {
          context.read<TorrentsBloc>().add(const TorrentsEvent.fetch());
          Navigator.of(context).pop(true);
        } else {
          setState(() {
            _isSubmitting = false;
            _errorMessage = err;
          });
        }
        return;
      }

      setState(() {
        _isSubmitting = true;
        _errorMessage = null;
      });

      final err = await backend.addMagnet(
        magnetUri: magnetText,
        storage: _selectedStorage,
        category: category,
        sequential: _sequential,
      );

      if (!mounted) return;
      if (err == null) {
        context.read<TorrentsBloc>().add(const TorrentsEvent.fetch());
        Navigator.of(context).pop(true);
      } else {
        setState(() {
          _isSubmitting = false;
          _errorMessage = err;
        });
      }
      return;
    }

    // Torrent File mode
    if (_pickedFile == null) {
      setState(() {
        _errorMessage = 'Please select a .torrent file.';
      });
      return;
    }

    if (_filePriorities.isNotEmpty && _filePriorities.every((p) => p == 0)) {
      setState(() {
        _errorMessage = 'Select at least one file to download.';
      });
      return;
    }

    final hasCustomPriorities =
        _filePriorities.isNotEmpty && _filePriorities.any((p) => p != 1);

    setState(() {
      _isSubmitting = true;
      _errorMessage = null;
    });

    final err = await backend.addTorrentBytes(
      fileName: _pickedFile!.fileName,
      bytes: _pickedFile!.bytes,
      storage: _selectedStorage,
      category: category,
      sequential: _sequential,
      filePriorities: hasCustomPriorities ? _filePriorities : null,
    );

    if (!mounted) return;

    if (err == null) {
      context.read<TorrentsBloc>().add(const TorrentsEvent.fetch());
      Navigator.of(context).pop(true);
    } else {
      setState(() {
        _isSubmitting = false;
        _errorMessage = err;
      });
    }
  }

  Color _priorityColor(AppTheme colors, String label) {
    switch (label.toLowerCase()) {
      case 'skip':
        return colors.accentRedColor;
      case 'high':
        return colors.accentAmberColor;
      case 'maximum':
        return colors.accentGreenColor;
      case 'mixed':
        return colors.accentPurpleColor;
      default:
        return colors.tableSecondaryTextColor;
    }
  }

  IconData _getFileIcon(String fileName) {
    final lower = fileName.toLowerCase();
    if (lower.endsWith('.mp4') ||
        lower.endsWith('.mkv') ||
        lower.endsWith('.avi') ||
        lower.endsWith('.mov') ||
        lower.endsWith('.webm')) {
      return Icons.movie_outlined;
    } else if (lower.endsWith('.mp3') ||
        lower.endsWith('.flac') ||
        lower.endsWith('.wav') ||
        lower.endsWith('.ogg') ||
        lower.endsWith('.m4a')) {
      return Icons.music_note_outlined;
    } else if (lower.endsWith('.png') ||
        lower.endsWith('.jpg') ||
        lower.endsWith('.jpeg') ||
        lower.endsWith('.gif') ||
        lower.endsWith('.webp')) {
      return Icons.image_outlined;
    } else if (lower.endsWith('.zip') ||
        lower.endsWith('.rar') ||
        lower.endsWith('.tar') ||
        lower.endsWith('.gz') ||
        lower.endsWith('.7z') ||
        lower.endsWith('.iso')) {
      return Icons.archive_outlined;
    } else if (lower.endsWith('.pdf') ||
        lower.endsWith('.doc') ||
        lower.endsWith('.docx') ||
        lower.endsWith('.txt') ||
        lower.endsWith('.epub')) {
      return Icons.description_outlined;
    }
    return Icons.insert_drive_file_outlined;
  }

  Widget _buildFileSelectionSection(AppTheme colors) {
    final preview = _parsedPreview;
    if (preview == null || _treeRoots.isEmpty) return const SizedBox.shrink();

    int selectedCount = 0;
    int selectedBytes = 0;
    for (final f in preview.files) {
      final p = f.id < _filePriorities.length ? _filePriorities[f.id] : 1;
      if (p != 0) {
        selectedCount++;
        selectedBytes += f.size;
      }
    }
    final totalBytes = preview.totalSize;
    final visibleItems = _getVisibleItems();

    return Container(
      margin: const EdgeInsets.only(top: 12),
      decoration: BoxDecoration(
        color: colors.searchBarBackgroundColor,
        borderRadius: BorderRadius.circular(6),
        border: Border.all(color: colors.searchBarBorderColor),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // Header: selection summary + All / None actions
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
            decoration: BoxDecoration(
              color: colors.tableHeaderBackgroundColor,
              borderRadius: const BorderRadius.vertical(
                top: Radius.circular(5),
              ),
              border: Border(
                bottom: BorderSide(color: colors.dividerColor, width: 0.8),
              ),
            ),
            child: Row(
              children: [
                Expanded(
                  child: Text(
                    '$selectedCount/${preview.files.length} files • '
                    '${formatBytesDynamic(selectedBytes.toString())} / ${formatBytesDynamic(totalBytes.toString())}',
                    style: TextStyle(
                      color: colors.tablePrimaryTextColor,
                      fontSize: 11,
                      fontWeight: FontWeight.w600,
                    ),
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
                const SizedBox(width: 6),
                _buildTinyAction(
                  colors,
                  'All',
                  () => _setAllFilesPriority(1),
                  colors.accentGreenColor,
                ),
                const SizedBox(width: 4),
                _buildTinyAction(
                  colors,
                  'None',
                  () => _setAllFilesPriority(0),
                  colors.accentRedColor,
                ),
              ],
            ),
          ),
          // Filter input for multi-file torrents
          if (preview.files.length > 5)
            Padding(
              padding: const EdgeInsets.fromLTRB(8, 6, 8, 2),
              child: SizedBox(
                height: 28,
                child: TextField(
                  controller: _fileSearchController,
                  enabled: !_isSubmitting,
                  style: TextStyle(
                    color: colors.searchBarTextColor,
                    fontSize: 11,
                  ),
                  decoration: InputDecoration(
                    isDense: true,
                    hintText: 'Filter files...',
                    hintStyle: TextStyle(
                      color: colors.searchBarHintColor,
                      fontSize: 11,
                    ),
                    contentPadding: const EdgeInsets.symmetric(
                      horizontal: 8,
                      vertical: 0,
                    ),
                    prefixIcon: Icon(
                      Icons.search,
                      size: 14,
                      color: colors.searchBarIconColor,
                    ),
                    prefixIconConstraints: const BoxConstraints(
                      minWidth: 26,
                      minHeight: 14,
                    ),
                    suffixIcon: _fileSearchQuery.isNotEmpty
                        ? InkWell(
                            onTap: () {
                              _fileSearchController.clear();
                              setState(() => _fileSearchQuery = '');
                            },
                            child: Icon(
                              Icons.clear,
                              size: 14,
                              color: colors.searchBarIconColor,
                            ),
                          )
                        : null,
                    suffixIconConstraints: const BoxConstraints(
                      minWidth: 22,
                      minHeight: 14,
                    ),
                    filled: true,
                    fillColor: colors.scaffoldBackgroundColor,
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(4),
                      borderSide: BorderSide(
                        color: colors.searchBarBorderColor,
                      ),
                    ),
                    enabledBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(4),
                      borderSide: BorderSide(
                        color: colors.searchBarBorderColor,
                      ),
                    ),
                    focusedBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(4),
                      borderSide: BorderSide(
                        color: colors.searchBarActiveBorderColor,
                      ),
                    ),
                  ),
                  onChanged: (val) => setState(() => _fileSearchQuery = val),
                ),
              ),
            ),
          // Scrollable tree rows
          ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: 220),
            child: ListView.builder(
              shrinkWrap: true,
              padding: const EdgeInsets.symmetric(vertical: 4),
              itemCount: visibleItems.length,
              itemBuilder: (context, index) {
                final item = visibleItems[index];
                final node = item.node;
                final isDir = node.isDirectory;
                final isExpanded =
                    _expandedPaths.contains(node.fullPath) ||
                    _fileSearchQuery.isNotEmpty;
                final selState = node.selectionState(_filePriorities);
                final isSkipped = selState == false;
                final prioLabel = node.priorityLabel(_filePriorities);
                final prioColor = _priorityColor(colors, prioLabel);

                return InkWell(
                  onTap: isDir
                      ? () {
                          setState(() {
                            if (_expandedPaths.contains(node.fullPath)) {
                              _expandedPaths.remove(node.fullPath);
                            } else {
                              _expandedPaths.add(node.fullPath);
                            }
                          });
                        }
                      : () => _toggleNodeSelection(node),
                  child: Padding(
                    padding: EdgeInsets.fromLTRB(
                      6 + (item.depth * 14.0).clamp(0.0, 56.0),
                      3,
                      8,
                      3,
                    ),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 20,
                          height: 20,
                          child: Checkbox(
                            tristate: true,
                            value: selState,
                            materialTapTargetSize:
                                MaterialTapTargetSize.shrinkWrap,
                            visualDensity: VisualDensity.compact,
                            activeColor: colors.accentBlueColor,
                            onChanged: _isSubmitting
                                ? null
                                : (_) => _toggleNodeSelection(node),
                          ),
                        ),
                        const SizedBox(width: 4),
                        if (isDir) ...[
                          Icon(
                            isExpanded
                                ? Icons.arrow_drop_down
                                : Icons.arrow_right,
                            size: 16,
                            color: colors.tableSecondaryTextColor,
                          ),
                          Icon(
                            isExpanded ? Icons.folder_open : Icons.folder,
                            size: 14,
                            color: isSkipped
                                ? colors.tableSecondaryTextColor
                                : colors.accentAmberColor,
                          ),
                        ] else ...[
                          const SizedBox(width: 16),
                          Icon(
                            _getFileIcon(node.name),
                            size: 13,
                            color: colors.tableSecondaryTextColor,
                          ),
                        ],
                        const SizedBox(width: 6),
                        Expanded(
                          child: Text(
                            node.name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              color: isSkipped
                                  ? colors.tableSecondaryTextColor
                                  : colors.tablePrimaryTextColor,
                              fontSize: 11.5,
                              fontWeight: isDir
                                  ? FontWeight.w600
                                  : FontWeight.normal,
                              decoration: isSkipped
                                  ? TextDecoration.lineThrough
                                  : null,
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text(
                          formatBytesDynamic(node.totalSize.toString()),
                          style: TextStyle(
                            color: colors.tableSecondaryTextColor,
                            fontSize: 10.5,
                          ),
                        ),
                        const SizedBox(width: 6),
                        PopupMenuButton<int>(
                          enabled: !_isSubmitting,
                          tooltip: 'Priority',
                          color: colors.popupMenuBackgroundColor,
                          padding: EdgeInsets.zero,
                          onSelected: (lvl) => _setNodePriority(node, lvl),
                          itemBuilder: (_) => _priorityOptions.map((opt) {
                            final (lvl, label) = opt;
                            final optColor = _priorityColor(colors, label);
                            final isSel =
                                prioLabel.toLowerCase() == label.toLowerCase();
                            return PopupMenuItem<int>(
                              value: lvl,
                              height: 30,
                              child: Row(
                                children: [
                                  Icon(
                                    isSel
                                        ? Icons.check_rounded
                                        : Icons.circle_outlined,
                                    size: 12,
                                    color: isSel
                                        ? optColor
                                        : colors.tableSecondaryTextColor,
                                  ),
                                  const SizedBox(width: 8),
                                  Text(
                                    label == 'Skip'
                                        ? 'Do Not Download (Skip)'
                                        : label,
                                    style: TextStyle(
                                      color: optColor,
                                      fontSize: 11.5,
                                      fontWeight: isSel
                                          ? FontWeight.bold
                                          : FontWeight.normal,
                                    ),
                                  ),
                                ],
                              ),
                            );
                          }).toList(),
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 5,
                              vertical: 1.5,
                            ),
                            decoration: BoxDecoration(
                              color: colors.dataCardBackgroundColor,
                              borderRadius: BorderRadius.circular(3),
                              border: Border.all(
                                color: prioColor.withValues(alpha: 0.45),
                                width: 0.7,
                              ),
                            ),
                            child: Text(
                              prioLabel,
                              style: TextStyle(
                                color: prioColor,
                                fontSize: 9.5,
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                );
              },
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildTinyAction(
    AppTheme colors,
    String label,
    VoidCallback onTap,
    Color accent,
  ) {
    return InkWell(
      borderRadius: BorderRadius.circular(4),
      onTap: _isSubmitting ? null : onTap,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
        decoration: BoxDecoration(
          color: accent.withValues(alpha: 0.14),
          borderRadius: BorderRadius.circular(4),
          border: Border.all(color: accent.withValues(alpha: 0.45), width: 0.7),
        ),
        child: Text(
          label,
          style: TextStyle(
            color: accent,
            fontSize: 10,
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
    );
  }

  Widget _buildModeTab({
    required AddTorrentSourceMode mode,
    required IconData icon,
    required String label,
  }) {
    final colors = context.appColors;
    final selected = _mode == mode;
    return Expanded(
      child: InkWell(
        onTap: _isSubmitting
            ? null
            : () => setState(() {
                  _mode = mode;
                  _errorMessage = null;
                  if (mode == AddTorrentSourceMode.torrentFile) {
                    if (_pickedFile != null) {
                      _applyTorrentBytesPreview(
                        _pickedFile!.bytes,
                        notify: false,
                      );
                    } else {
                      _clearTreeState();
                    }
                  } else {
                    if (_fetchedMagnetTorrentBytes != null &&
                        _singleMagnetUri == _fetchedMagnetForUri) {
                      _applyTorrentBytesPreview(
                        _fetchedMagnetTorrentBytes!,
                        notify: false,
                      );
                    } else {
                      _clearTreeState();
                    }
                  }
                }),
        borderRadius: BorderRadius.circular(5),
        child: Container(
          padding: const EdgeInsets.symmetric(vertical: 8),
          decoration: BoxDecoration(
            color: selected
                ? colors.accentBlueColor.withValues(alpha: 0.16)
                : Colors.transparent,
            borderRadius: BorderRadius.circular(5),
            border: Border.all(
              color: selected ? colors.accentBlueColor : Colors.transparent,
            ),
          ),
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              Icon(
                icon,
                size: 15,
                color: selected
                    ? colors.accentBlueColor
                    : colors.tableSecondaryTextColor,
              ),
              const SizedBox(width: 6),
              Text(
                label,
                style: TextStyle(
                  color: selected
                      ? colors.tablePrimaryTextColor
                      : colors.tableSecondaryTextColor,
                  fontSize: 12,
                  fontWeight: selected ? FontWeight.bold : FontWeight.w500,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.appColors;
    final backend = context.read<HydroxyBackend>();
    final storageNames = _storages.isNotEmpty
        ? _storages.map((s) => s.name).toList()
        : <String>['default'];

    final currentStorageModel = _storages.where(
      (s) => s.name == _selectedStorage,
    );
    final knownCategories = currentStorageModel.isNotEmpty
        ? currentStorageModel.first.categories
        : const <String>[];

    final hasMagnetTree =
        _mode == AddTorrentSourceMode.magnet &&
        _fetchedMagnetTorrentBytes != null &&
        _parsedPreview != null;
    final hasFileTree =
        (_mode == AddTorrentSourceMode.torrentFile && _parsedPreview != null) ||
        hasMagnetTree;
    final screenWidth = MediaQuery.of(context).size.width;
    final dialogWidth = hasFileTree
        ? math.min(620.0, screenWidth * 0.92)
        : math.min(440.0, screenWidth * 0.92);

    return AlertDialog(
      backgroundColor: colors.popupMenuBackgroundColor,
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(8),
        side: BorderSide(color: colors.popupMenuBorderColor),
      ),
      title: Row(
        children: [
          Icon(
            Icons.add_circle_outline_rounded,
            color: colors.accentGreenColor,
            size: 20,
          ),
          const SizedBox(width: 10),
          Text(
            backend.supportsMagnet ? 'Add Torrent' : 'Add Torrent File',
            style: TextStyle(
              color: colors.tablePrimaryTextColor,
              fontSize: 16,
              fontWeight: FontWeight.bold,
            ),
          ),
        ],
      ),
      content: SizedBox(
        width: dialogWidth,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (backend.supportsMagnet) ...[
                Container(
                  padding: const EdgeInsets.all(3),
                  decoration: BoxDecoration(
                    color: colors.searchBarBackgroundColor,
                    borderRadius: BorderRadius.circular(6),
                    border: Border.all(color: colors.searchBarBorderColor),
                  ),
                  child: Row(
                    children: [
                      _buildModeTab(
                        mode: AddTorrentSourceMode.magnet,
                        icon: Icons.link_rounded,
                        label: 'Magnet Link',
                      ),
                      const SizedBox(width: 4),
                      _buildModeTab(
                        mode: AddTorrentSourceMode.torrentFile,
                        icon: Icons.upload_file_rounded,
                        label: '.torrent File',
                      ),
                    ],
                  ),
                ),
                const SizedBox(height: 14),
              ],
              if (_errorMessage != null) ...[
                Container(
                  padding: const EdgeInsets.all(10),
                  margin: const EdgeInsets.only(bottom: 12),
                  decoration: BoxDecoration(
                    color: colors.badgeErrorBackgroundColor,
                    borderRadius: BorderRadius.circular(6),
                    border: Border.all(
                      color: colors.accentRedColor.withValues(alpha: 0.5),
                    ),
                  ),
                  child: Text(
                    _errorMessage!,
                    style: TextStyle(
                      color: colors.accentRedColor,
                      fontSize: 12,
                    ),
                  ),
                ),
              ],
              if (_mode == AddTorrentSourceMode.magnet) ...[
                Text(
                  'Magnet URI (one per line)',
                  style: TextStyle(
                    color: colors.tableSecondaryTextColor,
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 6),
                TextField(
                  controller: _magnetController,
                  enabled: !_isSubmitting,
                  minLines: 2,
                  maxLines: 4,
                  style: TextStyle(
                    color: colors.tablePrimaryTextColor,
                    fontSize: 12,
                    fontFamily: 'monospace',
                  ),
                  onChanged: (_) {
                    final single = _singleMagnetUri;
                    if (_fetchedMagnetForUri != null &&
                        single != _fetchedMagnetForUri) {
                      setState(() {
                        _fetchGeneration++;
                        _isFetchingMagnetMeta = false;
                        _fetchedMagnetTorrentBytes = null;
                        _fetchedMagnetForUri = null;
                        _clearTreeState();
                      });
                    } else {
                      setState(() {});
                    }
                  },
                  decoration: InputDecoration(
                    isDense: true,
                    hintText: 'magnet:?xt=urn:btih:...',
                    hintStyle: TextStyle(
                      color: colors.searchBarHintColor,
                      fontSize: 12,
                    ),
                    filled: true,
                    fillColor: colors.searchBarBackgroundColor,
                    contentPadding: const EdgeInsets.all(10),
                    enabledBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(6),
                      borderSide: BorderSide(
                        color: colors.searchBarBorderColor,
                      ),
                    ),
                    focusedBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(6),
                      borderSide: BorderSide(
                        color: colors.searchBarActiveBorderColor,
                      ),
                    ),
                  ),
                ),
                if (_isFetchingMagnetMeta) ...[
                  const SizedBox(height: 10),
                  Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: colors.searchBarBackgroundColor,
                      borderRadius: BorderRadius.circular(6),
                      border: Border.all(color: colors.searchBarBorderColor),
                    ),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 14,
                          height: 14,
                          child: CircularProgressIndicator(
                            strokeWidth: 2,
                            color: colors.accentBlueColor,
                          ),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Text(
                            'Fetching file list from peers...',
                            style: TextStyle(
                              color: colors.tablePrimaryTextColor,
                              fontSize: 12,
                            ),
                          ),
                        ),
                        TextButton(
                          style: TextButton.styleFrom(
                            padding: const EdgeInsets.symmetric(horizontal: 8),
                            minimumSize: const Size(0, 26),
                            tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                          ),
                          onPressed: _cancelMagnetFetch,
                          child: Text(
                            'Cancel',
                            style: TextStyle(
                              color: colors.tableSecondaryTextColor,
                              fontSize: 11.5,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ] else if (_singleMagnetUri != null &&
                    _fetchedMagnetTorrentBytes == null) ...[
                  const SizedBox(height: 8),
                  OutlinedButton.icon(
                    onPressed: _isSubmitting ? null : _fetchMagnetFiles,
                    style: OutlinedButton.styleFrom(
                      foregroundColor: colors.tablePrimaryTextColor,
                      backgroundColor: colors.searchBarBackgroundColor,
                      side: BorderSide(color: colors.searchBarBorderColor),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 12,
                        vertical: 10,
                      ),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(6),
                      ),
                    ),
                    icon: Icon(
                      Icons.account_tree_outlined,
                      size: 16,
                      color: colors.accentBlueColor,
                    ),
                    label: const Text(
                      'Fetch Files (Choose before downloading)',
                      style: TextStyle(fontSize: 12),
                    ),
                  ),
                ],
                if (hasMagnetTree) _buildFileSelectionSection(colors),
              ] else ...[
                Text(
                  'Torrent File (.torrent)',
                  style: TextStyle(
                    color: colors.tableSecondaryTextColor,
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 6),
                OutlinedButton.icon(
                  onPressed: _isSubmitting ? null : _browseFile,
                  style: OutlinedButton.styleFrom(
                    foregroundColor: colors.tablePrimaryTextColor,
                    backgroundColor: colors.searchBarBackgroundColor,
                    side: BorderSide(color: colors.searchBarBorderColor),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 14,
                      vertical: 12,
                    ),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(6),
                    ),
                  ),
                  icon: Icon(
                    Icons.folder_open_rounded,
                    size: 18,
                    color: colors.accentAmberColor,
                  ),
                  label: Text(
                    _pickedFile == null
                        ? 'Browse .torrent file'
                        : _pickedFile!.fileName,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(fontSize: 13),
                  ),
                ),
                _buildFileSelectionSection(colors),
              ],
              const SizedBox(height: 14),
              Text(
                'Storage Target',
                style: TextStyle(
                  color: colors.tableSecondaryTextColor,
                  fontSize: 12,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 6),
              DropdownButtonFormField<String>(
                isExpanded: true,
                initialValue: storageNames.contains(_selectedStorage)
                    ? _selectedStorage
                    : storageNames.first,
                dropdownColor: colors.popupMenuBackgroundColor,
                style: TextStyle(
                  color: colors.tablePrimaryTextColor,
                  fontSize: 13,
                ),
                decoration: InputDecoration(
                  isDense: true,
                  filled: true,
                  fillColor: colors.searchBarBackgroundColor,
                  contentPadding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 9,
                  ),
                  enabledBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(6),
                    borderSide: BorderSide(color: colors.searchBarBorderColor),
                  ),
                  focusedBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(6),
                    borderSide: BorderSide(
                      color: colors.searchBarActiveBorderColor,
                    ),
                  ),
                ),
                items: storageNames
                    .map(
                      (s) => DropdownMenuItem(
                        value: s,
                        child: Text(s, overflow: TextOverflow.ellipsis),
                      ),
                    )
                    .toList(),
                onChanged: _isSubmitting
                    ? null
                    : (val) {
                        if (val != null) {
                          setState(() {
                            _selectedStorage = val;
                            final target = _storages.where(
                              (s) => s.name == val,
                            );
                            if (target.isNotEmpty &&
                                target.first.categories.isNotEmpty) {
                              _categoryController.text =
                                  target.first.categories.first;
                            }
                          });
                        }
                      },
              ),
              const SizedBox(height: 14),
              Text(
                'Category Subfolder',
                style: TextStyle(
                  color: colors.tableSecondaryTextColor,
                  fontSize: 12,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 6),
              TextField(
                controller: _categoryController,
                enabled: !_isSubmitting,
                style: TextStyle(
                  color: colors.tablePrimaryTextColor,
                  fontSize: 13,
                ),
                decoration: InputDecoration(
                  isDense: true,
                  hintText: 'e.g. Linux/ISOs',
                  hintStyle: TextStyle(
                    color: colors.searchBarHintColor,
                    fontSize: 12,
                  ),
                  filled: true,
                  fillColor: colors.searchBarBackgroundColor,
                  contentPadding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 10,
                  ),
                  enabledBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(6),
                    borderSide: BorderSide(color: colors.searchBarBorderColor),
                  ),
                  focusedBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(6),
                    borderSide: BorderSide(
                      color: colors.searchBarActiveBorderColor,
                    ),
                  ),
                ),
              ),
              if (knownCategories.isNotEmpty) ...[
                const SizedBox(height: 8),
                Wrap(
                  spacing: 6,
                  runSpacing: 4,
                  children: knownCategories.take(8).map((cat) {
                    return ActionChip(
                      visualDensity: VisualDensity.compact,
                      backgroundColor: colors.dataCardBackgroundColor,
                      side: BorderSide(color: colors.dividerColor),
                      label: Text(
                        cat,
                        style: TextStyle(
                          color: colors.tableSecondaryTextColor,
                          fontSize: 11,
                        ),
                      ),
                      onPressed: _isSubmitting
                          ? null
                          : () {
                              setState(() {
                                _categoryController.text = cat;
                                _errorMessage = null;
                              });
                            },
                    );
                  }).toList(),
                ),
              ],
              const SizedBox(height: 10),
              InkWell(
                onTap: _isSubmitting
                    ? null
                    : () => setState(() => _sequential = !_sequential),
                borderRadius: BorderRadius.circular(6),
                child: Padding(
                  padding: const EdgeInsets.symmetric(vertical: 4),
                  child: Row(
                    children: [
                      SizedBox(
                        width: 20,
                        height: 20,
                        child: Checkbox(
                          value: _sequential,
                          activeColor: colors.accentGreenColor,
                          onChanged: _isSubmitting
                              ? null
                              : (v) =>
                                    setState(() => _sequential = v ?? false),
                        ),
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          'Download sequentially (first-to-last pieces)',
                          style: TextStyle(
                            color: colors.tablePrimaryTextColor,
                            fontSize: 12,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: _isSubmitting
              ? null
              : () => Navigator.of(context).pop(false),
          child: Text(
            'Cancel',
            style: TextStyle(color: colors.tableSecondaryTextColor),
          ),
        ),
        ElevatedButton(
          style: ElevatedButton.styleFrom(
            backgroundColor: colors.accentGreenColor,
            foregroundColor: Colors.black,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(6),
            ),
          ),
          onPressed: _isSubmitting ? null : _submit,
          child: _isSubmitting
              ? const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : Text(
                  _mode == AddTorrentSourceMode.magnet
                      ? (hasMagnetTree ? 'Add Torrent' : 'Add Magnet')
                      : 'Add Torrent',
                  style: const TextStyle(fontWeight: FontWeight.bold),
                ),
        ),
      ],
    );
  }
}
