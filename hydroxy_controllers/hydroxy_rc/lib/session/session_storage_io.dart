import 'dart:convert';
import 'dart:io';

import 'session_models.dart';

class SessionStorage {
  static const String appName = 'hydroxy_rc';
  static const String packagePrefix = 'io.gitlab.ForTheCommunity';
  static const String packageName = '$packagePrefix.$appName';

  static Directory getApplicationSupportDirectory() {
    if (Platform.isLinux) {
      final xdgData = Platform.environment['XDG_DATA_HOME'];
      if (xdgData != null && xdgData.trim().isNotEmpty) {
        return Directory('$xdgData/$packageName');
      }
      final home = Platform.environment['HOME'] ?? '.';
      return Directory('$home/.local/share/$packageName');
    } else if (Platform.isMacOS) {
      final home = Platform.environment['HOME'] ?? '.';
      return Directory('$home/Library/Application Support/$packageName');
    } else if (Platform.isWindows) {
      final appData = Platform.environment['APPDATA'] ??
          Platform.environment['LOCALAPPDATA'] ??
          '.';
      return Directory('$appData\\$packageName');
    } else if (Platform.isAndroid) {
      final candidate = Directory('/data/user/0/$packageName/files');
      if (candidate.existsSync()) {
        return candidate;
      }
      final legacy = Directory('/data/data/$packageName/files');
      if (legacy.existsSync()) {
        return legacy;
      }
      return candidate;
    } else if (Platform.isIOS) {
      final home = Platform.environment['HOME'] ?? '.';
      return Directory('$home/Library/Application Support/$packageName');
    }
    return Directory('./.$packageName');
  }

  static File get _accountsFile {
    final dir = getApplicationSupportDirectory();
    if (!dir.existsSync()) {
      try {
        dir.createSync(recursive: true);
      } catch (_) {}
    }
    return File('${dir.path}/accounts.json');
  }

  static Future<SavedAccountsStore> loadAccounts() async {
    try {
      final file = _accountsFile;
      if (!await file.exists()) return const SavedAccountsStore();
      final content = await file.readAsString();
      if (content.trim().isEmpty) return const SavedAccountsStore();
      final map = jsonDecode(content) as Map<String, dynamic>;
      return SavedAccountsStore.fromJson(map);
    } catch (_) {
      return const SavedAccountsStore();
    }
  }

  static Future<void> saveAccountsStore(SavedAccountsStore store) async {
    try {
      final file = _accountsFile;
      await file.writeAsString(jsonEncode(store.toJson()), flush: true);
    } catch (_) {}
  }

  static Future<SavedAccountsStore> upsertAccount(
    SavedAccount account, {
    bool setActive = true,
  }) async {
    final store = await loadAccounts();
    final updated = [
      account,
      ...store.accounts.where((a) => a.id != account.id),
    ];
    final next = SavedAccountsStore(
      activeAccountId: setActive ? account.id : store.activeAccountId,
      accounts: updated,
    );
    await saveAccountsStore(next);
    return next;
  }

  static Future<SavedAccountsStore> setActiveAccount(String? accountId) async {
    final store = await loadAccounts();
    final next = SavedAccountsStore(
      activeAccountId: accountId,
      accounts: store.accounts,
    );
    await saveAccountsStore(next);
    return next;
  }

  static Future<SavedAccountsStore> clearAccountToken(
    String accountId, {
    bool clearActive = false,
  }) async {
    final store = await loadAccounts();
    final updated = store.accounts
        .map((a) => a.id == accountId ? a.copyWith(authToken: '') : a)
        .toList();
    final nextActive =
        (clearActive && store.activeAccountId == accountId)
            ? null
            : store.activeAccountId;
    final next = SavedAccountsStore(
      activeAccountId: nextActive,
      accounts: updated,
    );
    await saveAccountsStore(next);
    return next;
  }

  static Future<SavedAccountsStore> removeAccount(String accountId) async {
    final store = await loadAccounts();
    final updated = store.accounts.where((a) => a.id != accountId).toList();
    final nextActive =
        store.activeAccountId == accountId ? null : store.activeAccountId;
    final next = SavedAccountsStore(
      activeAccountId: nextActive,
      accounts: updated,
    );
    await saveAccountsStore(next);
    return next;
  }

  static Future<void> clearActiveSession() async {
    final store = await loadAccounts();
    final activeId = store.activeAccountId;
    if (activeId == null || activeId.isEmpty) return;
    await clearAccountToken(activeId, clearActive: true);
  }
}
