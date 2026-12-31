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
  final String? shortTime;
  final String message;

  _LogLine({
    required this.number,
    required this.text,
    required this.level,
    required this.shortTime,
    required this.message,
  });

  static final RegExp _isoTimestampRegex = RegExp(
    r'^(\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?)\s*',
  );

  static final RegExp _leadingLevelRegex = RegExp(
    r'^\[?(?:ERROR|FATAL|PANIC|WARN(?:ING)?|INFO|DEBUG|TRACE)\]?:?\s*',
    caseSensitive: false,
  );

  factory _LogLine.parse(int number, String raw) {
    final level = detectLevel(raw);
    String rest = raw.trimLeft();
    String? shortTime;

    final tsMatch = _isoTimestampRegex.firstMatch(rest);
    if (tsMatch != null) {
      final rawTs = tsMatch.group(1)!;
      final dt = DateTime.tryParse(rawTs)?.toLocal();
      if (dt != null) {
        final hh = dt.hour.toString().padLeft(2, '0');
        final mm = dt.minute.toString().padLeft(2, '0');
        final ss = dt.second.toString().padLeft(2, '0');
        shortTime = '$hh:$mm:$ss';
      } else if (rawTs.length >= 19) {
        shortTime = rawTs.substring(11, 19);
      }
      rest = rest.substring(tsMatch.end).trimLeft();
    }

    final lvlMatch = _leadingLevelRegex.firstMatch(rest);
    if (lvlMatch != null) {
      rest = rest.substring(lvlMatch.end).trimLeft();
    }

    return _LogLine(
      number: number,
      text: raw,
      level: level,
      shortTime: shortTime,
      message: rest.isEmpty ? raw : rest,
    );
  }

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

  String get levelLabel {
    switch (level) {
      case LogLevel.error:
        return 'ERROR';
      case LogLevel.warn:
        return 'WARN';
      case LogLevel.info:
        return 'INFO';
      case LogLevel.debug:
        return 'DEBUG';
      case LogLevel.trace:
        return 'TRACE';
      case LogLevel.normal:
      case LogLevel.all:
        return 'LOG';
    }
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
  final TextEditingController _searchController = TextEditingController();

  late final HydroxyBackend _backend;
  late final String _subId;
  Timer? _timer;
  bool _isPolling = false;

  LogCategory _selectedCategory = LogCategory.major;
  final Set<int> _expandedCardNumbers = <int>{};

  // Major (Disk-backed) logs state
  String _rawMajorLogs = '';
  List<_LogLine> _majorLines = [];
  bool _isLoadingMajor = true;

  // Minor (Live Broadcast only, ephemeral) logs state
  final List<_LogLine> _minorLines = [];
  int _nextMinorLineNumber = 1;

  bool _autoScroll = true;
  bool _showJumpToBottom = false;
  bool _showMinorNotice = true;
  bool _isSearchVisible = false;
  String _searchQuery = '';
  LogLevel _selectedLevelFilter = LogLevel.all;

  @override
  void initState() {
    super.initState();
    _backend = context.read<HydroxyBackend>();
    _subId =
        'rc_${DateTime.now().microsecondsSinceEpoch}_${math.Random().nextInt(999999)}';
    _verticalController.addListener(_handleScroll);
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
    _verticalController.removeListener(_handleScroll);
    _verticalController.dispose();
    _searchController.dispose();
    super.dispose();
  }

  void _handleScroll() {
    if (!_verticalController.hasClients) return;
    final pos = _verticalController.position;
    final atBottom = pos.pixels >= (pos.maxScrollExtent - 36);
    if (!atBottom && _autoScroll) {
      setState(() {
        _autoScroll = false;
        _showJumpToBottom = true;
      });
    } else if (atBottom && _showJumpToBottom) {
      setState(() {
        _showJumpToBottom = false;
        _autoScroll = true;
      });
    }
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
      _expandedCardNumbers.clear();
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

  void _scrollToBottom({bool animate = false}) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!_verticalController.hasClients) return;
      final target = _verticalController.position.maxScrollExtent;
      if (animate) {
        _verticalController.animateTo(
          target,
          duration: const Duration(milliseconds: 220),
          curve: Curves.easeOut,
        );
      } else {
        _verticalController.jumpTo(target);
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
          if (line.trim().isEmpty) continue;
          parsed.add(_LogLine.parse(i + 1, line));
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
        final backend = context.read<HydroxyBackend>();
        final errText = 'Failed to fetch major logs: ${backend.formatError(e)}';
        setState(() {
          _rawMajorLogs = errText;
          _majorLines = [_LogLine.parse(1, errText)];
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
              _minorLines.add(_LogLine.parse(_nextMinorLineNumber++, subLine));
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

  Color _levelColor(AppTheme colors, LogLevel level) {
    switch (level) {
      case LogLevel.error:
        return colors.accentRedColor;
      case LogLevel.warn:
        return colors.accentAmberColor;
      case LogLevel.info:
        return colors.accentGreenColor;
      case LogLevel.debug:
        return colors.accentBlueColor;
      case LogLevel.trace:
        return colors.accentPurpleColor;
      case LogLevel.normal:
      case LogLevel.all:
        return colors.tableSecondaryTextColor;
    }
  }

  void _copyText(AppTheme colors, String text, String message) {
    Clipboard.setData(ClipboardData(text: text));
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(
          message,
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
  }

  List<TextSpan> _buildLineSpans(AppTheme colors, _LogLine line, int padWidth) {
    final spans = <TextSpan>[
      TextSpan(
        text: '${line.number.toString().padLeft(padWidth)} | ',
        style: TextStyle(
          color: colors.tableSecondaryTextColor.withValues(alpha: 0.6),
          fontFamily: 'monospace',
          fontSize: 12,
        ),
      ),
    ];

    final badgeColor = _levelColor(colors, line.level);
    final Color messageColor;
    switch (line.level) {
      case LogLevel.error:
        messageColor = colors.accentRedColor;
        break;
      case LogLevel.warn:
        messageColor = colors.accentAmberColor;
        break;
      case LogLevel.trace:
        messageColor = colors.tableSecondaryTextColor;
        break;
      case LogLevel.info:
      case LogLevel.debug:
      case LogLevel.normal:
      case LogLevel.all:
        messageColor = colors.tablePrimaryTextColor;
        break;
    }

    final text = line.text;
    if (line.level == LogLevel.normal || line.level == LogLevel.all) {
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
    final isCompact = MediaQuery.of(context).size.width < 650;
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
              isCompact
                  ? 'Logs'
                  : '${context.read<HydroxyBackend>().processMemoryLabel} Logs',
              style: TextStyle(
                color: colors.titleBarTextColor,
                fontWeight: FontWeight.bold,
                fontSize: 15,
              ),
            ),
          ],
        ),
        actions: [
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

          if (!isCompact) ...[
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
                  _showJumpToBottom = !_autoScroll;
                });
                if (_autoScroll) _scrollToBottom(animate: true);
              },
            ),
            IconButton(
              tooltip: 'Copy all logs',
              visualDensity: VisualDensity.compact,
              padding: const EdgeInsets.symmetric(horizontal: 6),
              icon: Icon(
                Icons.copy_rounded,
                size: 18,
                color: colors.titleBarIconColor,
              ),
              onPressed: () =>
                  _copyText(colors, _activeRawText, 'Logs copied to clipboard'),
            ),
          ] else ...[
            // Mobile overflow menu keeps AppBar clean
            PopupMenuButton<String>(
              tooltip: 'More options',
              color: colors.popupMenuBackgroundColor,
              icon: Icon(
                Icons.more_vert_rounded,
                size: 20,
                color: colors.titleBarIconColor,
              ),
              onSelected: (value) {
                switch (value) {
                  case 'copy_all':
                    _copyText(
                      colors,
                      _activeRawText,
                      'Logs copied to clipboard',
                    );
                    break;
                  case 'clear_minor':
                    setState(() {
                      _minorLines.clear();
                      _nextMinorLineNumber = 1;
                    });
                    break;
                  case 'toggle_autoscroll':
                    setState(() {
                      _autoScroll = !_autoScroll;
                      _showJumpToBottom = !_autoScroll;
                    });
                    if (_autoScroll) _scrollToBottom(animate: true);
                    break;
                }
              },
              itemBuilder: (_) => [
                PopupMenuItem<String>(
                  value: 'copy_all',
                  child: Row(
                    children: [
                      Icon(
                        Icons.copy_rounded,
                        size: 16,
                        color: colors.popupMenuTextColor,
                      ),
                      const SizedBox(width: 10),
                      Text(
                        'Copy all logs',
                        style: TextStyle(
                          color: colors.popupMenuTextColor,
                          fontSize: 13,
                        ),
                      ),
                    ],
                  ),
                ),
                PopupMenuItem<String>(
                  value: 'toggle_autoscroll',
                  child: Row(
                    children: [
                      Icon(
                        _autoScroll
                            ? Icons.pause_rounded
                            : Icons.vertical_align_bottom_rounded,
                        size: 16,
                        color: colors.popupMenuTextColor,
                      ),
                      const SizedBox(width: 10),
                      Text(
                        _autoScroll ? 'Pause auto-scroll' : 'Resume auto-scroll',
                        style: TextStyle(
                          color: colors.popupMenuTextColor,
                          fontSize: 13,
                        ),
                      ),
                    ],
                  ),
                ),
                if (isMinor && _minorLines.isNotEmpty)
                  PopupMenuItem<String>(
                    value: 'clear_minor',
                    child: Row(
                      children: [
                        Icon(
                          Icons.delete_sweep_rounded,
                          size: 16,
                          color: colors.accentRedColor,
                        ),
                        const SizedBox(width: 10),
                        Text(
                          'Clear live logs',
                          style: TextStyle(
                            color: colors.accentRedColor,
                            fontSize: 13,
                          ),
                        ),
                      ],
                    ),
                  ),
              ],
            ),
          ],
          const SizedBox(width: 4),
        ],
      ),
      body: SafeArea(
        child: Stack(
          children: [
            Column(
              children: [
                // Category Selector (Compact pill on mobile, full cards on desktop)
                if (isCompact)
                  _buildCompactHeaderControls(colors)
                else
                  _buildDesktopCategoryBar(colors),

                // Search Bar if open
                if (_isSearchVisible) _buildSearchBar(colors),

                // Level Filter Chips Row
                Container(
                  height: 36,
                  color: colors.titleBarBackgroundColor,
                  padding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 4,
                  ),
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

                if (isMinor && _showMinorNotice)
                  Container(
                    width: double.infinity,
                    color: colors.accentBlueColor.withValues(alpha: 0.1),
                    padding: const EdgeInsets.fromLTRB(12, 7, 8, 7),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Padding(
                          padding: const EdgeInsets.only(top: 1),
                          child: Icon(
                            Icons.info_outline_rounded,
                            size: 15,
                            color: colors.accentBlueColor,
                          ),
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Text(
                            'Errors and warnings in Minor (Live) logs are completely normal (e.g. peer disconnects or timeouts). Only errors in Major logs need attention.',
                            style: TextStyle(
                              color: colors.tablePrimaryTextColor,
                              fontSize: 11.5,
                              height: 1.35,
                            ),
                          ),
                        ),
                        const SizedBox(width: 4),
                        InkWell(
                          borderRadius: BorderRadius.circular(12),
                          onTap: () => setState(() => _showMinorNotice = false),
                          child: Padding(
                            padding: const EdgeInsets.all(2),
                            child: Icon(
                              Icons.close_rounded,
                              size: 15,
                              color: colors.tableSecondaryTextColor,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),

                // Main Log Content
                Expanded(
                  child:
                      (_selectedCategory == LogCategory.major &&
                          _isLoadingMajor)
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
                      ? _buildEmptyState(colors, isMinor)
                      : _buildLogBody(
                          colors,
                          filteredLines,
                          padWidth,
                          isCompact,
                        ),
                ),
              ],
            ),

            // Floating "Jump to bottom" pill FAB when scrolled up
            if (_showJumpToBottom && filteredLines.isNotEmpty)
              Positioned(
                right: 14,
                bottom: 14,
                child: Material(
                  color: colors.popupMenuBackgroundColor,
                  elevation: 4,
                  borderRadius: BorderRadius.circular(20),
                  child: InkWell(
                    borderRadius: BorderRadius.circular(20),
                    onTap: () {
                      setState(() {
                        _autoScroll = true;
                        _showJumpToBottom = false;
                      });
                      _scrollToBottom(animate: true);
                    },
                    child: Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 12,
                        vertical: 8,
                      ),
                      decoration: BoxDecoration(
                        borderRadius: BorderRadius.circular(20),
                        border: Border.all(
                          color: colors.accentGreenColor.withValues(alpha: 0.7),
                          width: 1,
                        ),
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Icon(
                            Icons.arrow_downward_rounded,
                            size: 15,
                            color: colors.accentGreenColor,
                          ),
                          const SizedBox(width: 5),
                          Text(
                            'Latest',
                            style: TextStyle(
                              color: colors.tablePrimaryTextColor,
                              fontSize: 12,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }

  Widget _buildCompactHeaderControls(AppTheme colors) {
    return Container(
      color: colors.titleBarBackgroundColor,
      padding: const EdgeInsets.fromLTRB(10, 4, 10, 6),
      child: Container(
        height: 34,
        padding: const EdgeInsets.all(2),
        decoration: BoxDecoration(
          color: colors.scaffoldBackgroundColor,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: colors.dataCardBorderColor, width: 0.8),
        ),
        child: Row(
          children: [
            _buildSegmentPill(
              colors: colors,
              label: 'Major',
              icon: Icons.event_note_rounded,
              isSelected: _selectedCategory == LogCategory.major,
              activeColor: colors.accentGreenColor,
              onTap: () => _switchCategory(LogCategory.major),
            ),
            _buildSegmentPill(
              colors: colors,
              label: 'Minor (Live)',
              icon: Icons.sensors_rounded,
              isSelected: _selectedCategory == LogCategory.minor,
              activeColor: colors.accentBlueColor,
              onTap: () => _switchCategory(LogCategory.minor),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildSegmentPill({
    required AppTheme colors,
    required String label,
    required IconData icon,
    required bool isSelected,
    required Color activeColor,
    required VoidCallback onTap,
  }) {
    return Expanded(
      child: InkWell(
        borderRadius: BorderRadius.circular(6),
        onTap: onTap,
        child: Container(
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: isSelected
                ? activeColor.withValues(alpha: 0.16)
                : Colors.transparent,
            borderRadius: BorderRadius.circular(6),
            border: isSelected
                ? Border.all(
                    color: activeColor.withValues(alpha: 0.6),
                    width: 0.8,
                  )
                : null,
          ),
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              Icon(
                icon,
                size: 14,
                color: isSelected
                    ? activeColor
                    : colors.tableSecondaryTextColor,
              ),
              const SizedBox(width: 5),
              Text(
                label,
                style: TextStyle(
                  color: isSelected
                      ? colors.tablePrimaryTextColor
                      : colors.tableSecondaryTextColor,
                  fontSize: 12,
                  fontWeight: isSelected ? FontWeight.w600 : FontWeight.normal,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildDesktopCategoryBar(AppTheme colors) {
    return Container(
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
              subtitle: 'Piece I/O, tracker announce, PEX, peer timeouts',
              icon: Icons.sensors_rounded,
              category: LogCategory.minor,
              activeColor: colors.accentBlueColor,
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildSearchBar(AppTheme colors) {
    return Container(
      color: colors.titleBarBackgroundColor,
      padding: const EdgeInsets.fromLTRB(12, 0, 12, 8),
      child: SizedBox(
        height: 36,
        child: TextField(
          controller: _searchController,
          autofocus: true,
          style: TextStyle(color: colors.searchBarTextColor, fontSize: 13),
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
              borderSide: BorderSide(color: colors.searchBarBorderColor),
            ),
            enabledBorder: OutlineInputBorder(
              borderRadius: BorderRadius.circular(6),
              borderSide: BorderSide(color: colors.searchBarBorderColor),
            ),
            focusedBorder: OutlineInputBorder(
              borderRadius: BorderRadius.circular(6),
              borderSide: BorderSide(color: colors.searchBarActiveBorderColor),
            ),
          ),
          onChanged: (val) => setState(() => _searchQuery = val),
        ),
      ),
    );
  }

  Widget _buildEmptyState(AppTheme colors, bool isMinor) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(
              isMinor ? Icons.sensors_rounded : Icons.event_note_rounded,
              size: 32,
              color: colors.tableSecondaryTextColor,
            ),
            const SizedBox(height: 10),
            Text(
              _searchQuery.isNotEmpty || _selectedLevelFilter != LogLevel.all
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
    );
  }

  Widget _buildLogBody(
    AppTheme colors,
    List<_LogLine> filteredLines,
    int padWidth,
    bool isCompact,
  ) {
    if (isCompact) {
      return _buildEventCardsList(colors, filteredLines);
    }
    return _buildTerminalList(colors, filteredLines, padWidth);
  }

  // Option 1: Structured Event Cards (Timeline / Feed style)
  Widget _buildEventCardsList(AppTheme colors, List<_LogLine> lines) {
    return Scrollbar(
      controller: _verticalController,
      thumbVisibility: true,
      child: ListView.separated(
        controller: _verticalController,
        padding: const EdgeInsets.fromLTRB(10, 10, 10, 64),
        itemCount: lines.length,
        separatorBuilder: (_, _) => const SizedBox(height: 8),
        itemBuilder: (context, index) {
          final line = lines[index];
          final accent = _levelColor(colors, line.level);
          final isExpanded = _expandedCardNumbers.contains(line.number);

          return Material(
            color: colors.dataCardBackgroundColor,
            borderRadius: BorderRadius.circular(8),
            clipBehavior: Clip.antiAlias,
            child: InkWell(
              onTap: () {
                setState(() {
                  if (isExpanded) {
                    _expandedCardNumbers.remove(line.number);
                  } else {
                    _expandedCardNumbers.add(line.number);
                  }
                });
              },
              child: Container(
                decoration: BoxDecoration(
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(
                    color: colors.dataCardBorderColor,
                    width: 0.8,
                  ),
                ),
                child: IntrinsicHeight(
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Container(width: 3, color: accent),
                      Expanded(
                        child: Padding(
                          padding: const EdgeInsets.fromLTRB(10, 8, 10, 8),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Row(
                                children: [
                                  Container(
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 6,
                                      vertical: 1.5,
                                    ),
                                    decoration: BoxDecoration(
                                      color: accent.withValues(alpha: 0.15),
                                      borderRadius: BorderRadius.circular(4),
                                    ),
                                    child: Text(
                                      line.levelLabel,
                                      style: TextStyle(
                                        color: accent,
                                        fontSize: 10,
                                        fontWeight: FontWeight.bold,
                                        letterSpacing: 0.3,
                                      ),
                                    ),
                                  ),
                                  if (line.shortTime != null) ...[
                                    const SizedBox(width: 8),
                                    Text(
                                      line.shortTime!,
                                      style: TextStyle(
                                        color: colors.tableSecondaryTextColor,
                                        fontSize: 11,
                                        fontFamily: 'monospace',
                                      ),
                                    ),
                                  ],
                                  const Spacer(),
                                  if (isExpanded)
                                    InkWell(
                                      borderRadius: BorderRadius.circular(4),
                                      onTap: () => _copyText(
                                        colors,
                                        line.text,
                                        'Log entry copied',
                                      ),
                                      child: Padding(
                                        padding: const EdgeInsets.all(2),
                                        child: Icon(
                                          Icons.copy_rounded,
                                          size: 14,
                                          color: colors.tableSecondaryTextColor,
                                        ),
                                      ),
                                    ),
                                ],
                              ),
                              const SizedBox(height: 5),
                              Text(
                                isExpanded ? line.text : line.message,
                                maxLines: isExpanded ? null : 3,
                                overflow: isExpanded
                                    ? TextOverflow.visible
                                    : TextOverflow.ellipsis,
                                style: TextStyle(
                                  color: line.level == LogLevel.error
                                      ? colors.accentRedColor
                                      : line.level == LogLevel.warn
                                      ? colors.accentAmberColor
                                      : colors.tablePrimaryTextColor,
                                  fontSize: 12.5,
                                  fontFamily: isExpanded ? 'monospace' : null,
                                  height: 1.38,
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
            ),
          );
        },
      ),
    );
  }

  // Desktop Monospace Terminal
  Widget _buildTerminalList(
    AppTheme colors,
    List<_LogLine> lines,
    int padWidth,
  ) {
    return Scrollbar(
      controller: _verticalController,
      thumbVisibility: true,
      child: ListView.builder(
        controller: _verticalController,
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 64),
        itemCount: lines.length,
        itemBuilder: (context, index) {
          final line = lines[index];
          return Padding(
            padding: const EdgeInsets.symmetric(vertical: 1.5),
            child: SelectableText.rich(
              TextSpan(children: _buildLineSpans(colors, line, padWidth)),
              style: const TextStyle(height: 1.35),
            ),
          );
        },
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
            width: 0.8,
          ),
        ),
        child: Center(
          child: Text(
            label,
            style: TextStyle(
              color: isSelected
                  ? activeColor
                  : colors.tableSecondaryTextColor,
              fontSize: 11,
              fontWeight: isSelected ? FontWeight.bold : FontWeight.normal,
            ),
          ),
        ),
      ),
    );
  }
}
