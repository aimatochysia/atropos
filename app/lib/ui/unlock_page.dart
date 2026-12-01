import 'package:flutter/material.dart';

import '../core/biometrics.dart';
import '../core/errors.dart';
import '../src/rust/api/card.dart' as cards;
import '../src/rust/api/fido.dart' as fido;
import '../src/rust/api/vault.dart' as core;
import 'card_flows.dart';
import 'fido_flows.dart';
import '../state/app_controller.dart';
import 'secret_dialog.dart';
import 'secret_field.dart';
import 'vault_page.dart';
import 'widgets/feedback.dart';

class UnlockPage extends StatefulWidget {
  const UnlockPage({super.key, required this.path, required this.name});

  final String path;
  final String name;

  @override
  State<UnlockPage> createState() => _UnlockPageState();
}

class _UnlockPageState extends State<UnlockPage> {
  final _secret = SecretInput();
  bool _recovery = false;
  int _attempt = 0;
  bool _busy = false;
  String? _error;

  /// Set when this vault has fingerprint unlock on this device.
  String? _bioVaultId;
  int _cards = 0;
  int _keys = 0;

  @override
  void initState() {
    super.initState();
    cards.vaultCardCount(path: widget.path).then((n) {
      if (mounted) setState(() => _cards = n);
    }, onError: (_) {});
    fido.vaultFidoCount(path: widget.path).then((n) {
      if (mounted) setState(() => _keys = n);
    }, onError: (_) {});
    _checkBiometrics();
  }

  Future<void> _unlockWithKey() async {
    setState(() => _error = null);
    final session = await unlockWithFidoFlow(
      context,
      path: widget.path,
      name: widget.name,
    );
    if (session == null || !mounted) return;
    await _opened(session, usedRecovery: false);
  }

  Future<void> _unlockWithCard() async {
    setState(() => _error = null);
    final session = await unlockWithCardFlow(
      context,
      path: widget.path,
      name: widget.name,
    );
    if (session == null || !mounted) return;
    await _opened(session, usedRecovery: false);
  }

  Future<void> _checkBiometrics() async {
    final app = AppScope.read(context);
    try {
      if (app.deviceId == null) return;
      if (await app.biometrics.status() != BiometricStatus.ready) return;
      final info = await core.inspectVault(path: widget.path);
      if (!await app.biometrics.has(info.vaultId) || !mounted) return;
      setState(() => _bioVaultId = info.vaultId);
      await _unlockWithBiometrics();
    } catch (_) {
      // Fingerprint unlock is optional; the password field still works.
    }
  }

