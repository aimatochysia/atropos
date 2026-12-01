import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';

import '../core/errors.dart';
import '../core/fido.dart';
import '../core/format.dart';
import '../src/rust/api/fido.dart' as core;
import '../src/rust/api/secure_input.dart';
import '../src/rust/api/vault.dart' show VaultSession;
import '../state/app_controller.dart';
import 'secret_dialog.dart';
import 'widgets/feedback.dart';

typedef FidoRun<T> = Future<T> Function(
  core.FidoVia via,
  FutureOr<Uint8List> Function(Uint8List) io,
);

/// Shows "plug in / hold your key", connects, runs [run] with the key and
/// closes it again. Returns the result, or null when cancelled or failed
/// (the error is shown in the dialog).
Future<T?> withFidoKey<T>(
  BuildContext context, {
  required String title,
  String touch = 'Touch the key when it blinks.',
  required FidoRun<T> run,
}) {
  final access = AppScope.read(context).fido;
  return showDialog<T>(
    context: context,
    barrierDismissible: false,
    builder: (_) =>
        _FidoDialog<T>(title: title, touch: touch, access: access, run: run),
  );
}

class _FidoDialog<T> extends StatefulWidget {
  const _FidoDialog({
    required this.title,
    required this.touch,
    required this.access,
    required this.run,
  });

  final String title;
  final String touch;
  final FidoAccess access;
  final FidoRun<T> run;

  @override
  State<_FidoDialog<T>> createState() => _FidoDialogState<T>();
}

class _FidoDialogState<T> extends State<_FidoDialog<T>> {
  String? _error;
  bool _talking = false;
  bool _done = false;

  @override
  void initState() {
    super.initState();
    _go();
  }

  Future<void> _go() async {
    setState(() {
      _error = null;
      _talking = false;
    });
    FidoLink? link;
    try {
      link = await widget.access.connect();
      if (link == null) {
        if (mounted && !_done) Navigator.pop(context);
        return;
      }
      if (!mounted) return;
      setState(() => _talking = true);
      final r = await widget.run(link.via, link.io);
      _done = true;
      if (mounted) Navigator.pop(context, r);
    } catch (e) {
      if (mounted) setState(() => _error = describeError(e));
    } finally {
      await link?.close();
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final a = widget.access;
    return AlertDialog(
      title: Text(widget.title),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(
            Icons.key,
            size: 56,
            color: _error == null ? scheme.primary : scheme.error,
          ),
          const SizedBox(height: 12),
          if (_error != null)
            Text(
              _error!,
              key: const Key('fido-error'),
              textAlign: TextAlign.center,
              style: TextStyle(color: scheme.error),
            )
          else if (_talking) ...[
            const LinearProgressIndicator(),
            const SizedBox(height: 8),
            Text(
              a.systemDialog
                  ? 'Follow the Windows Security window: enter the key\'s PIN '
                        'and touch it.'
                  : a.contactless
                  ? '${widget.touch} If you hold it to the phone, keep it '
                        'still.'
                  : widget.touch,
              textAlign: TextAlign.center,
            ),
          ] else
            Text(
              a.contactless
                  ? 'Plug in your security key, or hold it flat against the '
                        'back of the phone.'
                  : 'Plug in your security key.',
              textAlign: TextAlign.center,
            ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () async {
            _done = true;
            await widget.access.cancel();
            if (context.mounted) Navigator.pop(context);
          },
          child: const Text('Cancel'),
        ),
        if (_error != null)
          FilledButton(onPressed: _go, child: const Text('Try again')),
      ],
    );
  }
}

/// Asks the key's PIN, unless Windows asks for it in its own window.
Future<SecretInput?> _askPin(BuildContext context, String message) async {
  if (AppScope.read(context).fido.systemDialog) {
    return SecretInput.fromText(text: '');
  }
  return askSecret(
    context,
    title: 'Security key PIN',
    message: message,
    label: 'Key PIN',
    action: 'Next',
  );
}

/// Unlock page: key PIN, then the key.
Future<VaultSession?> unlockWithFidoFlow(
  BuildContext context, {
  required String path,
  required String name,
}) async {
  final device = AppScope.read(context).deviceId;
  final pin = await _askPin(
    context,
    'Enter the PIN of the security key you added to "$name".',
  );
  if (pin == null || !context.mounted) return null;
  try {
    return await withFidoKey(
      context,
      title: 'Unlock with security key',
      run: (via, io) => core.unlockWithFido(
        path: path,
        pin: pin,
        deviceId: device,
        via: via,
        io: io,
      ),
    );
  } finally {
    pin.clear();
  }
}

