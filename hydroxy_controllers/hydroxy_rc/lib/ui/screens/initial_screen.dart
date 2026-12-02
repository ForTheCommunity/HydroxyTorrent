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

  final _ipController = TextEditingController(text: 'http://127.0.0.1:10000');
  final _usernameController = TextEditingController();
  final _passwordController = TextEditingController();

  bool _obscurePassword = true;
  bool _isLoading = false;
  bool _isCheckingSession = true;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    _isCheckingSession = widget.statusMessage == null && !kIsWasm && !kIsWeb;
    if (_isCheckingSession) {
      _checkExistingSession();
    }
  }

  Future<void> _checkExistingSession() async {
    try {
      final session = await SessionStorage.loadSession();
      if (session != null && session.authToken.isNotEmpty) {
        ApiClient.instance.restoreSession(
          serverHostUrl: session.serverHostUrl,
          authToken: session.authToken,
          username: session.username,
        );

        final isValid = await ApiClient.instance.checkAuthStatus();
        if (!mounted) return;
        if (isValid) {
          Navigator.pushReplacementNamed(context, RoutesName.mainScreen);
          return;
        } else {
          // Token expired or invalid
          await SessionStorage.clearSession();
          _ipController.text = session.serverHostUrl;
          _usernameController.text = session.username;
        }
      }
    } catch (_) {}

    if (mounted) {
      setState(() {
        _isCheckingSession = false;
      });
    }
  }

  @override
  void dispose() {
    _ipController.dispose();
    _usernameController.dispose();
    _passwordController.dispose();
    super.dispose();
  }

  Future<void> _handleLogin() async {
    if (!(_formKey.currentState?.validate() ?? false)) return;

    setState(() {
      _isLoading = true;
      _errorMessage = null;
    });

    final host = _ipController.text.trim();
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
          await SessionStorage.saveSession(SavedSession(
            serverHostUrl: host,
            authToken: token,
            username: username,
          ));
        }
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
      body: LayoutBuilder(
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
                Icon(
                  Icons.image_not_supported_outlined,
                  size: 80,
                  color: theme.colorScheme.primary,
                ),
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
          child: Icon(
            Icons.image_not_supported_outlined,
            size: 48,
            color: theme.colorScheme.primary,
          ),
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

    return Form(
      key: _formKey,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (!isCompact) ...[
            Text(
              'Sign In',
              style: theme.textTheme.headlineSmall?.copyWith(
                fontWeight: FontWeight.bold,
              ),
            ),
            const SizedBox(height: 24),
          ],

          if (widget.statusMessage != null) ...[
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
              margin: const EdgeInsets.only(bottom: 16),
              decoration: BoxDecoration(
                color: context.appColors.badgeErrorBackgroundColor,
                border: Border.all(
                  color: Color.fromRGBO(context.appColors.accentRedColor.red, context.appColors.accentRedColor.green, context.appColors.accentRedColor.blue, 0.5),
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
                      style: TextStyle(color: context.appColors.tablePrimaryTextColor, fontSize: 13),
                    ),
                  ),
                ],
              ),
            ),
          ],

          if (_errorMessage != null) ...[
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
              margin: const EdgeInsets.only(bottom: 16),
              decoration: BoxDecoration(
                color: Color.fromRGBO(theme.colorScheme.errorContainer.red, theme.colorScheme.errorContainer.green, theme.colorScheme.errorContainer.blue, 0.5),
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
          ],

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
            obscureText: _obscurePassword,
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
              onPressed: _isLoading ? null : _handleLogin,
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
}
