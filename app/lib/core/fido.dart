import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';

import '../src/rust/api/fido.dart' as core;

/// An open line to one FIDO2 security key. [io] moves bytes as [via] says
/// (APDUs over NFC, HID reports over Android USB, unused otherwise).
class FidoLink {
  FidoLink({
    required this.name,
    required this.via,
    required this.io,
    required this.close,
  });

  final String name;
  final core.FidoVia via;
  final Future<Uint8List> Function(Uint8List data) io;
  final Future<void> Function() close;
}

/// How Atropos reaches security keys here: NFC or USB on Android, USB on
/// Linux and macOS, and Windows' own security-key dialog on Windows.
abstract interface class FidoAccess {
  /// Windows asks for the PIN and touch in its own window.
  bool get systemDialog;

  /// Keys can also be held to the device (NFC).
  bool get contactless;

  /// Waits for a key. Null when the person cancelled.
  Future<FidoLink?> connect();

  /// Stops [connect] waiting.
  Future<void> cancel();
}

Future<Uint8List> _none(Uint8List _) async => Uint8List(0);

class PlatformFidoAccess implements FidoAccess {
  const PlatformFidoAccess();

  static const _nfc = MethodChannel('atropos/nfc');
  static const _usb = MethodChannel('atropos/usbfido');
  static bool _cancelled = false;

  @override
  bool get systemDialog => Platform.isWindows;

  @override
  bool get contactless => Platform.isAndroid;

  @override
  Future<FidoLink?> connect() async {
    _cancelled = false;
    if (Platform.isWindows) {
      return FidoLink(
        name: 'Security key',
        via: const core.FidoVia.windows(),
        io: _none,
        close: () async {},
      );
    }
    if (Platform.isAndroid) return _android();
    // Linux and macOS: wait until a key is plugged in.
    while (!_cancelled) {
      final keys = await core.fidoDevices();
      if (keys.isNotEmpty) {
        return FidoLink(
          name: keys.first.name,
          via: core.FidoVia.usb(path: keys.first.path),
          io: _none,
          close: () async {},
        );
      }
      await Future<void>.delayed(const Duration(milliseconds: 500));
    }
    return null;
  }

  /// Whichever comes first: a key held to the phone or one plugged in.
  Future<FidoLink?> _android() async {
    final done = Completer<FidoLink?>();
    var pending = 0;
    Object? failure;

    void finish(FidoLink? link) {
      if (!done.isCompleted) done.complete(link);
    }

    void miss(Object? e) {
      failure ??= e;
      pending--;
      if (pending == 0) {
        if (failure != null) {
          done.completeError(failure!);
        } else {
          finish(null);
        }
      }
    }

    final nfcOn = await _nfc.invokeMethod<String>('status') == 'ready';
    if (nfcOn) {
      pending++;
      _nfc
          .invokeMethod<bool>('waitForCard')
          .then((ok) async {
            if (ok == true && !done.isCompleted) {
              await _usb.invokeMethod<void>('cancel');
              finish(
                FidoLink(
                  name: 'Security key (NFC)',
                  via: const core.FidoVia.nfc(),
                  io: (apdu) async =>
                      await _nfc.invokeMethod<Uint8List>('transceive', {
                        'apdu': apdu,
                      }) ??
                      Uint8List(0),
                  close: () => _nfc.invokeMethod<void>('close'),
                ),
              );
            } else {
              miss(null);
            }
          })
          .catchError(miss);
    }
    pending++;
    _usb
        .invokeMethod<bool>('waitForKey')
        .then((ok) async {
          if (ok == true && !done.isCompleted) {
            if (nfcOn) await _nfc.invokeMethod<void>('cancel');
            finish(
              FidoLink(
                name: 'Security key (USB)',
                via: const core.FidoVia.usbReports(),
                io: (data) async =>
                    await _usb.invokeMethod<Uint8List>('io', {'data': data}) ??
                    Uint8List(0),
                close: () => _usb.invokeMethod<void>('close'),
              ),
            );
          } else {
            miss(null);
          }
        })
        .catchError(miss);
    return done.future;
  }

  @override
  Future<void> cancel() async {
    _cancelled = true;
    if (Platform.isAndroid) {
      await _nfc.invokeMethod<void>('cancel');
      await _usb.invokeMethod<void>('cancel');
    }
  }
}
