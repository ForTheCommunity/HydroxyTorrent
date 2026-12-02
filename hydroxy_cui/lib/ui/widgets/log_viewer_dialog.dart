import 'dart:async';
import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_bloc/flutter_bloc.dart';
import 'package:hydroxy_cui/configs/extensions.dart';
import 'package:hydroxy_cui/backend/hydroxy_backend.dart';
import 'package:hydroxy_cui/themes/app_theme.dart';

enum LogLevel { all, error, warn, info, debug, trace, normal }

enum LogCategory { major, minor }

class _LogLine {
  final int number;
  final String text;
  final LogLevel level;

  _LogLine({required this.number, required this.text, required this.level});

  static LogLevel detectLevel(String text) {
    final upper = text.toUpperCase();
    if (upper.contains('ERROR') ||
        upper.contains('FATAL') ||
        upper.contains('PANIC') ||
        upper.contains('FAIL')) {
      return LogLevel.error;
    }
    if (upper.contains('WARN')) {
      return LogLevel.warn;
    }
    if (upper.contains('INFO')) {
      return LogLevel.info;
    }
    if (upper.contains('DEBUG')) {
      return LogLevel.debug;
    }
    if (upper.contains('TRACE')) {
      return LogLevel.trace;
    }
    return LogLevel.normal;
  }
}

class LogViewerDialog extends StatefulWidget {
  const LogViewerDialog({super.key});

  static Future<void> show(BuildContext context) {
    return Navigator.of(context).push(
      MaterialPageRoute(
        fullscreenDialog: true,
        builder: (_) => const LogViewerDialog(),
      ),
    );
  }

  @override
  State<LogViewerDialog> createState() => _LogViewerDialogState();
}

class _LogViewerDialogState extends State<LogViewerDialog> {
  static const int _maxLiveMinorLines = 100;

  final ScrollController _verticalController = ScrollController();
  final ScrollController _horizontalController = ScrollController();
  final TextEditingController _searchController = TextEditingController();

  late final HydroxyBackend _backend;
  late final String _subId;
  Timer? _timer;
  bool _isPolling = false;

  LogCategory _selectedCategory = LogCategory.major;

  // Major (Disk-backed) logs state
  String _rawMajorLogs = '';
  List<_LogLine> _majorLines = [];
  bool _isLoadingMajor = true;

  // Minor (Live Broadcast only, ephemeral) logs state
  final List<_LogLine> _minorLines = [];
  int _nextMinorLineNumber = 1;

  bool _autoScroll = true;
  bool _isSearchVisible = false;
  String _searchQuery = '';
  LogLevel _selectedLevelFilter = LogLevel.all;

  @override
  void initState() {
    super.initState();
    _backend = context.read<HydroxyBackend>();
    _subId =
        'rc_${DateTime.now().microsecondsSinceEpoch}_${math.Random().nextInt(999999)}';
    _startPollingForCurrentCategory();
  }

  @override
  void dispose() {
    _timer?.cancel();
    if (_selectedCategory == LogCategory.minor) {
      _backend.unsubscribeMinorLogs(subId: _subId);
    }
    _minorLines.clear();
    _majorLines.clear();
    _rawMajorLogs = '';
    _verticalController.dispose();
    _horizontalController.dispose();
    _searchController.dispose();
    super.dispose();
  }

  void _startPollingForCurrentCategory() {
    _timer?.cancel();
    if (_selectedCategory == LogCategory.major) {
      _fetchMajorLogs();
      _timer = Timer.periodic(const Duration(seconds: 2), (_) {
        if (mounted) {
          _fetchMajorLogs(isAuto: true);
        }
      });
    } else {
      _pollMinorLogs();
      _timer = Timer.periodic(const Duration(seconds: 1), (_) {
        if (mounted) {
          _pollMinorLogs();
        }
      });
    }
  }

  void _switchCategory(LogCategory category) {
    if (_selectedCategory == category) return;
    final previous = _selectedCategory;
    setState(() {
      _selectedCategory = category;
    });
    if (previous == LogCategory.minor) {
      _backend.unsubscribeMinorLogs(subId: _subId);
      _minorLines.clear();
      _nextMinorLineNumber = 1;
    }
    _startPollingForCurrentCategory();
    if (_autoScroll) {
      _scrollToBottom();
    }
  }