/// Vault menu: the FIDO2 security keys that open this vault.
class FidoKeysPage extends StatefulWidget {
  const FidoKeysPage({super.key, required this.session});
  final VaultSession session;

  @override
  State<FidoKeysPage> createState() => _FidoKeysPageState();
}

class _FidoKeysPageState extends State<FidoKeysPage> {
  List<core.FidoSlotInfo>? _keys;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final k = await widget.session.fidoKeys();
    if (mounted) setState(() => _keys = k);
  }

  Future<void> _add() async {
    final system = AppScope.read(context).fido.systemDialog;
    if (!system) {
      // Look at the key first: one without a PIN gets one.
      final info = await withFidoKey(
        context,
        title: 'Add a security key',
        touch: 'Checking the key…',
        run: (via, io) => core.fidoCheck(via: via, io: io),
      );
      if (info == null || !mounted) return;
      if (!info.hasPin) {
        final go = await confirm(
          context,
          title: 'Set a PIN on this key?',
          message:
              'This key has no PIN yet. Atropos only uses keys with a PIN, so '
              'that a lost key on its own opens nothing. Pick a PIN of at '
              'least 4 characters. It is stored on the key, not in Atropos, '
              'and other apps and websites that use this key will ask for it '
              'too.',
          action: 'Set a PIN',
        );
        if (!go || !mounted) return;
        final newPin = await askSecret(
          context,
          title: 'New key PIN',
          label: 'Key PIN',
          action: 'Next',
          isNew: true,
        );
        if (newPin == null || !mounted) return;
        final set = await withFidoKey(
          context,
          title: 'Setting the key\'s PIN',
          touch: 'Setting the PIN…',
          run: (via, io) async {
            await core.fidoSetPin(via: via, pin: newPin, io: io);
            return true;
          },
        );
        newPin.clear();
        if (set != true || !mounted) return;
      }
      if (!mounted) return;
    }
    final name = await promptText(
      context,
      title: 'Name this key',
      label: 'Name',
      initial: 'Security key',
    );
    if (name == null || !mounted) return;
    final pin = await _askPin(
      context,
      'Atropos checks the key can open the vault before saving it.',
    );
    if (pin == null || !mounted) return;
    final label = await withFidoKey(
      context,
      title: 'Add a security key',
      touch: 'Touch the key when it blinks. It asks twice.',
      run: (via, io) =>
          widget.session.addFidoKey(pin: pin, name: name, via: via, io: io),
    );
    pin.clear();
    if (label == null || !mounted) return;
    showMessage(context, '$label now opens this vault.');
    _load();
  }

  Future<void> _remove(core.FidoSlotInfo k) async {
    final ok = await confirm(
      context,
      title: 'Remove "${k.label}"?',
      message:
          'The key stops opening this vault. Nothing on the key itself is '
          'changed.',
      action: 'Remove',
      destructive: true,
    );
    if (!ok || !mounted) return;
    await guarded(context, () => widget.session.removeFidoKey(id: k.id));
    _load();
  }

  @override
  Widget build(BuildContext context) {
    final keys = _keys;
    return Scaffold(
      appBar: AppBar(title: const Text('Security keys')),
      floatingActionButton: FloatingActionButton.extended(
        key: const Key('add-fido'),
        onPressed: _add,
        icon: const Icon(Icons.add),
        label: const Text('Add key'),
      ),
      body: keys == null
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.only(bottom: 88),
              children: [
                const Padding(
                  padding: EdgeInsets.all(16),
                  child: Text(
                    'A FIDO2 security key (YubiKey 5, SoloKey, Nitrokey 3, '
                    'Google Titan and others) can open this vault with its '
                    'PIN and a touch, over USB or NFC. The key\'s secret never '
                    'leaves it, and without the PIN the key opens nothing. '
                    'It works on every device, and also renews fingerprint '
                    'unlock and Windows Hello for 24 hours.',
                  ),
                ),
                if (keys.isEmpty)
                  const ListTile(
                    leading: Icon(Icons.key_off_outlined),
                    title: Text('No security keys yet'),
                  ),
                for (final k in keys)
                  ListTile(
                    leading: const Icon(Icons.key),
                    title: Text(k.label),
                    subtitle: k.added > 0
                        ? Text('Added ${relativeTime(k.added)}')
                        : null,
                    trailing: IconButton(
                      tooltip: 'Remove',
                      icon: const Icon(Icons.delete_outline),
                      onPressed: () => _remove(k),
                    ),
                  ),
              ],
            ),
    );
  }
}
