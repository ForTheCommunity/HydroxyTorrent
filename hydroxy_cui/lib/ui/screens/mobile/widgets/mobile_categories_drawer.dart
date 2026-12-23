import 'package:material_ui/material_ui.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_cui/configs/converter.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/models/models.dart';
import 'package:hydroxy_cui/state/themes_bloc/themes_bloc.dart';
import 'package:hydroxy_cui/state/torrents_bloc/torrents_bloc.dart';
import 'package:hydroxy_cui/themes/app_theme.dart';
import 'package:hydroxy_cui/ui/widgets/about_dialog.dart';
import 'package:hydroxy_cui/ui/widgets/category_dialogs.dart';
import 'package:hydroxy_cui/ui/widgets/hydroxy_app_logo.dart';

class MobileCategoriesDrawer extends StatefulWidget {
  final String? selectedFilter;
  final ValueChanged<String?> onFilterSelected;
  final SystemStatsModel? systemStats;
  final VoidCallback onShowLogs;
  final VoidCallback? onSwitchAccount;
  final VoidCallback onLogout;
  final VoidCallback onShutdown;

  const MobileCategoriesDrawer({
    super.key,
    required this.selectedFilter,
    required this.onFilterSelected,
    this.systemStats,
    required this.onShowLogs,
    this.onSwitchAccount,
    required this.onLogout,
    required this.onShutdown,
  });

  @override
  State<MobileCategoriesDrawer> createState() => _MobileCategoriesDrawerState();
}

class _MobileCategoriesDrawerState extends State<MobileCategoriesDrawer> {
  final Set<String> _expandedStorages = {};
  List<StorageTargetModel> _storages = [];

  @override
  void initState() {
    super.initState();
    _loadStorages();
  }

