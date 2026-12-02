import 'package:material_ui/material_ui.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/models/models.dart';
import 'package:hydroxy_cui/state/torrents_bloc/torrents_bloc.dart';

class AddTorrentDialog extends StatefulWidget {
  const AddTorrentDialog({super.key});

  static Future<bool?> show(BuildContext context) {
    return showDialog<bool>(
      context: context,
      builder: (_) => const AddTorrentDialog(),
    );
  }

  @override
  State<AddTorrentDialog> createState() => _AddTorrentDialogState();
}

class _AddTorrentDialogState extends State<AddTorrentDialog> {
  final TextEditingController _pathController = TextEditingController();
  final TextEditingController _categoryController = TextEditingController(
    text: 'General',
  );

  List<StorageTargetModel> _storages = [];
  String _selectedStorage = 'default';
  bool _isSubmitting = false;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    _loadStorages();
  }

  @override
  void dispose() {
    _pathController.dispose();
    _categoryController.dispose();
    super.dispose();
  }

  Future<void> _loadStorages() async {
    try {
      final items = await context.read<HydroxyBackend>().getStorages();
      if (mounted && items.isNotEmpty) {
        setState(() {
          _storages = items;
          _selectedStorage = items.first.name;
          if (items.first.categories.isNotEmpty) {
            _categoryController.text = items.first.categories.first;
          }
        });
      }
    } catch (_) {}
  }

  Future<void> _browseFile() async {
    final backend = context.read<HydroxyBackend>();
    final picked = await backend.pickTorrentFilePath();
    if (picked != null && picked.trim().isNotEmpty && mounted) {
      setState(() {
        _pathController.text = picked.trim();
        _errorMessage = null;
      });
    }
  }

  Future<void> _submit() async {
    final path = _pathController.text.trim();
    if (path.isEmpty) {
      setState(() {
        _errorMessage = 'Please select or enter a .torrent file path.';
      });
      return;
    }

    final category = _categoryController.text.trim().isEmpty
        ? 'General'
        : _categoryController.text.trim();

    setState(() {
      _isSubmitting = true;
      _errorMessage = null;
    });

    final backend = context.read<HydroxyBackend>();
    final err = await backend.addTorrentFile(
      filePath: path,
      storage: _selectedStorage,
      category: category,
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

    return AlertDialog(
      backgroundColor: colors.popupMenuBackgroundColor,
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
            'Add Torrent File',
            style: TextStyle(
              color: colors.tablePrimaryTextColor,
              fontSize: 16,
              fontWeight: FontWeight.bold,
            ),
          ),
        ],
      ),
      content: ConstrainedBox(
        constraints: const BoxConstraints(minWidth: 360, maxWidth: 460),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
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
                  style: TextStyle(color: colors.accentRedColor, fontSize: 12),
                ),
              ),
            ],
            Text(
              'Torrent File (.torrent)',
              style: TextStyle(
                color: colors.tableSecondaryTextColor,
                fontSize: 12,
                fontWeight: FontWeight.w600,
              ),
            ),
            const SizedBox(height: 6),
            Row(
              children: [
                Expanded(
                  child: TextField(
                    controller: _pathController,
                    style: TextStyle(
                      color: colors.tablePrimaryTextColor,
                      fontSize: 13,
                    ),
                    decoration: InputDecoration(
                      isDense: true,
                      hintText: '/path/to/file.torrent',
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
                ),
                if (backend.supportsNativeFilePicker) ...[
                  const SizedBox(width: 8),
                  OutlinedButton.icon(
                    onPressed: _isSubmitting ? null : _browseFile,
                    style: OutlinedButton.styleFrom(
                      foregroundColor: colors.tablePrimaryTextColor,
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
                      Icons.folder_open_rounded,
                      size: 16,
                      color: colors.accentAmberColor,
                    ),
                    label: const Text('Browse', style: TextStyle(fontSize: 12)),
                  ),
                ],
              ],
            ),
            const SizedBox(height: 14),
            Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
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
                        items: storageNames
                            .map(
                              (s) => DropdownMenuItem(value: s, child: Text(s)),
                            )
                            .toList(),
                        onChanged: (val) {
                          if (val != null) {
                            setState(() => _selectedStorage = val);
                          }
                        },
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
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
                        style: TextStyle(
                          color: colors.tablePrimaryTextColor,
                          fontSize: 13,
                        ),
                        decoration: InputDecoration(
                          isDense: true,
                          hintText: 'General',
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
                    ],
                  ),
                ),
              ],
            ),
            if (knownCategories.isNotEmpty) ...[
              const SizedBox(height: 8),
              Wrap(
                spacing: 6,
                runSpacing: 4,
                children: knownCategories.take(6).map((cat) {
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
                    onPressed: () {
                      setState(() {
                        _categoryController.text = cat;
                      });
                    },
                  );
                }).toList(),
              ),
            ],
          ],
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
              : const Text(
                  'Add Torrent',
                  style: TextStyle(fontWeight: FontWeight.bold),
                ),
        ),
      ],
    );
  }
}
