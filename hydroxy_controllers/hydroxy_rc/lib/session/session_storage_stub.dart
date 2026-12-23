import 'session_models.dart';

class SessionStorage {
  static Future<SavedAccountsStore> loadAccounts() async =>
      const SavedAccountsStore();
  static Future<void> saveAccountsStore(SavedAccountsStore store) async {}
  static Future<SavedAccountsStore> upsertAccount(
    SavedAccount account, {
    bool setActive = true,
  }) async => const SavedAccountsStore();
  static Future<SavedAccountsStore> setActiveAccount(String? accountId) async =>
      const SavedAccountsStore();
  static Future<SavedAccountsStore> clearAccountToken(
    String accountId, {
    bool clearActive = false,
  }) async => const SavedAccountsStore();
  static Future<SavedAccountsStore> removeAccount(String accountId) async =>
      const SavedAccountsStore();
  static Future<void> clearActiveSession() async {}
}
