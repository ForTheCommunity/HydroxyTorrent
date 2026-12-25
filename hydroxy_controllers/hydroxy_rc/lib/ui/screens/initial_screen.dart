import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';
import 'package:hydroxy_cui/hydroxy_cui.dart';
import 'package:hydroxy_rc/session/session_storage.dart';
import 'package:hydroxy_rc/network/api.dart';
import 'package:hydroxy_rc/routes/routes_name.dart';
import 'package:hydroxy_rc/ui/screens/web/auth_screen.dart';

class InitialScreen extends StatefulWidget {
  final String? statusMessage;

  const InitialScreen({super.key, this.statusMessage});

  @override
  State<InitialScreen> createState() => _InitialScreenState();
}

class _InitialScreenState extends State<InitialScreen> {
  final _formKey = GlobalKey<FormState>();

  final _labelController = TextEditingController();
  final _ipController = TextEditingController(text: 'http://127.0.0.1:10000');
  final _usernameController = TextEditingController();
  final _passwordController = TextEditingController();
  final _passwordFocusNode = FocusNode();

  List<SavedAccount> _savedAccounts = [];
  final Map<String, ServerPingStatus> _accountPingStatuses = {};
  bool _isPingingAccounts = false;
  bool _showManualForm = false;
  SavedAccount? _reauthAccount;
  String? _connectingAccountId;
  bool _obscurePassword = true;
  bool _isLoading = false;
  bool _isCheckingSession = true;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    _isCheckingSession = !kIsWasm && !kIsWeb;
    if (_isCheckingSession) {
      _initAccountsAndSession();
    }
  }

  Future<void> _initAccountsAndSession() async {
    try {
      final store = await SessionStorage.loadAccounts();
      _savedAccounts = store.accounts;

      final active = store.activeAccount;
      if (widget.statusMessage == null && active != null && active.hasToken) {
        ApiClient.instance.restoreSession(
          serverHostUrl: active.serverHostUrl,
          authToken: active.authToken,
          username: active.username,
        );

        final ping = await ApiClient.instance.testConnection();
        if (!mounted) return;
        _accountPingStatuses[active.id] = ping.status;
        if (ping.isAuthenticated) {
          Navigator.pushReplacementNamed(context, RoutesName.mainScreen);
          return;
        } else if (ping.status == ServerPingStatus.unauthenticated) {
          final updated = await SessionStorage.clearAccountToken(
            active.id,
            clearActive: true,
          );
          _savedAccounts = updated.accounts;
          _prefillFromAccount(active);
          _reauthAccount = active;
          _showManualForm = true;
          _errorMessage =
              'Session expired for ${active.displayLabel}. Enter password to reconnect.';
        } else {
          // Server is offline/unreachable: preserve saved token so user can
          // reconnect once the daemon is back online without re-entering password.
          _errorMessage = formatConnectionError(
            ping.error ?? 'Connection failed',
            active.serverHostUrl,
          );
        }
      } else if (_savedAccounts.isEmpty) {
        _showManualForm = true;
      }
    } catch (_) {
      _showManualForm = _savedAccounts.isEmpty;
    }

    if (mounted) {
      setState(() {
        _isCheckingSession = false;
      });
      _pingSavedAccounts();
    }
  }

  Future<void> _pingSavedAccounts() async {
    if (_savedAccounts.isEmpty || _isPingingAccounts) return;
    setState(() {
      _isPingingAccounts = true;
    });
    final accounts = List<SavedAccount>.from(_savedAccounts);
    await Future.wait(
      accounts.map((account) async {
        final result = await ApiClient.instance.pingEndpoint(
          serverHostUrl: account.serverHostUrl,
          authToken: account.hasToken ? account.authToken : null,
        );
        if (mounted) {
          setState(() {
            _accountPingStatuses[account.id] = result.status;
          });
        }
      }),
    );
    if (mounted) {
      setState(() {
        _isPingingAccounts = false;
      });
    }
  }

  void _prefillFromAccount(SavedAccount account) {
    _labelController.text = account.label;
    _ipController.text = account.serverHostUrl;
    _usernameController.text = account.username;
    _passwordController.clear();
  }

  void _openAddAccountForm() {
    setState(() {
      _reauthAccount = null;
      _labelController.clear();
      _ipController.text = 'http://127.0.0.1:10000';
      _usernameController.clear();
      _passwordController.clear();
      _errorMessage = null;
      _showManualForm = true;
    });
  }

  void _openEditOrReauthForm(SavedAccount account) {
    setState(() {
      _reauthAccount = account;
      _prefillFromAccount(account);
      _errorMessage = null;
      _showManualForm = true;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _passwordFocusNode.requestFocus();
    });
  }

  Future<void> _selectSavedAccount(SavedAccount account) async {
    if (_isLoading || _connectingAccountId != null) return;

    if (!account.hasToken) {
      _openEditOrReauthForm(account);
      return;
    }

    setState(() {
      _connectingAccountId = account.id;
      _errorMessage = null;
    });

    try {
      ApiClient.instance.restoreSession(
        serverHostUrl: account.serverHostUrl,
        authToken: account.authToken,
        username: account.username,
      );
      final ping = await ApiClient.instance.testConnection();
      if (!mounted) return;
      setState(() {
        _accountPingStatuses[account.id] = ping.status;
      });
      if (ping.isAuthenticated) {
        await SessionStorage.setActiveAccount(account.id);
        if (!mounted) return;
        Navigator.pushReplacementNamed(context, RoutesName.mainScreen);
        return;
      }

      if (ping.status == ServerPingStatus.unreachable) {
        setState(() {
          _errorMessage = formatConnectionError(
            ping.error ?? 'Connection failed',
            account.serverHostUrl,
          );
        });
        return;
      }

      final updated = await SessionStorage.clearAccountToken(
        account.id,
        clearActive: true,
      );
      if (!mounted) return;
      setState(() {
        _savedAccounts = updated.accounts;
        _reauthAccount = account;
        _prefillFromAccount(account);
        _showManualForm = true;
        _errorMessage =
            'Session expired for ${account.displayLabel}. Enter password to reconnect.';
      });
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _passwordFocusNode.requestFocus();
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _errorMessage = formatConnectionError(e, account.serverHostUrl);
      });
    } finally {
      if (mounted) {
        setState(() => _connectingAccountId = null);
      }
    }
  }

  Future<void> _confirmRemoveSavedAccount(SavedAccount account) async {
    if (_isLoading || _connectingAccountId != null) return;
    final colors = context.appColors;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        backgroundColor: colors.popupMenuBackgroundColor,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(12),
          side: BorderSide(color: colors.popupMenuBorderColor),
        ),
        title: Text(
          'Remove Account',
          style: TextStyle(
            color: colors.tablePrimaryTextColor,
            fontSize: 16,
            fontWeight: FontWeight.bold,
          ),
        ),
        content: Text(
          'Remove "${account.displayLabel}" from saved accounts?',
          style: TextStyle(
            color: colors.tableSecondaryTextColor,
            fontSize: 13.5,
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: Text(
              'Cancel',
              style: TextStyle(color: colors.tableSecondaryTextColor),
            ),
          ),
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(true),
            child: Text(
              'Remove',
              style: TextStyle(
                color: colors.accentRedColor,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    final updated = await SessionStorage.removeAccount(account.id);
    if (!mounted) return;
    setState(() {
      _savedAccounts = updated.accounts;
      if (_savedAccounts.isEmpty) {
        _showManualForm = true;
        _reauthAccount = null;
      }
    });
  }

  @override
  void dispose() {
    _labelController.dispose();
    _ipController.dispose();
    _usernameController.dispose();
    _passwordController.dispose();
    _passwordFocusNode.dispose();
    super.dispose();
  }

  Future<void> _handleLogin() async {
    if (!(_formKey.currentState?.validate() ?? false)) return;

    setState(() {
      _isLoading = true;
      _errorMessage = null;
    });

    final label = _labelController.text.trim();
    final host = SavedAccount.normalizeHost(_ipController.text);
    final username = _usernameController.text.trim();
    final password = _passwordController.text.trim();

    try {
      final success = await ApiClient.instance.login(
        serverHostUrl: host,
        username: username,
        password: password,
      );

      if (!mounted) return;

      if (success) {
        final token = ApiClient.instance.authToken;
        if (token != null && token.isNotEmpty) {
          final id = SavedAccount.buildId(host, username);
          final existing = _savedAccounts.where((a) => a.id == id);
          final effectiveLabel = label.isNotEmpty
              ? label
              : (existing.isNotEmpty ? existing.first.label : '');
          await SessionStorage.upsertAccount(
            SavedAccount(
              id: id,
              label: effectiveLabel,
              serverHostUrl: host,
              username: username,
              authToken: token,
            ),
            setActive: true,
          );
        }
        if (!mounted) return;
        Navigator.pushReplacementNamed(context, RoutesName.mainScreen);
      } else {
        setState(() {
          _errorMessage = 'Invalid username or password.';
        });
      }
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _errorMessage = formatConnectionError(e, host);
      });
    } finally {
      if (mounted) {
        setState(() => _isLoading = false);
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    if (kIsWasm || kIsWeb) {
      return AuthScreen(statusMessage: widget.statusMessage);
    }

    if (_isCheckingSession) {
      final theme = Theme.of(context);
      return Scaffold(
        backgroundColor: theme.colorScheme.surface,
        body: Center(
          child: CircularProgressIndicator(
            valueColor: AlwaysStoppedAnimation<Color>(theme.colorScheme.primary),
          ),
        ),
      );
    }

    return Scaffold(
      body: Stack(
        children: [
          LayoutBuilder(
            builder: (context, constraints) {
              // Breakpoint threshold for Desktop / Wide screens
              final isDesktop = constraints.maxWidth > 768;

              if (isDesktop) {
                return _buildDesktopLayout(context);
              } else {
                return _buildMobileLayout(context);
              }
            },
          ),
          Positioned(
            top: 8,
            right: 8,
            child: SafeArea(
              child: IconButton(
                tooltip: 'About Hydroxy RC',
                icon: Icon(
                  Icons.info_outline_rounded,
                  color: Theme.of(context).colorScheme.onSurfaceVariant,
                ),
                onPressed: () => HydroxyAboutDialog.show(context),
              ),
            ),
          ),
        ],
      ),
    );
  }

  // ---------------------------------------------------------------------------
  // DESKTOP LAYOUT (Split View with Hero Branding & Centered Card)
  // ---------------------------------------------------------------------------
  Widget _buildDesktopLayout(BuildContext context) {
    final theme = Theme.of(context);

    return Row(
      children: [
        // Left Side: Branding Hero Banner
        Expanded(
          flex: 5,
          child: Container(
            color: Color.fromRGBO(theme.colorScheme.primaryContainer.red, theme.colorScheme.primaryContainer.green, theme.colorScheme.primaryContainer.blue, 0.4),
            padding: const EdgeInsets.all(48.0),
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const HydroxyAppLogo(size: 80),
                const SizedBox(height: 24),
                Text(
                  'Hydroxy Torrent',
                  style: theme.textTheme.displayMedium?.copyWith(
                    fontWeight: FontWeight.bold,
                    color: theme.colorScheme.onSurface,
                  ),
                ),
                const SizedBox(height: 16),
                Text(
                  'Manage your high-performance torrent daemon smoothly across web, desktop, and mobile nodes.',
                  style: theme.textTheme.titleMedium?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                    height: 1.5,
                  ),
                ),
              ],
            ),
          ),
        ),

        // Right Side: Form Card
        Expanded(
          flex: 6,
          child: Center(
            child: SingleChildScrollView(
              padding: const EdgeInsets.all(32.0),
              child: Container(
                constraints: const BoxConstraints(maxWidth: 440),
                padding: const EdgeInsets.all(36.0),
                decoration: BoxDecoration(
                  color: theme.colorScheme.surface,
                  borderRadius: BorderRadius.circular(24),
                  border: Border.all(
                    color: Color.fromRGBO(theme.colorScheme.outlineVariant.red, theme.colorScheme.outlineVariant.green, theme.colorScheme.outlineVariant.blue, 0.5),
                  ),
                  boxShadow: [
                    BoxShadow(
                      color: const Color.fromRGBO(0, 0, 0, 0.04),
                      blurRadius: 24,
                      offset: const Offset(0, 12),
                    ),
                  ],
                ),
                child: _buildLoginForm(context, isCompact: false),
              ),
            ),
          ),
        ),
      ],
    );
  }

  // ---------------------------------------------------------------------------
  // MOBILE / ANDROID LAYOUT (Full-width Single Column)
  // ---------------------------------------------------------------------------
  Widget _buildMobileLayout(BuildContext context) {
    return SafeArea(
      child: Center(
        child: SingleChildScrollView(
          padding: const EdgeInsets.symmetric(horizontal: 24.0, vertical: 32.0),
          child: Column(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              _buildMobileHeader(context),
              const SizedBox(height: 32),
              _buildLoginForm(context, isCompact: true),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildMobileHeader(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      children: [
        Container(
          padding: const EdgeInsets.all(16),
          decoration: BoxDecoration(
            color: theme.colorScheme.primaryContainer,
            shape: BoxShape.circle,
          ),
          child: const HydroxyAppLogo(size: 56),
        ),
        const SizedBox(height: 16),
        Text(
          'Hydroxy Torrent',
          style: theme.textTheme.headlineLarge?.copyWith(
            fontWeight: FontWeight.bold,
          ),
        ),
        const SizedBox(height: 8),
        Text(
          'Connect to remote daemon',
          style: theme.textTheme.bodyLarge?.copyWith(
            color: theme.colorScheme.onSurfaceVariant,
          ),
        ),
      ],
    );
  }

  // ---------------------------------------------------------------------------
  // SHARED ADAPTIVE FORM
  // ---------------------------------------------------------------------------
  Widget _buildLoginForm(BuildContext context, {required bool isCompact}) {
    final theme = Theme.of(context);
    final showAccountPicker = _savedAccounts.isNotEmpty && !_showManualForm;

    if (showAccountPicker) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (!isCompact) ...[
            Row(
              children: [
                Expanded(
                  child: Text(
                    'Choose an Account',
                    style: theme.textTheme.headlineSmall?.copyWith(
                      fontWeight: FontWeight.bold,
                    ),
                  ),
                ),
                IconButton(
                  tooltip: 'Refresh server status',
                  iconSize: 18,
                  onPressed: _isPingingAccounts ? null : _pingSavedAccounts,
                  icon: _isPingingAccounts
                      ? SizedBox(
                          width: 15,
                          height: 15,
                          child: CircularProgressIndicator(
                            strokeWidth: 2,
                            color: theme.colorScheme.primary,
                          ),
                        )
                      : Icon(
                          Icons.refresh_rounded,
                          color: theme.colorScheme.onSurfaceVariant,
                        ),
                ),
              ],
            ),
            const SizedBox(height: 6),
            Text(
              'Select a saved daemon or add a new server.',
              style: TextStyle(
                color: theme.colorScheme.onSurfaceVariant,
                fontSize: 13,
              ),
            ),
            const SizedBox(height: 20),
          ],
          ..._buildStatusAndErrorBanners(context),
          _buildSavedAccountsSection(context),
          const SizedBox(height: 18),
          SizedBox(
            height: 46,
            child: OutlinedButton.icon(
              onPressed: _connectingAccountId != null
                  ? null
                  : _openAddAccountForm,
              style: OutlinedButton.styleFrom(
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(12),
                ),
                side: BorderSide(color: theme.colorScheme.outlineVariant),
              ),
              icon: const Icon(Icons.add_rounded, size: 19),
              label: const Text(
                'Add Another Account',
                style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600),
              ),
            ),
          ),
        ],
      );
    }

    final formTitle = _reauthAccount != null
        ? 'Sign in to ${_reauthAccount!.displayLabel}'
        : (_savedAccounts.isNotEmpty ? 'Add Account' : 'Sign In');

    return Form(
      key: _formKey,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (_savedAccounts.isNotEmpty) ...[
            Align(
              alignment: Alignment.centerLeft,
              child: TextButton.icon(
                style: TextButton.styleFrom(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 6,
                    vertical: 4,
                  ),
                  minimumSize: Size.zero,
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                ),
                onPressed: _isLoading
                    ? null
                    : () {
                        setState(() {
                          _showManualForm = false;
                          _reauthAccount = null;
                          _errorMessage = null;
                        });
                      },
                icon: const Icon(Icons.arrow_back_rounded, size: 17),
                label: const Text(
                  'Saved Accounts',
                  style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600),
                ),
              ),
            ),
            const SizedBox(height: 10),
          ],
          if (!isCompact || _reauthAccount != null) ...[
            Text(
              formTitle,
              style: theme.textTheme.headlineSmall?.copyWith(
                fontWeight: FontWeight.bold,
              ),
            ),
            const SizedBox(height: 20),
          ],

          ..._buildStatusAndErrorBanners(context),

          // Optional Account Label
          TextFormField(
            controller: _labelController,
            decoration: const InputDecoration(
              labelText: 'Account Label (optional)',
              hintText: 'e.g. Home NAS, Hydroxy Daemon',
              prefixIcon: Icon(Icons.label_outline),
              border: OutlineInputBorder(
                borderRadius: BorderRadius.all(Radius.circular(12)),
              ),
            ),
          ),

          const SizedBox(height: 16),

          // Server Address
          TextFormField(
            controller: _ipController,
            decoration: const InputDecoration(
              labelText: 'Server Address',
              prefixIcon: Icon(Icons.lan_outlined),
              border: OutlineInputBorder(
                borderRadius: BorderRadius.all(Radius.circular(12)),
              ),
            ),
            validator: (v) => v == null || v.isEmpty ? 'Required' : null,
          ),

          const SizedBox(height: 16),

          // Username
          TextFormField(
            controller: _usernameController,
            decoration: const InputDecoration(
              labelText: 'Username',
              prefixIcon: Icon(Icons.person_outline),
              border: OutlineInputBorder(
                borderRadius: BorderRadius.all(Radius.circular(12)),
              ),
            ),
          ),
          const SizedBox(height: 16),

          // Password
          TextFormField(
            controller: _passwordController,
            focusNode: _passwordFocusNode,
            obscureText: _obscurePassword,
            onFieldSubmitted: (_) {
              if (!_isLoading) _handleLogin();
            },
            decoration: InputDecoration(
              labelText: 'Password',
              prefixIcon: const Icon(Icons.lock_outline),
              border: const OutlineInputBorder(
                borderRadius: BorderRadius.all(Radius.circular(12)),
              ),
              suffixIcon: IconButton(
                icon: Icon(
                  _obscurePassword
                      ? Icons.visibility_off_outlined
                      : Icons.visibility_outlined,
                ),
                onPressed: () {
                  setState(() => _obscurePassword = !_obscurePassword);
                },
              ),
            ),
          ),
          const SizedBox(height: 28),

          // Connect Button
          SizedBox(
            height: 52,
            child: ElevatedButton(
              onPressed: (_isLoading || _connectingAccountId != null)
                  ? null
                  : _handleLogin,
              style: ElevatedButton.styleFrom(
                elevation: 0,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(12),
                ),
                backgroundColor: theme.colorScheme.primary,
                foregroundColor: theme.colorScheme.onPrimary,
              ),
              child: _isLoading
                  ? SizedBox(
                      height: 22,
                      width: 22,
                      child: CircularProgressIndicator(
                        strokeWidth: 2.5,
                        color: theme.colorScheme.onPrimary,
                      ),
                    )
                  : const Text(
                      'Connect',
                      style: TextStyle(
                        fontSize: 16,
                        fontWeight: FontWeight.bold,
                      ),
                    ),
            ),
          ),
        ],
      ),
    );
  }

  List<Widget> _buildStatusAndErrorBanners(BuildContext context) {
    final theme = Theme.of(context);
    return [
      if (widget.statusMessage != null)
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
          margin: const EdgeInsets.only(bottom: 16),
          decoration: BoxDecoration(
            color: context.appColors.badgeErrorBackgroundColor,
            border: Border.all(
              color: context.appColors.accentRedColor.withValues(alpha: 0.5),
            ),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              Icon(
                Icons.power_settings_new,
                color: context.appColors.accentRedColor,
                size: 18,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  widget.statusMessage!,
                  style: TextStyle(
                    color: context.appColors.tablePrimaryTextColor,
                    fontSize: 13,
                  ),
                ),
              ),
            ],
          ),
        ),
      if (_errorMessage != null)
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
          margin: const EdgeInsets.only(bottom: 16),
          decoration: BoxDecoration(
            color: theme.colorScheme.errorContainer.withValues(alpha: 0.5),
            border: Border.all(color: theme.colorScheme.error),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              Icon(
                Icons.error_outline,
                color: theme.colorScheme.error,
                size: 20,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  _errorMessage!,
                  style: TextStyle(
                    color: theme.colorScheme.onErrorContainer,
                    fontSize: 13,
                  ),
                ),
              ),
            ],
          ),
        ),
    ];
  }

  Widget _buildSavedAccountsSection(BuildContext context) {
    final theme = Theme.of(context);
    final colors = context.appColors;

    return ConstrainedBox(
      constraints: const BoxConstraints(maxHeight: 320),
      child: ListView.separated(
        shrinkWrap: true,
        itemCount: _savedAccounts.length,
        separatorBuilder: (_, _) => const SizedBox(height: 10),
        itemBuilder: (context, index) {
          final account = _savedAccounts[index];
          final isConnecting = _connectingAccountId == account.id;
          final pingStatus = _accountPingStatuses[account.id];
          final subtitle = account.username.isNotEmpty
              ? '${account.username} @ ${account.serverHostUrl}'
              : account.serverHostUrl;
          final Color accentColor;
          final String statusBadge;
          if (pingStatus == ServerPingStatus.authenticated) {
            accentColor = colors.accentGreenColor;
            statusBadge = 'Online • Ready';
          } else if (pingStatus == ServerPingStatus.unauthenticated) {
            accentColor = account.hasToken
                ? colors.accentAmberColor
                : colors.accentBlueColor;
            statusBadge = account.hasToken
                ? 'Online • Expired'
                : 'Online • Sign in';
          } else if (pingStatus == ServerPingStatus.unreachable) {
            accentColor = colors.accentRedColor;
            statusBadge = 'Offline';
          } else {
            accentColor = account.hasToken
                ? colors.accentGreenColor
                : colors.accentBlueColor;
            statusBadge = _isPingingAccounts
                ? 'Checking...'
                : (account.hasToken ? 'Ready' : 'Sign in');
          }
          final initial = account.displayLabel.isNotEmpty
              ? account.displayLabel[0].toUpperCase()
              : 'H';

          return Material(
            color: colors.dataCardBackgroundColor,
            borderRadius: BorderRadius.circular(12),
            child: InkWell(
              borderRadius: BorderRadius.circular(12),
              onTap: (_isLoading || _connectingAccountId != null)
                  ? null
                  : () => _selectSavedAccount(account),
              child: Container(
                padding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 12,
                ),
                decoration: BoxDecoration(
                  borderRadius: BorderRadius.circular(12),
                  border: Border.all(
                    color: isConnecting
                        ? theme.colorScheme.primary
                        : (account.hasToken
                              ? colors.accentGreenColor.withValues(alpha: 0.35)
                              : colors.dividerColor),
                  ),
                ),
                child: Row(
                  children: [
                    Container(
                      width: 38,
                      height: 38,
                      alignment: Alignment.center,
                      decoration: BoxDecoration(
                        color: accentColor.withValues(alpha: 0.14),
                        shape: BoxShape.circle,
                        border: Border.all(
                          color: accentColor.withValues(alpha: 0.4),
                        ),
                      ),
                      child: isConnecting
                          ? SizedBox(
                              width: 16,
                              height: 16,
                              child: CircularProgressIndicator(
                                strokeWidth: 2,
                                color: accentColor,
                              ),
                            )
                          : Text(
                              initial,
                              style: TextStyle(
                                color: accentColor,
                                fontSize: 15,
                                fontWeight: FontWeight.bold,
                              ),
                            ),
                    ),
                    const SizedBox(width: 12),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            children: [
                              Flexible(
                                child: Text(
                                  account.displayLabel,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                    color: colors.tablePrimaryTextColor,
                                    fontSize: 14,
                                    fontWeight: FontWeight.w600,
                                  ),
                                ),
                              ),
                              const SizedBox(width: 8),
                              Container(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 6,
                                  vertical: 1.5,
                                ),
                                decoration: BoxDecoration(
                                  color: accentColor.withValues(alpha: 0.14),
                                  borderRadius: BorderRadius.circular(4),
                                ),
                                child: Text(
                                  statusBadge,
                                  style: TextStyle(
                                    color: accentColor,
                                    fontSize: 10,
                                    fontWeight: FontWeight.w600,
                                  ),
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 3),
                          Text(
                            subtitle,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              color: colors.tableSecondaryTextColor,
                              fontSize: 11.5,
                              fontFamily: 'monospace',
                            ),
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(width: 4),
                    IconButton(
                      tooltip: 'Edit / Sign in',
                      padding: EdgeInsets.zero,
                      constraints: const BoxConstraints(
                        minWidth: 30,
                        minHeight: 30,
                      ),
                      iconSize: 16,
                      icon: Icon(
                        Icons.edit_outlined,
                        color: colors.tableSecondaryTextColor,
                      ),
                      onPressed: (_isLoading || _connectingAccountId != null)
                          ? null
                          : () => _openEditOrReauthForm(account),
                    ),
                    IconButton(
                      tooltip: 'Remove account',
                      padding: EdgeInsets.zero,
                      constraints: const BoxConstraints(
                        minWidth: 30,
                        minHeight: 30,
                      ),
                      iconSize: 16,
                      icon: Icon(
                        Icons.delete_outline_rounded,
                        color: colors.tableSecondaryTextColor,
                      ),
                      onPressed: (_isLoading || _connectingAccountId != null)
                          ? null
                          : () => _confirmRemoveSavedAccount(account),
                    ),
                  ],
                ),
              ),
            ),
          );
        },
      ),
    );
  }
}