  void _scrollToBottom() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_verticalController.hasClients) {
        _verticalController.jumpTo(
          _verticalController.position.maxScrollExtent,
        );
      }
    });
  }

  Future<void> _fetchMajorLogs({bool isAuto = false}) async {
    if (_isPolling) return;
    _isPolling = true;
    try {
      final logs = await _backend.getMajorLogs();
      if (mounted && _selectedCategory == LogCategory.major) {
        final shouldScroll = _autoScroll && (isAuto || _isLoadingMajor);
        final trimmed = logs.trim();
        final raw = trimmed.isEmpty ? 'No major events recorded yet.' : logs;

        final rawLines = raw.split('\n');
        final cappedLines = rawLines.length > 250
            ? rawLines.sublist(rawLines.length - 250)
            : rawLines;
        final parsed = <_LogLine>[];
        for (int i = 0; i < cappedLines.length; i++) {
          final line = cappedLines[i];
          parsed.add(
            _LogLine(
              number: i + 1,
              text: line,
              level: _LogLine.detectLevel(line),
            ),
          );
        }

        setState(() {
          _rawMajorLogs = raw;
          _majorLines = parsed;
          _isLoadingMajor = false;
        });

        if (shouldScroll) {
          _scrollToBottom();
        }
      }
    } catch (e) {
      if (mounted && !_isLoadingMajor) {
        // Silently keep existing logs on polling failure
      } else if (mounted) {
        final errText =
            'Failed to fetch major logs: $e\nEnsure the daemon is running.';
        setState(() {
          _rawMajorLogs = errText;
          _majorLines = [
            _LogLine(number: 1, text: errText, level: LogLevel.error),
          ];
          _isLoadingMajor = false;
        });
      }
    } finally {
      _isPolling = false;
    }
  }

  Future<void> _pollMinorLogs() async {
    if (_isPolling) return;
    _isPolling = true;
    try {
      final incoming = await _backend.getMinorLogs(subId: _subId);
      if (mounted &&
          _selectedCategory == LogCategory.minor &&
          incoming.isNotEmpty) {
        setState(() {
          for (final text in incoming) {
            for (final subLine in text.split('\n')) {
              if (subLine.trim().isEmpty) continue;
              _minorLines.add(
                _LogLine(
                  number: _nextMinorLineNumber++,
                  text: subLine,
                  level: _LogLine.detectLevel(subLine),
                ),
              );
            }
          }
          if (_minorLines.length > _maxLiveMinorLines) {
            _minorLines.removeRange(0, _minorLines.length - _maxLiveMinorLines);
          }
        });

        if (_autoScroll) {
          _scrollToBottom();
        }
      }
    } catch (_) {
      // Ignore transient poll errors on live stream
    } finally {
      _isPolling = false;
    }
  }

  List<_LogLine> get _activeLines =>
      _selectedCategory == LogCategory.major ? _majorLines : _minorLines;

  String get _activeRawText {
    if (_selectedCategory == LogCategory.major) {
      return _rawMajorLogs;
    }
    return _minorLines.map((l) => l.text).join('\n');
  }

  List<_LogLine> _getFilteredLines() {
    return _activeLines.where((line) {
      if (_selectedLevelFilter != LogLevel.all &&
          line.level != _selectedLevelFilter) {
        return false;
      }
      if (_searchQuery.isNotEmpty) {
        return line.text.toLowerCase().contains(_searchQuery.toLowerCase());
      }
      return true;
    }).toList();
  }

  List<TextSpan> _buildLineSpans(AppTheme colors, _LogLine line, int padWidth) {
    final spans = <TextSpan>[
      // Line number gutter
      TextSpan(
        text: '${line.number.toString().padLeft(padWidth)} | ',
        style: TextStyle(
          color: colors.tableSecondaryTextColor.withValues(alpha: 0.6),
          fontFamily: 'monospace',
          fontSize: 12,
        ),
      ),
    ];

    final text = line.text;
    final level = line.level;

    final Color badgeColor;
    final Color messageColor;
    switch (level) {
      case LogLevel.error:
        badgeColor = colors.accentRedColor;
        messageColor = colors.accentRedColor;
        break;
      case LogLevel.warn:
        badgeColor = colors.accentAmberColor;
        messageColor = colors.accentAmberColor;
        break;
      case LogLevel.info:
        badgeColor = colors.accentGreenColor;
        messageColor = colors.tablePrimaryTextColor;
        break;
      case LogLevel.debug:
        badgeColor = colors.accentBlueColor;
        messageColor = colors.tablePrimaryTextColor;
        break;
      case LogLevel.trace:
        badgeColor = colors.accentPurpleColor;
        messageColor = colors.tableSecondaryTextColor;
        break;
      case LogLevel.normal:
      case LogLevel.all:
        badgeColor = colors.tablePrimaryTextColor;
        messageColor = colors.tablePrimaryTextColor;
        break;
    }

    if (level == LogLevel.normal || level == LogLevel.all) {
      spans.add(
        TextSpan(
          text: text,
          style: TextStyle(
            color: messageColor,
            fontFamily: 'monospace',
            fontSize: 12,
          ),
        ),
      );
      return spans;
    }

    final regExp = RegExp(
      r'(\[?(?:ERROR|FATAL|PANIC|WARN(?:ING)?|INFO|DEBUG|TRACE)\]?:?)',
      caseSensitive: false,
    );
    final match = regExp.firstMatch(text);

    if (match != null) {
      final before = text.substring(0, match.start);
      final badge = text.substring(match.start, match.end);
      final after = text.substring(match.end);

      if (before.isNotEmpty) {
        spans.add(
          TextSpan(
            text: before,
            style: TextStyle(
              color: colors.tableSecondaryTextColor,
              fontFamily: 'monospace',
              fontSize: 12,
            ),
          ),
        );
      }

      spans.add(
        TextSpan(
          text: badge,
          style: TextStyle(
            color: badgeColor,
            fontWeight: FontWeight.bold,
            fontFamily: 'monospace',
            fontSize: 12,
          ),
        ),
      );

      if (after.isNotEmpty) {
        spans.add(
          TextSpan(
            text: after,
            style: TextStyle(
              color: messageColor,
              fontFamily: 'monospace',
              fontSize: 12,
            ),
          ),
        );
      }
    } else {
      spans.add(
        TextSpan(
          text: text,
          style: TextStyle(
            color: messageColor,
            fontFamily: 'monospace',
            fontSize: 12,
          ),
        ),
      );
    }

    return spans;
  }

  @override
  Widget build(BuildContext context) {
    final colors = context.appColors;
    final activeLines = _activeLines;
    final filteredLines = _getFilteredLines();
    final maxLineNumber = activeLines.isEmpty ? 1 : activeLines.last.number;
    final padWidth = math.max(2, maxLineNumber.toString().length);

    final errorCount = activeLines
        .where((l) => l.level == LogLevel.error)
        .length;
    final warnCount = activeLines.where((l) => l.level == LogLevel.warn).length;
    final infoCount = activeLines.where((l) => l.level == LogLevel.info).length;

    final isMinor = _selectedCategory == LogCategory.minor;

    return Scaffold(
      backgroundColor: colors.scaffoldBackgroundColor,
      appBar: AppBar(
        backgroundColor: colors.titleBarBackgroundColor,
        elevation: 0,
        titleSpacing: 0,
        leading: IconButton(
          icon: Icon(Icons.close_rounded, color: colors.titleBarIconColor),
          tooltip: 'Close Logs',
          onPressed: () => Navigator.of(context).pop(),
        ),
        title: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(
              isMinor ? Icons.sensors_rounded : Icons.terminal_rounded,
              color: isMinor ? colors.accentBlueColor : colors.accentGreenColor,
              size: 18,
            ),
            const SizedBox(width: 6),
            Text(
              'Daemon Logs',
              style: TextStyle(
                color: colors.titleBarTextColor,
                fontWeight: FontWeight.bold,
                fontSize: 15,
              ),
            ),
          ],
        ),

        actions: [
          if (isMinor && _minorLines.isNotEmpty)
            IconButton(
              tooltip: 'Clear Live Minor Logs',
              visualDensity: VisualDensity.compact,
              padding: const EdgeInsets.symmetric(horizontal: 4),
              icon: Icon(
                Icons.delete_sweep_rounded,
                size: 20,
                color: colors.titleBarIconColor,
              ),
              onPressed: () {
                setState(() {
                  _minorLines.clear();
                  _nextMinorLineNumber = 1;
                });
              },
            ),

          // Search Toggle
          IconButton(
            tooltip: _isSearchVisible ? 'Close Search' : 'Search Logs',
            visualDensity: VisualDensity.compact,
            padding: const EdgeInsets.symmetric(horizontal: 4),
            icon: Icon(
              _isSearchVisible
                  ? Icons.search_off_rounded
                  : Icons.search_rounded,
              size: 20,
              color: _isSearchVisible
                  ? colors.titleBarLogoColor
                  : colors.titleBarIconColor,
            ),
            onPressed: () {
              setState(() {
                _isSearchVisible = !_isSearchVisible;
                if (!_isSearchVisible) {
                  _searchController.clear();
                  _searchQuery = '';
                }
              });
            },
          ),

          // Auto-scroll toggle
          IconButton(
            tooltip: _autoScroll ? 'Auto-scroll on' : 'Auto-scroll off',
            visualDensity: VisualDensity.compact,
            padding: const EdgeInsets.symmetric(horizontal: 4),
            icon: Icon(
              _autoScroll
                  ? Icons.vertical_align_bottom_rounded
                  : Icons.pause_rounded,
              size: 20,
              color: _autoScroll
                  ? colors.accentGreenColor
                  : colors.tableSecondaryTextColor.withValues(alpha: 0.5),
            ),
            onPressed: () {
              setState(() {
                _autoScroll = !_autoScroll;
              });
            },
          ),

          // Copy All Logs
          IconButton(
            tooltip: 'Copy all logs',
            visualDensity: VisualDensity.compact,
            padding: const EdgeInsets.symmetric(horizontal: 6),
            icon: Icon(
              Icons.copy_rounded,
              size: 18,
              color: colors.titleBarIconColor,
            ),
            onPressed: () {
              Clipboard.setData(ClipboardData(text: _activeRawText));
              ScaffoldMessenger.of(context).showSnackBar(
                SnackBar(
                  content: Text(
                    'Logs copied to clipboard',
                    style: TextStyle(
                      color: colors.snackBarTextColor,
                      fontSize: 13,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                  backgroundColor: colors.snackBarBackgroundColor,
                  duration: const Duration(seconds: 2),
                  behavior: SnackBarBehavior.floating,
                ),
              );
            },
          ),
          const SizedBox(width: 4),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            // Log Type Selector Bar (Major Events vs Minor Events)
            Container(
              color: colors.titleBarBackgroundColor,
              padding: const EdgeInsets.fromLTRB(10, 4, 10, 6),
              child: Row(
                children: [
                  Expanded(
                    child: _buildCategoryTab(
                      colors: colors,
                      title: 'Major Events',
                      subtitle: 'Torrent added, found, completed, removed',
                      icon: Icons.event_note_rounded,
                      category: LogCategory.major,
                      activeColor: colors.accentGreenColor,
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _buildCategoryTab(
                      colors: colors,
                      title: 'Minor Events (Live)',
                      subtitle:
                          'Piece I/O, tracker announce, PEX, peer timeouts',
                      icon: Icons.sensors_rounded,
                      category: LogCategory.minor,
                      activeColor: colors.accentBlueColor,
                    ),
                  ),
                ],
              ),
            ),

            // Search Bar if open
            if (_isSearchVisible)
              Container(
                color: colors.titleBarBackgroundColor,
                padding: const EdgeInsets.fromLTRB(12, 0, 12, 8),
                child: SizedBox(
                  height: 36,
                  child: TextField(
                    controller: _searchController,
                    autofocus: true,
                    style: TextStyle(
                      color: colors.searchBarTextColor,
                      fontSize: 13,
                    ),
                    decoration: InputDecoration(
                      hintText: 'Filter log output...',
                      hintStyle: TextStyle(
                        color: colors.searchBarHintColor,
                        fontSize: 13,
                      ),
                      contentPadding: const EdgeInsets.symmetric(
                        horizontal: 10,
                        vertical: 0,
                      ),
                      isDense: true,
                      prefixIcon: Icon(
                        Icons.search,
                        size: 16,
                        color: colors.searchBarIconColor,
                      ),
                      suffixIcon: _searchQuery.isNotEmpty
                          ? IconButton(
                              icon: Icon(
                                Icons.clear,
                                size: 16,
                                color: colors.searchBarIconColor,
                              ),
                              onPressed: () {
                                _searchController.clear();
                                setState(() => _searchQuery = '');
                              },
                            )
                          : null,
                      filled: true,
                      fillColor: colors.searchBarBackgroundColor,
                      border: OutlineInputBorder(
                        borderRadius: BorderRadius.circular(6),
                        borderSide: BorderSide(
                          color: colors.searchBarBorderColor,
                        ),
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
                    onChanged: (val) {
                      setState(() => _searchQuery = val);
                    },
                  ),
                ),
              ),

            // Level Filter Chips Row
            Container(
              height: 38,
              color: colors.titleBarBackgroundColor,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
              child: ListView(
                scrollDirection: Axis.horizontal,
                children: [
                  _buildFilterChip(
                    colors,
                    'All (${activeLines.length})',
                    LogLevel.all,
                    colors.accentBlueColor,
                  ),
                  const SizedBox(width: 6),
                  _buildFilterChip(
                    colors,
                    'Error ($errorCount)',
                    LogLevel.error,
                    colors.accentRedColor,
                  ),
                  const SizedBox(width: 6),
                  _buildFilterChip(
                    colors,
                    'Warn ($warnCount)',
                    LogLevel.warn,
                    colors.accentAmberColor,
                  ),
                  const SizedBox(width: 6),
                  _buildFilterChip(
                    colors,
                    'Info ($infoCount)',
                    LogLevel.info,
                    colors.accentGreenColor,
                  ),
                ],
              ),
            ),
            Divider(color: colors.dividerColor, height: 1),

            // Main Log Terminal
            Expanded(
              child: (_selectedCategory == LogCategory.major && _isLoadingMajor)
                  ? Center(
                      child: SizedBox(
                        width: 28,
                        height: 28,
                        child: CircularProgressIndicator(
                          strokeWidth: 2,
                          color: colors.accentGreenColor,
                        ),
                      ),
                    )
                  : filteredLines.isEmpty
                  ? Center(
                      child: Padding(
                        padding: const EdgeInsets.all(24),
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Icon(
                              isMinor
                                  ? Icons.sensors_rounded
                                  : Icons.event_note_rounded,
                              size: 32,
                              color: colors.tableSecondaryTextColor,
                            ),
                            const SizedBox(height: 10),
                            Text(
                              _searchQuery.isNotEmpty ||
                                      _selectedLevelFilter != LogLevel.all
                                  ? 'No logs match current filter.'
                                  : isMinor
                                  ? 'Listening for live minor events...\n(Events are broadcast live while watching and are never saved to disk or memory.)'
                                  : 'No major logs recorded yet.',
                              textAlign: TextAlign.center,
                              style: TextStyle(
                                color: colors.tableSecondaryTextColor,
                                fontSize: 13,
                                height: 1.5,
                              ),
                            ),
                          ],
                        ),
                      ),
                    )
                  : Scrollbar(
                      controller: _verticalController,
                      thumbVisibility: true,
                      child: ListView.builder(
                        controller: _verticalController,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 12,
                          vertical: 8,
                        ),
                        itemCount: filteredLines.length,
                        itemBuilder: (context, index) {
                          final line = filteredLines[index];
                          return Padding(
                            padding: const EdgeInsets.symmetric(vertical: 1),
                            child: SelectableText.rich(
                              TextSpan(
                                children: _buildLineSpans(
                                  colors,
                                  line,
                                  padWidth,
                                ),
                              ),
                              style: const TextStyle(height: 1.35),
                            ),
                          );
                        },
                      ),
                    ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildCategoryTab({
    required AppTheme colors,
    required String title,
    required String subtitle,
    required IconData icon,
    required LogCategory category,
    required Color activeColor,
  }) {
    final isSelected = _selectedCategory == category;
    return InkWell(
      borderRadius: BorderRadius.circular(8),
      onTap: () => _switchCategory(category),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
        decoration: BoxDecoration(
          color: isSelected
              ? activeColor.withValues(alpha: 0.14)
              : colors.dataCardBackgroundColor,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(
            color: isSelected ? activeColor : colors.dataCardBorderColor,
            width: isSelected ? 1.2 : 0.8,
          ),
        ),
        child: Row(
          children: [
            Icon(
              icon,
              size: 16,
              color: isSelected ? activeColor : colors.tableSecondaryTextColor,
            ),
            const SizedBox(width: 8),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      color: isSelected
                          ? colors.tablePrimaryTextColor
                          : colors.tableSecondaryTextColor,
                      fontSize: 12,
                      fontWeight: isSelected
                          ? FontWeight.bold
                          : FontWeight.w500,
                    ),
                  ),
                  Text(
                    subtitle,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      color: colors.tableSecondaryTextColor,
                      fontSize: 10,
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildFilterChip(
    AppTheme colors,
    String label,
    LogLevel level,
    Color activeColor,
  ) {
    final isSelected = _selectedLevelFilter == level;
    return InkWell(
      borderRadius: BorderRadius.circular(14),
      onTap: () {
        setState(() {
          _selectedLevelFilter = level;
        });
      },
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 3),
        decoration: BoxDecoration(
          color: isSelected
              ? activeColor.withValues(alpha: 0.2)
              : colors.dataCardBackgroundColor,
          borderRadius: BorderRadius.circular(14),
          border: Border.all(
            color: isSelected ? activeColor : colors.dataCardBorderColor,
            width: isSelected ? 1.2 : 0.8,
          ),
        ),
        child: Text(
          label,
          style: TextStyle(
            color: isSelected ? activeColor : colors.tableSecondaryTextColor,
            fontSize: 11,
            fontWeight: isSelected ? FontWeight.bold : FontWeight.w500,
          ),
        ),
      ),
    );
  }
}
