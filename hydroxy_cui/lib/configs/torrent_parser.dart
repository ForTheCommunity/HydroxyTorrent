import 'dart:convert';
import 'dart:typed_data';

/// Lightweight metadata extracted client-side from a `.torrent` file's `info`
/// dictionary so the Add Torrent dialog can display a qBittorrent-style file
/// selection tree immediately without a backend round-trip.
class ParsedTorrentFileEntry {
  final int id;
  final String name;
  final String path;
  final int size;

  const ParsedTorrentFileEntry({
    required this.id,
    required this.name,
    required this.path,
    required this.size,
  });
}

class ParsedTorrentPreview {
  final String name;
  final List<ParsedTorrentFileEntry> files;
  final int totalFileCount;

  const ParsedTorrentPreview({
    required this.name,
    required this.files,
    required this.totalFileCount,
  });

  int get totalSize => files.fold<int>(0, (sum, f) => sum + f.size);
}

/// Parses `.torrent` Bencode bytes and extracts the torrent name and file list
/// in exact `info.files` order (matching `TorrentState.file_priority` indices).
/// Returns `null` if the bytes are not a valid `.torrent` file.
ParsedTorrentPreview? parseTorrentPreview(Uint8List bytes) {
  if (bytes.isEmpty) return null;
  try {
    final decoder = _BencodeDecoder(bytes);
    final root = decoder.decode();
    if (root is! Map<String, dynamic>) return null;

    final info = root['info'];
    if (info is! Map<String, dynamic>) return null;

    final rawName = info['name.utf-8'] ?? info['name'];
    final torrentName = _bytesToString(rawName) ?? 'Torrent';

    final rawFiles = info['files'];
    if (rawFiles is List) {
      final entries = <ParsedTorrentFileEntry>[];
      for (int i = 0; i < rawFiles.length; i++) {
        final item = rawFiles[i];
        if (item is! Map<String, dynamic>) continue;
        final length = item['length'];
        final size = length is int ? length : 0;
        final rawPathList = item['path.utf-8'] ?? item['path'];
        final segments = <String>[];
        if (rawPathList is List) {
          for (final seg in rawPathList) {
            final s = _bytesToString(seg);
            if (s != null && s.isNotEmpty) {
              segments.add(s);
            }
          }
        }
        // Skip BEP 0047 padding files (`attr` contains 'p' or `.pad/` / `_____padding_file_`)
        final rawAttr = _bytesToString(item['attr']);
        final isPadding =
            (rawAttr != null && rawAttr.contains('p')) ||
            (segments.isNotEmpty && segments.first == '.pad') ||
            (segments.isNotEmpty &&
                segments.last.startsWith('_____padding_file_'));
        if (isPadding) continue;

        final fileName = segments.isNotEmpty ? segments.last : 'file_$i';
        final fullPath = segments.isNotEmpty
            ? '$torrentName/${segments.join('/')}'
            : '$torrentName/$fileName';
        entries.add(
          ParsedTorrentFileEntry(
            id: i,
            name: fileName,
            path: fullPath,
            size: size,
          ),
        );
      }
      if (entries.isEmpty) return null;
      return ParsedTorrentPreview(
        name: torrentName,
        files: entries,
        totalFileCount: rawFiles.length,
      );
    }

    // Single-file torrent
    final length = info['length'];
    final size = length is int ? length : 0;
    return ParsedTorrentPreview(
      name: torrentName,
      files: [
        ParsedTorrentFileEntry(
          id: 0,
          name: torrentName,
          path: torrentName,
          size: size,
        ),
      ],
      totalFileCount: 1,
    );
  } catch (_) {
    return null;
  }
}

String? _bytesToString(dynamic value) {
  if (value is Uint8List) {
    return utf8.decode(value, allowMalformed: true);
  }
  if (value is String) return value;
  return null;
}

class _BencodeDecoder {
  final Uint8List _data;
  int _pos = 0;

  _BencodeDecoder(this._data);

  dynamic decode() {
    if (_pos >= _data.length) {
      throw const FormatException('Unexpected end of bencode data');
    }
    final byte = _data[_pos];
    if (byte == 0x69) {
      // 'i' -> integer
      return _decodeInt();
    } else if (byte == 0x6C) {
      // 'l' -> list
      return _decodeList();
    } else if (byte == 0x64) {
      // 'd' -> dict
      return _decodeDict();
    } else if (byte >= 0x30 && byte <= 0x39) {
      // '0'-'9' -> byte string
      return _decodeBytes();
    }
    throw FormatException('Invalid bencode token 0x${byte.toRadixString(16)}');
  }

  int _decodeInt() {
    _pos++; // skip 'i'
    final start = _pos;
    while (_pos < _data.length && _data[_pos] != 0x65) {
      // 'e'
      _pos++;
    }
    if (_pos >= _data.length) {
      throw const FormatException('Unterminated bencode integer');
    }
    final numStr = ascii.decode(_data.sublist(start, _pos));
    _pos++; // skip 'e'
    return int.parse(numStr);
  }

  Uint8List _decodeBytes() {
    final start = _pos;
    while (_pos < _data.length && _data[_pos] != 0x3A) {
      // ':'
      _pos++;
    }
    if (_pos >= _data.length) {
      throw const FormatException('Unterminated bencode string length');
    }
    final len = int.parse(ascii.decode(_data.sublist(start, _pos)));
    _pos++; // skip ':'
    if (len < 0 || _pos + len > _data.length) {
      throw const FormatException('Bencode byte string out of bounds');
    }
    final slice = Uint8List.sublistView(_data, _pos, _pos + len);
    _pos += len;
    return slice;
  }

  List<dynamic> _decodeList() {
    _pos++; // skip 'l'
    final result = <dynamic>[];
    while (_pos < _data.length && _data[_pos] != 0x65) {
      result.add(decode());
    }
    if (_pos >= _data.length) {
      throw const FormatException('Unterminated bencode list');
    }
    _pos++; // skip 'e'
    return result;
  }

  Map<String, dynamic> _decodeDict() {
    _pos++; // skip 'd'
    final result = <String, dynamic>{};
    while (_pos < _data.length && _data[_pos] != 0x65) {
      final keyBytes = _decodeBytes();
      final key = utf8.decode(keyBytes, allowMalformed: true);
      // Skip large binary blobs like `pieces` without copying
      if (key == 'pieces') {
        _skipValue();
      } else {
        result[key] = decode();
      }
    }
    if (_pos >= _data.length) {
      throw const FormatException('Unterminated bencode dict');
    }
    _pos++; // skip 'e'
    return result;
  }

  void _skipValue() {
    if (_pos >= _data.length) {
      throw const FormatException('Unexpected end of bencode data');
    }
    final byte = _data[_pos];
    if (byte == 0x69) {
      _decodeInt();
    } else if (byte == 0x6C) {
      _pos++;
      while (_pos < _data.length && _data[_pos] != 0x65) {
        _skipValue();
      }
      _pos++;
    } else if (byte == 0x64) {
      _pos++;
      while (_pos < _data.length && _data[_pos] != 0x65) {
        _decodeBytes();
        _skipValue();
      }
      _pos++;
    } else if (byte >= 0x30 && byte <= 0x39) {
      final start = _pos;
      while (_pos < _data.length && _data[_pos] != 0x3A) {
        _pos++;
      }
      final len = int.parse(ascii.decode(_data.sublist(start, _pos)));
      _pos += 1 + len;
    } else {
      throw FormatException('Invalid bencode token 0x${byte.toRadixString(16)}');
    }
  }
}