  Future<void> _loadStorages() async {
    final backend = context.read<HydroxyBackend>();
    if (!backend.isReady) return;
    try {
      final items = await backend.getStorages();
      if (mounted) {
        setState(() {
          _storages = items;
        });
      }
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.appColors;

    return Drawer(
      backgroundColor: colors.sidebarBackgroundColor,
      child: SafeArea(
        child: Column(
          children: [
            // Drawer Header
            _buildDrawerHeader(context),

            Divider(color: colors.dividerColor, height: 1),

            // Scrollable Filters & Categories List
            Expanded(
              child: BlocBuilder<TorrentsBloc, TorrentsState>(
                builder: (context, state) {
                  final torrents = state.maybeWhen(
                    loaded: (torrents) => torrents,
                    orElse: () => const <TorrentStructure>[],
                  );

                  return ListView(
                    padding: const EdgeInsets.symmetric(vertical: 8),
                    children: [
                      _buildSectionHeader(context, 'STATUS'),
                      _buildStatusItem(
                        context: context,
                        filterKey: 'all',
                        label: 'All Torrents',
                        icon: Icons.all_inbox_rounded,
                        count: torrents.length,
                        activeColor: colors.accentBlueColor,
                      ),
                      _buildStatusItem(
                        context: context,
                        filterKey: 'status:downloading',
                        label: 'Downloading',
                        icon: Icons.arrow_downward_rounded,
                        count: torrents
                            .where(
                              (t) =>
                                  t.status.toLowerCase() == 'downloading' ||
                                  t.status.toLowerCase() == 'fetching_metadata',
                            )
                            .length,
                        activeColor: colors.accentGreenColor,
                      ),
                      _buildStatusItem(
                        context: context,
                        filterKey: 'status:completed',
                        label: 'Seeding',
                        icon: Icons.arrow_upward_rounded,
                        count: torrents
                            .where(
                              (t) =>
                                  t.status.toLowerCase() == 'completed' ||
                                  t.status.toLowerCase() == 'seeding',
                            )
                            .length,
                        activeColor: colors.accentPurpleColor,
                      ),
                      _buildStatusItem(
                        context: context,
                        filterKey: 'status:stalled',
                        label: 'Stalled',
                        icon: Icons.hourglass_empty_rounded,
                        count: torrents
                            .where((t) => t.status.toLowerCase() == 'stalled')
                            .length,
                        activeColor: colors.accentAmberColor,
                      ),
                      _buildStatusItem(
                        context: context,
                        filterKey: 'status:queued',
                        label: 'Queued',
                        icon: Icons.schedule_rounded,
                        count: torrents
                            .where((t) => t.status.toLowerCase() == 'queued')
                            .length,
                        activeColor: colors.tableAccentTextColor,
                      ),
                      _buildStatusItem(
                        context: context,
                        filterKey: 'status:paused',
                        label: 'Paused',
                        icon: Icons.pause_circle_outline_rounded,
                        count: torrents
                            .where(
                              (t) =>
                                  t.status.toLowerCase() == 'paused' ||
                                  t.status.toLowerCase() == 'stopped',
                            )
                            .length,
                        activeColor: colors.tableSecondaryTextColor,
                      ),

                      const SizedBox(height: 12),
                      _buildStoragesSection(context, torrents),
                    ],
                  );
                },
              ),
            ),

            Divider(color: colors.dividerColor, height: 1),

            // Bottom Actions (Theme, Logs, Logout, Shutdown)
            _buildDrawerFooter(context),
          ],
        ),
      ),
    );
  }

  Widget _buildDrawerHeader(BuildContext context) {
    final colors = context.appColors;
    final backend = context.read<HydroxyBackend>();

    return Container(
      padding: const EdgeInsets.all(16),
      color: colors.titleBarBackgroundColor,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Container(
                padding: const EdgeInsets.all(8),
                decoration: BoxDecoration(
                  color: Color.fromRGBO(
                    colors.accentBlueColor.red,
                    colors.accentBlueColor.green,
                    colors.accentBlueColor.blue,
                    0.15,
                  ),
                  shape: BoxShape.circle,
                ),
                child: const HydroxyAppLogo(size: 26),
              ),
              const SizedBox(width: 12),
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    backend.appTitle,
                    style: TextStyle(
                      color: colors.titleBarTextColor,
                      fontSize: 16,
                      fontWeight: FontWeight.bold,
                      letterSpacing: 0.3,
                    ),
                  ),
                  Text(
                    backend.appSubtitle,
                    style: TextStyle(
                      color: Color.fromRGBO(
                        colors.sidebarItemTextColor.red,
                        colors.sidebarItemTextColor.green,
                        colors.sidebarItemTextColor.blue,
                        0.7,
                      ),
                      fontSize: 11,
                    ),
                  ),
                ],
              ),
            ],
          ),

          if (widget.systemStats != null) ...[
            const SizedBox(height: 12),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
              decoration: BoxDecoration(
                color: colors.searchBarBackgroundColor,
                borderRadius: BorderRadius.circular(6),
                border: Border.all(color: colors.dividerColor, width: 0.8),
              ),
              child: Column(
                children: [
                  Row(
                    children: [
                      Icon(
                        Icons.memory_rounded,
                        size: 14,
                        color: colors.accentPurpleColor,
                      ),
                      const SizedBox(width: 6),
                      Text(
                        '${backend.processMemoryLabel}: ${formatBytesDynamic(widget.systemStats!.processRssBytes.toString())}',
                        style: TextStyle(
                          color: colors.sidebarItemTextColor,
                          fontSize: 11,
                          fontFamily: 'monospace',
                        ),
                      ),
                      const Spacer(),
                      Icon(
                        Icons.pie_chart_outline_rounded,
                        size: 14,
                        color: colors.accentBlueColor,
                      ),
                      const SizedBox(width: 6),
                      Text(
                        'Sys: ${(widget.systemStats!.systemMemoryUsagePercent * 100).toStringAsFixed(0)}%',
                        style: TextStyle(
                          color: colors.sidebarItemTextColor,
                          fontSize: 11,
                          fontFamily: 'monospace',
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      Icon(
                        Icons.hub_outlined,
                        size: 14,
                        color: !widget.systemStats!.dhtEnabled
                            ? colors.tableSecondaryTextColor
                            : (widget.systemStats!.dhtNodes > 0
                                  ? colors.accentGreenColor
                                  : colors.accentAmberColor),
                      ),
                      const SizedBox(width: 6),
                      Text(
                        widget.systemStats!.dhtEnabled
                            ? 'DHT: ${widget.systemStats!.dhtNodes} nodes (${widget.systemStats!.dhtGoodNodes} good)'
                            : 'DHT: Disabled',
                        style: TextStyle(
                          color: colors.sidebarItemTextColor,
                          fontSize: 11,
                          fontFamily: 'monospace',
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildSectionHeader(BuildContext context, String title) {
    final colors = context.appColors;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
      child: Text(
        title,
        style: TextStyle(
          color: Color.fromRGBO(
            colors.sidebarItemTextColor.red,
            colors.sidebarItemTextColor.green,
            colors.sidebarItemTextColor.blue,
            0.6,
          ),
          fontSize: 11,
          fontWeight: FontWeight.bold,
          letterSpacing: 0.8,
        ),
      ),
    );
  }

  Widget _buildStatusItem({
    required BuildContext context,
    required String filterKey,
    required String label,
    required IconData icon,
    required int count,
    required Color activeColor,
  }) {
    final colors = context.appColors;
    final isSelected =
        widget.selectedFilter == filterKey ||
        (widget.selectedFilter == null && filterKey == 'all');

    return InkWell(
      onTap: () {
        widget.onFilterSelected(filterKey == 'all' ? null : filterKey);
        Navigator.of(context).pop();
      },
      child: Container(
        margin: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        decoration: BoxDecoration(
          color: isSelected
              ? colors.sidebarSelectedItemBackgroundColor
              : Colors.transparent,
          borderRadius: BorderRadius.circular(8),
        ),
        child: Row(
          children: [
            Icon(
              icon,
              size: 18,
              color: isSelected ? activeColor : colors.sidebarIconColor,
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Text(
                label,
                style: TextStyle(
                  color: isSelected
                      ? colors.sidebarSelectedItemTextColor
                      : colors.sidebarItemTextColor,
                  fontSize: 13,
                  fontWeight: isSelected ? FontWeight.bold : FontWeight.w500,
                ),
              ),
            ),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(
                color: isSelected
                    ? Color.fromRGBO(
                        activeColor.red,
                        activeColor.green,
                        activeColor.blue,
                        0.2,
                      )
                    : Color.fromRGBO(
                        colors.dividerColor.red,
                        colors.dividerColor.green,
                        colors.dividerColor.blue,
                        0.3,
                      ),
                borderRadius: BorderRadius.circular(10),
              ),
              child: Text(
                '$count',
                style: TextStyle(
                  color: isSelected
                      ? activeColor
                      : Color.fromRGBO(
                          colors.sidebarItemTextColor.red,
                          colors.sidebarItemTextColor.green,
                          colors.sidebarItemTextColor.blue,
                          0.7,
                        ),
                  fontSize: 11,
                  fontWeight: FontWeight.bold,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildStoragesSection(
    BuildContext context,
    List<TorrentStructure> torrents,
  ) {
    final storageNames = <String>{
      ..._storages.map((s) => s.name),
      ...torrents.map((t) => t.storage.isEmpty ? 'default' : t.storage),
    };
    if (storageNames.isEmpty) {
      storageNames.add('default');
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _buildSectionHeader(context, 'STORAGE DISKS'),
        for (final storageName in storageNames) ...[
          _buildStorageDiskItem(context, storageName, torrents),
        ],
      ],
    );
  }

  Widget _buildStorageDiskItem(
    BuildContext context,
    String storageName,
    List<TorrentStructure> torrents,
  ) {
    final colors = context.appColors;
    final isExpanded = _expandedStorages.contains(storageName);
    final storageTorrents = torrents
        .where(
          (t) => (t.storage.isEmpty ? 'default' : t.storage) == storageName,
        )
        .toList();

    final knownCats = _storages
        .firstWhere(
          (s) => s.name == storageName,
          orElse: () => StorageTargetModel(
            name: storageName,
            watchDirectory: '',
            downloadDirectory: '',
          ),
        )
        .categories;

    final allCats = <String>{
      ...knownCats,
      ...storageTorrents
          .map((t) => t.category.trim())
          .where((c) => c.isNotEmpty),
    }.toList()..sort();

    final uncategorizedCount = storageTorrents
        .where((t) => t.category.trim().isEmpty)
        .length;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        // Storage Disk Header with collapse/expand toggle
        _buildStorageHeaderItem(
          context: context,
          storageName: storageName,
          count: storageTorrents.length,
          isExpanded: isExpanded,
          onToggleExpand: () {
            setState(() {
              if (isExpanded) {
                _expandedStorages.remove(storageName);
              } else {
                _expandedStorages.add(storageName);
              }
            });
          },
        ),

        // Nested Categories (only shown when expanded)
        if (isExpanded) ...[
          if (allCats.isEmpty && uncategorizedCount == 0)
            Padding(
              padding: const EdgeInsets.only(left: 44, top: 4, bottom: 6),
              child: Text(
                'No categories in this storage',
                style: TextStyle(
                  color: Color.fromRGBO(
                    colors.sidebarItemTextColor.red,
                    colors.sidebarItemTextColor.green,
                    colors.sidebarItemTextColor.blue,
                    0.4,
                  ),
                  fontSize: 11,
                  fontStyle: FontStyle.italic,
                ),
              ),
            ),
          ...allCats.map((cat) {
            final catCount = storageTorrents.where((t) {
              final tc = t.category.trim();
              return tc == cat || tc.startsWith('$cat/');
            }).length;
            final filterKey = 'storage:$storageName/category:$cat';
            final supportsCatMgmt =
                context.read<HydroxyBackend>().supportsCategoryManagement;
            final maxDepth = _storages
                .where((s) => s.name == storageName)
                .map((s) => s.maxDepth)
                .firstOrNull ??
                3;
            final currentDepth = cat
                .split('/')
                .where((s) => s.trim().isNotEmpty)
                .length;

            return _buildCategoryItem(
              context: context,
              filterKey: filterKey,
              displayLabel: cat,
              icon: Icons.folder_outlined,
              count: catCount,
              indent: 32.0,
              onAddSubcategory: supportsCatMgmt && currentDepth < maxDepth
                  ? () async {
                      final created = await CategoryDialogs.showCreateCategory(
                        context,
                        storage: storageName,
                        parentCategory: cat,
                        maxDepth: maxDepth,
                      );
                      if (created != null && mounted) {
                        setState(() => _expandedStorages.add(storageName));
                        await _loadStorages();
                      }
                    }
                  : null,
              onDelete: supportsCatMgmt
                  ? () async {
                      final deleted = await CategoryDialogs.showDeleteCategory(
                        context,
                        storage: storageName,
                        category: cat,
                        torrentCount: catCount,
                      );
                      if (deleted == true && mounted) {
                        final sel = widget.selectedFilter;
                        if (sel == filterKey ||
                            (sel != null && sel.startsWith('$filterKey/'))) {
                          widget.onFilterSelected(null);
                        }
                        await _loadStorages();
                      }
                    }
                  : null,
            );
          }),

          if (uncategorizedCount > 0)
            _buildCategoryItem(
              context: context,
              filterKey: 'storage:$storageName/category:',
              displayLabel: 'Uncategorized',
              icon: Icons.folder_off_outlined,
              count: uncategorizedCount,
              indent: 32.0,
            ),
        ],
      ],
    );
  }

  Widget _buildStorageHeaderItem({
    required BuildContext context,
    required String storageName,
    required int count,
    required bool isExpanded,
    required VoidCallback onToggleExpand,
  }) {
    final colors = context.appColors;
    final filterKey = 'storage:$storageName';
    final isSelected = widget.selectedFilter == filterKey;

    return Container(
      margin: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
      decoration: BoxDecoration(
        color: isSelected
            ? colors.sidebarSelectedItemBackgroundColor
            : Colors.transparent,
        borderRadius: BorderRadius.circular(8),
      ),
      child: Row(
        children: [
          // Expand / Collapse Chevron Button (toggles without closing drawer)
          InkWell(
            onTap: onToggleExpand,
            borderRadius: BorderRadius.circular(6),
            child: Padding(
              padding: const EdgeInsets.only(
                left: 8,
                right: 4,
                top: 8,
                bottom: 8,
              ),
              child: Icon(
                isExpanded
                    ? Icons.keyboard_arrow_down_rounded
                    : Icons.keyboard_arrow_right_rounded,
                size: 20,
                color: colors.sidebarIconColor,
              ),
            ),
          ),
          // Storage Filter Click Area (Icon + Name + Count)
          Expanded(
            child: InkWell(
              onTap: () {
                widget.onFilterSelected(filterKey);
                Navigator.of(context).pop();
              },
              borderRadius: BorderRadius.circular(6),
              child: Padding(
                padding: const EdgeInsets.only(
                  left: 4,
                  right: 12,
                  top: 9,
                  bottom: 9,
                ),
                child: Row(
                  children: [
                    Icon(
                      Icons.dns_rounded,
                      size: 18,
                      color: isSelected
                          ? colors.accentAmberColor
                          : colors.accentPurpleColor,
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        storageName,
                        style: TextStyle(
                          color: isSelected
                              ? colors.sidebarSelectedItemTextColor
                              : colors.sidebarItemTextColor,
                          fontSize: 13,
                          fontWeight: FontWeight.bold,
                        ),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    const SizedBox(width: 6),
                    Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 6,
                        vertical: 1,
                      ),
                      decoration: BoxDecoration(
                        color: isSelected
                            ? Color.fromRGBO(
                                colors.accentAmberColor.red,
                                colors.accentAmberColor.green,
                                colors.accentAmberColor.blue,
                                0.2,
                              )
                            : Color.fromRGBO(
                                colors.dividerColor.red,
                                colors.dividerColor.green,
                                colors.dividerColor.blue,
                                0.3,
                              ),
                        borderRadius: BorderRadius.circular(8),
                      ),
                      child: Text(
                        '$count',
                        style: TextStyle(
                          color: isSelected
                              ? colors.accentAmberColor
                              : Color.fromRGBO(
                                  colors.sidebarItemTextColor.red,
                                  colors.sidebarItemTextColor.green,
                                  colors.sidebarItemTextColor.blue,
                                  0.7,
                                ),
                          fontSize: 10,
                          fontWeight: FontWeight.bold,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
          if (context.read<HydroxyBackend>().supportsCategoryManagement)
            IconButton(
              icon: Icon(
                Icons.create_new_folder_outlined,
                size: 16,
                color: colors.sidebarIconColor,
              ),
              tooltip: 'New category in $storageName',
              visualDensity: VisualDensity.compact,
              onPressed: () async {
                final maxDepth = _storages
                    .where((s) => s.name == storageName)
                    .map((s) => s.maxDepth)
                    .firstOrNull ??
                    3;
                final created = await CategoryDialogs.showCreateCategory(
                  context,
                  storage: storageName,
                  maxDepth: maxDepth,
                );
                if (created != null && mounted) {
                  setState(() => _expandedStorages.add(storageName));
                  await _loadStorages();
                }
              },
            ),
        ],
      ),
    );
  }

  Widget _buildCategoryItem({
    required BuildContext context,
    required String filterKey,
    required String displayLabel,
    required IconData icon,
    required int count,
    bool isStorageHeader = false,
    double indent = 12.0,
    VoidCallback? onAddSubcategory,
    VoidCallback? onDelete,
  }) {
    final colors = context.appColors;
    final isSelected = widget.selectedFilter == filterKey;

    return InkWell(
      onTap: () {
        widget.onFilterSelected(filterKey);
        Navigator.of(context).pop();
      },
      child: Container(
        margin: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
        padding: EdgeInsets.only(left: indent, right: 12, top: 9, bottom: 9),
        decoration: BoxDecoration(
          color: isSelected
              ? colors.sidebarSelectedItemBackgroundColor
              : Colors.transparent,
          borderRadius: BorderRadius.circular(8),
        ),
        child: Row(
          children: [
            Icon(
              icon,
              size: isStorageHeader ? 18 : 16,
              color: isSelected
                  ? colors.accentAmberColor
                  : (isStorageHeader
                        ? colors.accentPurpleColor
                        : colors.sidebarIconColor),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Text(
                displayLabel,
                style: TextStyle(
                  color: isSelected
                      ? colors.sidebarSelectedItemTextColor
                      : colors.sidebarItemTextColor,
                  fontSize: isStorageHeader ? 13 : 12,
                  fontWeight: (isSelected || isStorageHeader)
                      ? FontWeight.bold
                      : FontWeight.normal,
                ),
              ),
            ),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
              decoration: BoxDecoration(
                color: isSelected
                    ? Color.fromRGBO(
                        colors.accentAmberColor.red,
                        colors.accentAmberColor.green,
                        colors.accentAmberColor.blue,
                        0.2,
                      )
                    : Color.fromRGBO(
                        colors.dividerColor.red,
                        colors.dividerColor.green,
                        colors.dividerColor.blue,
                        0.3,
                      ),
                borderRadius: BorderRadius.circular(8),
              ),
              child: Text(
                '$count',
                style: TextStyle(
                  color: isSelected
                      ? colors.accentAmberColor
                      : Color.fromRGBO(
                          colors.sidebarItemTextColor.red,
                          colors.sidebarItemTextColor.green,
                          colors.sidebarItemTextColor.blue,
                          0.7,
                        ),
                  fontSize: 10,
                  fontWeight: FontWeight.bold,
                ),
              ),
            ),
            if (onAddSubcategory != null || onDelete != null) ...[
              const SizedBox(width: 4),
              PopupMenuButton<String>(
                tooltip: 'Category actions',
                padding: EdgeInsets.zero,
                color: colors.popupMenuBackgroundColor,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(8),
                  side: BorderSide(color: colors.popupMenuBorderColor),
                ),
                onSelected: (value) {
                  if (value == 'add_sub') {
                    onAddSubcategory?.call();
                  } else if (value == 'delete') {
                    onDelete?.call();
                  }
                },
                itemBuilder: (context) => [
                  if (onAddSubcategory != null)
                    PopupMenuItem<String>(
                      value: 'add_sub',
                      height: 36,
                      child: Row(
                        children: [
                          Icon(
                            Icons.create_new_folder_outlined,
                            size: 16,
                            color: colors.accentBlueColor,
                          ),
                          const SizedBox(width: 8),
                          Text(
                            'New Subcategory',
                            style: TextStyle(
                              color: colors.tablePrimaryTextColor,
                              fontSize: 13,
                            ),
                          ),
                        ],
                      ),
                    ),
                  if (onDelete != null)
                    PopupMenuItem<String>(
                      value: 'delete',
                      height: 36,
                      child: Row(
                        children: [
                          Icon(
                            Icons.delete_outline_rounded,
                            size: 16,
                            color: colors.accentRedColor,
                          ),
                          const SizedBox(width: 8),
                          Text(
                            'Delete Category',
                            style: TextStyle(
                              color: colors.accentRedColor,
                              fontSize: 13,
                            ),
                          ),
                        ],
                      ),
                    ),
                ],
                child: Padding(
                  padding: const EdgeInsets.all(4),
                  child: Icon(
                    Icons.menu_rounded,
                    size: 16,
                    color: colors.sidebarIconColor,
                  ),
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }

  Widget _buildDrawerFooter(BuildContext context) {
    final colors = context.appColors;
    final themesBloc = context.read<ThemesBloc>();

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      child: Column(
        children: [
          // Theme Selector Tile
          PopupMenuButton<AppTheme>(
            color: colors.popupMenuBackgroundColor,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(8),
              side: BorderSide(color: colors.popupMenuBorderColor),
            ),
            onSelected: (theme) => themesBloc.add(ChangeThemeEvent(theme)),
            itemBuilder: (context) {
              return ThemesBloc.availableThemes.map((theme) {
                final isSelected = theme.themeCode == colors.themeCode;
                return PopupMenuItem<AppTheme>(
                  value: theme,
                  child: Row(
                    children: [
                      Icon(
                        isSelected ? Icons.check_circle : Icons.circle_outlined,
                        size: 16,
                        color: isSelected
                            ? colors.accentGreenColor
                            : colors.tableSecondaryTextColor,
                      ),
                      const SizedBox(width: 10),
                      Text(
                        theme.themeName,
                        style: TextStyle(
                          color: isSelected
                              ? colors.tablePrimaryTextColor
                              : colors.tableSecondaryTextColor,
                          fontSize: 13,
                        ),
                      ),
                    ],
                  ),
                );
              }).toList();
            },
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(6),
                border: Border.all(color: colors.dividerColor),
              ),
              child: Row(
                children: [
                  Icon(
                    Icons.palette_outlined,
                    size: 18,
                    color: colors.titleBarIconColor,
                  ),
                  const SizedBox(width: 10),
                  Text(
                    'Theme: ${colors.themeName}',
                    style: TextStyle(
                      color: colors.sidebarItemTextColor,
                      fontSize: 12,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                  const Spacer(),
                  Icon(
                    Icons.arrow_drop_down,
                    size: 18,
                    color: colors.sidebarItemTextColor,
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 6),

          // Action Buttons (2-row layout so buttons never crowd on narrow drawers)
          Builder(
            builder: (context) {
              final backend = context.read<HydroxyBackend>();
              Widget buildFooterAction({
                required IconData icon,
                required String label,
                required Color color,
                required VoidCallback onPressed,
              }) {
                return Expanded(
                  child: TextButton.icon(
                    onPressed: onPressed,
                    icon: Icon(icon, size: 16, color: color),
                    label: Text(
                      label,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: color, fontSize: 12),
                    ),
                    style: TextButton.styleFrom(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 8,
                      ),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(6),
                        side: BorderSide(
                          color: colors.dividerColor.withValues(alpha: 0.6),
                        ),
                      ),
                    ),
                  ),
                );
              }

              return Column(
                children: [
                  Row(
                    children: [
                      buildFooterAction(
                        icon: Icons.terminal_rounded,
                        label: 'Logs',
                        color: colors.titleBarTextColor,
                        onPressed: () {
                          Navigator.of(context).pop();
                          widget.onShowLogs();
                        },
                      ),
                      const SizedBox(width: 6),
                      buildFooterAction(
                        icon: Icons.info_outline_rounded,
                        label: 'About',
                        color: colors.titleBarTextColor,
                        onPressed: () {
                          final navContext = Navigator.of(context).context;
                          Navigator.of(context).pop();
                          HydroxyAboutDialog.show(navContext);
                        },
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  if (backend.supportsLogout) ...[
                    Row(
                      children: [
                        Expanded(
                          child: PopupMenuButton<String>(
                            color: colors.popupMenuBackgroundColor,
                            shape: RoundedRectangleBorder(
                              borderRadius: BorderRadius.circular(8),
                              side: BorderSide(
                                color: colors.popupMenuBorderColor,
                              ),
                            ),
                            onSelected: (val) {
                              Navigator.of(context).pop();
                              switch (val) {
                                case 'switch':
                                  widget.onSwitchAccount?.call();
                                  break;
                                case 'logout':
                                  widget.onLogout();
                                  break;
                                case 'shutdown':
                                  widget.onShutdown();
                                  break;
                              }
                            },
                            itemBuilder: (_) => [
                              if (backend.supportsSwitchAccount &&
                                  widget.onSwitchAccount != null)
                                PopupMenuItem<String>(
                                  value: 'switch',
                                  height: 36,
                                  child: Row(
                                    children: [
                                      Icon(
                                        Icons.switch_account_outlined,
                                        size: 16,
                                        color: colors.accentBlueColor,
                                      ),
                                      const SizedBox(width: 8),
                                      Text(
                                        'Switch Account',
                                        style: TextStyle(
                                          color: colors.tablePrimaryTextColor,
                                          fontSize: 12.5,
                                        ),
                                      ),
                                    ],
                                  ),
                                ),
                              PopupMenuItem<String>(
                                value: 'logout',
                                height: 36,
                                child: Row(
                                  children: [
                                    Icon(
                                      Icons.logout_rounded,
                                      size: 16,
                                      color: colors.accentAmberColor,
                                    ),
                                    const SizedBox(width: 8),
                                    Text(
                                      'Logout',
                                      style: TextStyle(
                                        color: colors.tablePrimaryTextColor,
                                        fontSize: 12.5,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                              const PopupMenuDivider(height: 8),
                              PopupMenuItem<String>(
                                value: 'shutdown',
                                height: 36,
                                child: Row(
                                  children: [
                                    Icon(
                                      Icons.power_settings_new_rounded,
                                      size: 16,
                                      color: colors.accentRedColor,
                                    ),
                                    const SizedBox(width: 8),
                                    Text(
                                      backend.shutdownDialogTitle,
                                      style: TextStyle(
                                        color: colors.accentRedColor,
                                        fontSize: 12.5,
                                        fontWeight: FontWeight.w600,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                            ],
                            child: Container(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 10,
                                vertical: 9,
                              ),
                              decoration: BoxDecoration(
                                color: colors.dataCardBackgroundColor,
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: colors.dividerColor.withValues(
                                    alpha: 0.7,
                                  ),
                                  width: 0.8,
                                ),
                              ),
                              child: Row(
                                mainAxisAlignment: MainAxisAlignment.center,
                                children: [
                                  Icon(
                                    Icons.power_settings_new_rounded,
                                    size: 15,
                                    color: colors.accentRedColor,
                                  ),
                                  const SizedBox(width: 6),
                                  Flexible(
                                    child: Text(
                                      'Power',
                                      style: TextStyle(
                                        color: colors.accentRedColor,
                                        fontSize: 12,
                                        fontWeight: FontWeight.w600,
                                      ),
                                      overflow: TextOverflow.ellipsis,
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ] else ...[
                    Row(
                      children: [
                        buildFooterAction(
                          icon: Icons.power_settings_new_rounded,
                          label: backend.shutdownLabel,
                          color: colors.accentRedColor,
                          onPressed: () {
                            Navigator.of(context).pop();
                            widget.onShutdown();
                          },
                        ),
                      ],
                    ),
                  ],
                ],
              );
            },
          ),
        ],
      ),
    );
  }
}
