class SavedAccount {
  final String id;
  final String label;
  final String serverHostUrl;
  final String username;
  final String authToken;

  const SavedAccount({
    required this.id,
    required this.label,
    required this.serverHostUrl,
    required this.username,
    required this.authToken,
  });

  bool get hasToken => authToken.isNotEmpty;

  String get displayLabel {
    final trimmed = label.trim();
    if (trimmed.isNotEmpty) return trimmed;
    final uri = Uri.tryParse(serverHostUrl);
    if (uri != null && uri.host.isNotEmpty) {
      return uri.hasPort ? '${uri.host}:${uri.port}' : uri.host;
    }
    return serverHostUrl;
  }

  static String normalizeHost(String raw) {
    return raw.trim().replaceAll(RegExp(r'/+$'), '');
  }

  static String buildId(String serverHostUrl, String username) {
    return '${normalizeHost(serverHostUrl).toLowerCase()}|${username.trim().toLowerCase()}';
  }

  SavedAccount copyWith({
    String? id,
    String? label,
    String? serverHostUrl,
    String? username,
    String? authToken,
  }) {
    return SavedAccount(
      id: id ?? this.id,
      label: label ?? this.label,
      serverHostUrl: serverHostUrl ?? this.serverHostUrl,
      username: username ?? this.username,
      authToken: authToken ?? this.authToken,
    );
  }

  Map<String, dynamic> toJson() => {
    'id': id,
    'label': label,
    'server_host_url': serverHostUrl,
    'username': username,
    'auth_token': authToken,
  };

  factory SavedAccount.fromJson(Map<String, dynamic> json) {
    final host = json['server_host_url'] as String? ?? 'http://127.0.0.1:10000';
    final user = json['username'] as String? ?? '';
    final id = (json['id'] as String?)?.trim();
    return SavedAccount(
      id: (id != null && id.isNotEmpty) ? id : buildId(host, user),
      label: json['label'] as String? ?? '',
      serverHostUrl: host,
      username: user,
      authToken: json['auth_token'] as String? ?? '',
    );
  }
}

class SavedAccountsStore {
  final String? activeAccountId;
  final List<SavedAccount> accounts;

  const SavedAccountsStore({
    this.activeAccountId,
    this.accounts = const [],
  });

  SavedAccount? get activeAccount {
    if (activeAccountId == null || activeAccountId!.isEmpty) return null;
    for (final acc in accounts) {
      if (acc.id == activeAccountId) return acc;
    }
    return null;
  }

  Map<String, dynamic> toJson() => {
    'active_account_id': activeAccountId,
    'accounts': accounts.map((a) => a.toJson()).toList(),
  };

  factory SavedAccountsStore.fromJson(Map<String, dynamic> json) {
    final rawList = json['accounts'];
    final list = <SavedAccount>[];
    if (rawList is List) {
      for (final item in rawList) {
        if (item is Map<String, dynamic>) {
          list.add(SavedAccount.fromJson(item));
        }
      }
    }
    return SavedAccountsStore(
      activeAccountId: json['active_account_id'] as String?,
      accounts: list,
    );
  }
}