  Future<void> _unlockWithBiometrics() async {
    final vaultId = _bioVaultId;
    final app = AppScope.read(context);
    final device = app.deviceId;
    if (vaultId == null || device == null || _busy) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final secret = await app.biometrics.unlock(
        vaultId,
        title: 'Unlock ${widget.name}',
      );
      if (secret == null) return;
      final session = await core.unlockWithDevice(
        path: widget.path,
        deviceId: device,
        secret: secret,
      );
      secret.fillRange(0, secret.length, 0);
      await _opened(session, usedRecovery: false);
    } on BiometricError catch (e) {
      if (!mounted) return;
      setState(() {
        _error = e.message;
        if (e.invalidated) _bioVaultId = null;
      });
    } catch (e) {
      if (mounted) setState(() => _error = describeError(e));
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _opened(
    core.VaultSession session, {
    required bool usedRecovery,
  }) async {
    final app = AppScope.read(context);
    await app.opened(session);
    if (!mounted) return;
    final nav = Navigator.of(context);
    nav.pushReplacement(
      MaterialPageRoute<void>(builder: (_) => VaultPage(session: session)),
    );
    if (usedRecovery) _offerNewPassword(nav.context, session);
  }

  @override
  void dispose() {
    _secret.clear();
    super.dispose();
  }

  Future<void> _unlock() async {
    if (_busy || _secret.isEmpty()) return;
    if (_recovery && !core.recoveryPhraseIsValid(phrase: _secret)) {
      setState(
        () => _error =
            'That is not a valid recovery phrase. Check every word and '
            'their order.',
      );
      return;
    }
    final device = AppScope.read(context).deviceId;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final session = _recovery
          ? await core.unlockWithRecoveryPhrase(
              path: widget.path,
              phrase: _secret,
              deviceId: device,
            )
          : await core.unlockWithPassword(
              path: widget.path,
              password: _secret,
              deviceId: device,
            );
      _secret.clear();
      await _opened(session, usedRecovery: _recovery);
    } catch (e) {
      if (mounted) {
        setState(() {
          _error = describeError(e);
          _secret.clear();
          _attempt++;
        });
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// After a recovery unlock the person has most likely forgotten the
  /// password, so offer to set a new one straight away.
  Future<void> _offerNewPassword(
    BuildContext context,
    core.VaultSession session,
  ) async {
    await Future<void>.delayed(const Duration(milliseconds: 400));
    if (!context.mounted) return;
    final pw = await askSecret(
      context,
      title: 'Set a new password',
      message:
          'You unlocked with the recovery phrase. Choose a new password '
          'for everyday use; the recovery phrase keeps working.',
      label: 'New password',
      action: 'Save',
      isNew: true,
    );
    if (pw == null || !context.mounted) return;
    await guarded(
      context,
      () => session.changePassword(newPassword: pw),
      success: (_) => 'Password changed.',
    );
    pw.clear();
  }

  @override
  Widget build(BuildContext context) {
    final secure = AppScope.of(context).settings.secureKeyboard;
    final scheme = Theme.of(context).colorScheme;
    return Scaffold(
      appBar: AppBar(title: Text(widget.name)),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          Icon(Icons.lock_outline, size: 48, color: scheme.primary),
          const SizedBox(height: 8),
          Text(
            widget.path,
            textAlign: TextAlign.center,
            style: Theme.of(context).textTheme.bodySmall,
          ),
          const SizedBox(height: 16),
          SecretField(
            key: ValueKey('unlock-$_recovery-$_attempt'),
            input: _secret,
            label: _recovery ? 'Recovery phrase (24 words)' : 'Password',
            secureKeyboard: secure,
            lettersOnly: _recovery,
            autofocus: true,
            errorText: _error,
            helper: _recovery ? 'Lowercase words separated by spaces.' : null,
            onChanged: () => setState(() => _error = null),
            onSubmitted: _unlock,
          ),
          const SizedBox(height: 16),
          FilledButton.icon(
            key: const Key('unlock'),
            onPressed: _busy ? null : _unlock,
            icon: _busy
                ? const SizedBox.square(
                    dimension: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Icon(Icons.lock_open),
            label: Text(_busy ? 'Unlocking…' : 'Unlock'),
          ),
          if (_keys > 0) ...[
            const SizedBox(height: 8),
            OutlinedButton.icon(
              key: const Key('unlock-fido'),
              onPressed: _busy ? null : _unlockWithKey,
              icon: const Icon(Icons.key),
              label: const Text('Use security key'),
            ),
          ],
          if (_cards > 0) ...[
            const SizedBox(height: 8),
            OutlinedButton.icon(
              key: const Key('unlock-card'),
              onPressed: _busy ? null : _unlockWithCard,
              icon: const Icon(Icons.credit_card),
              label: const Text('Use security card'),
            ),
          ],
          if (_bioVaultId != null) ...[
            const SizedBox(height: 8),
            OutlinedButton.icon(
              key: const Key('unlock-biometric'),
              onPressed: _busy ? null : _unlockWithBiometrics,
              icon: const Icon(Icons.fingerprint),
              label: Text(AppScope.read(context).biometrics.kind.useLabel),
            ),
          ],
          const SizedBox(height: 8),
          TextButton(
            key: const Key('toggle-recovery'),
            onPressed: _busy
                ? null
                : () => setState(() {
                    _recovery = !_recovery;
                    _secret.clear();
                    _error = null;
                  }),
            child: Text(
              _recovery ? 'Use the password instead' : 'Forgot the password?',
            ),
          ),
        ],
      ),
    );
  }
}
