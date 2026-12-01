import 'dart:async';

import 'package:flutter/widgets.dart';

import '../core/biometrics.dart';
import '../core/cards.dart';
import '../core/fido.dart';
import '../core/platform_files.dart';
import '../core/secure_clipboard.dart';
import '../core/settings_ext.dart';
import '../src/rust/api/package.dart';
import '../src/rust/api/settings.dart' as rs;
import '../src/rust/api/vault.dart';

export '../core/settings_ext.dart';
export '../src/rust/api/settings.dart'
    show AppSettings, KnownPackage, KnownVault, UpdateCheck;

/// Where settings and the list of known vaults are kept. The real one is the
/// Rust core; tests use a fake.
abstract interface class SettingsStore {
  Future<rs.AppSettings> load();
  Future<void> save(rs.AppSettings settings);
  Future<List<rs.KnownVault>> vaults();
  Future<void> remember(String path);
  Future<void> forget(String path);

  /// This installation's random id (names its biometric key slots).
  Future<String> deviceId();

  Future<void> setVaultSort(String path, SortOrder sort);

  /// Packages opened recently (newest first).
  Future<List<rs.KnownPackage>> packages();
  Future<void> rememberPackage(String path);
  Future<void> forgetPackage(String path);
  Future<void> forgetAllPackages();
}

class RustSettingsStore implements SettingsStore {
  RustSettingsStore(this.configDir);
  final String configDir;

  @override
  Future<rs.AppSettings> load() => rs.loadSettings(configDir: configDir);

  @override
  Future<void> save(rs.AppSettings settings) =>
      rs.saveSettings(configDir: configDir, settings: settings);

  @override
  Future<List<rs.KnownVault>> vaults() => rs.listVaults(configDir: configDir);

  @override
  Future<void> remember(String path) =>
      rs.rememberVault(configDir: configDir, path: path);

  @override
  Future<void> forget(String path) =>
      rs.forgetVault(configDir: configDir, path: path);

  @override
  Future<String> deviceId() => rs.deviceId(configDir: configDir);

  @override
  Future<void> setVaultSort(String path, SortOrder sort) =>
      rs.setVaultSort(configDir: configDir, path: path, sort: sort);

  @override
  Future<List<rs.KnownPackage>> packages() =>
      rs.listPackages(configDir: configDir);

  @override
  Future<void> rememberPackage(String path) =>
      rs.rememberPackage(configDir: configDir, path: path);

  @override
  Future<void> forgetPackage(String path) =>
      rs.forgetPackage(configDir: configDir, path: path);

  @override
  Future<void> forgetAllPackages() =>
      rs.forgetAllPackages(configDir: configDir);
}

/// Auto-lock choices offered in settings, in minutes (0 = when the app
/// leaves the screen, including screen off).
const autoLockChoices = [0, 2, 5, 10, 30, 60];

String autoLockLabel(int minutes) => switch (minutes) {
  0 => 'When the screen turns off or I leave the app',
  60 => 'After 1 hour in the background',
  _ => 'After $minutes minutes in the background',
};

/// App-wide state: settings, known vaults, unlocked vaults and auto-lock.
class AppController extends ChangeNotifier with WidgetsBindingObserver {
  AppController({
    required this.store,
    this.files = const PlatformFiles(),
    this.biometrics = const PlatformBiometrics(),
    this.cards = const PlatformCardAccess(),
    this.fido = const PlatformFidoAccess(),
  });

  final SettingsStore store;
  final PlatformFiles files;
  final Biometrics biometrics;
  final CardAccess cards;
  final FidoAccess fido;

  /// Null until [load] or when it could not be made.
  String? deviceId;

  rs.AppSettings settings = defaultSettings;
  List<rs.KnownVault> vaults = const [];
  List<rs.KnownPackage> packages = const [];
  bool loaded = false;

  final Map<String, VaultSession> _open = {};
  final Set<PackageSession> _packages = {};
  int _picking = 0;
  DateTime? _leftAt;
  Timer? _lockTimer;

  Future<void> load() async {
    try {
      settings = await store.load();
    } catch (_) {
      // Keep the defaults; a broken settings file must not block vaults.
    }
    try {
      deviceId = await store.deviceId();
    } catch (_) {
      deviceId = null;
    }
    await refreshVaults();
    loaded = true;
    notifyListeners();
  }

  Future<void> refreshVaults() async {
    try {
      vaults = await store.vaults();
    } catch (_) {
      vaults = const [];
    }
    try {
      packages = settings.rememberPackages ? await store.packages() : const [];
    } catch (_) {
      packages = const [];
    }
    notifyListeners();
  }

  Future<void> updateSettings(rs.AppSettings next) async {
    settings = next;
    notifyListeners();
    await store.save(next);
  }

  /// How the vault at [path] sorts its files (by name until changed).
  SortOrder sortFor(String path) {
    for (final v in vaults) {
      if (v.path == path) return v.sort;
    }
    return defaultSettings.packageSort;
  }

  Future<void> setSort(String path, SortOrder sort) async {
    vaults = [
      for (final v in vaults)
        v.path == path
            ? rs.KnownVault(
                path: v.path,
                name: v.name,
                lastOpened: v.lastOpened,
                sort: sort,
              )
            : v,
    ];
    notifyListeners();
    try {
      await store.setVaultSort(path, sort);
    } catch (_) {
      // Sorting still works for now; it just isn't remembered.
    }
  }

  /// Lists a package on Home for next time (only its file name is shown).
  Future<void> packageUsed(String path) async {
    if (!settings.rememberPackages) return;
    try {
      await store.rememberPackage(path);
    } catch (_) {
      return;
    }
    await refreshVaults();
  }

  Future<void> forgetPackage(String path) async {
    await store.forgetPackage(path);
    await refreshVaults();
  }

  /// Turns the recent packages list on or off; off also clears it.
  Future<void> setRememberPackages(bool on) async {
    await updateSettings(settings.copyWith(rememberPackages: on));
    if (!on) await store.forgetAllPackages();
    await refreshVaults();
  }

  VaultSession? session(String path) => _open[path];
  bool isOpen(String path) => _open.containsKey(path);

  /// The unlocked vault with this id, if any.
  VaultSession? sessionForVaultId(String id) {
    for (final s in _open.values) {
      if (s.vaultId == id) return s;
    }
    return null;
  }

  bool get anyOpen => _open.isNotEmpty || _packages.isNotEmpty;

  /// Packages opened for browsing; auto-lock closes them like vaults.
  void packageOpened(PackageSession p) {
    _packages.add(p);
    notifyListeners();
  }

  bool isPackageOpen(PackageSession p) => _packages.contains(p);

  void closePackage(PackageSession p) {
    if (_packages.remove(p)) notifyListeners();
    p.close();
  }

  /// Registers a freshly unlocked or created vault.
  Future<void> opened(VaultSession s) async {
    _open[s.path] = s;
    notifyListeners();
    try {
      await store.remember(s.path);
    } catch (_) {
      // The vault still works; it just won't be listed next time.
    }
    await refreshVaults();
  }

  Future<void> forget(String path) async {
    await lock(path);
    await store.forget(path);
    await refreshVaults();
  }

  Future<void> lock(String path) async {
    final s = _open.remove(path);
    notifyListeners();
    if (s != null) await s.lock();
  }

  Future<void> lockAll() async {
    final sessions = _open.values.toList();
    final packages = _packages.toList();
    _open.clear();
    _packages.clear();
    for (final p in packages) {
      p.close();
    }
    unawaited(SecureClipboard.clearIfOurs());
    _lockTimer?.cancel();
    notifyListeners();
    for (final s in sessions) {
      await s.lock();
    }
  }

  /// Runs a system picker without auto-locking: on Android the picker puts
  /// Atropos in the background.
  Future<T> whilePicking<T>(Future<T> Function() pick) async {
    _picking++;
    try {
      return await pick();
    } finally {
      // The resume event can arrive just after the picker returns.
      Future<void>.delayed(const Duration(seconds: 1), () => _picking--);
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    switch (state) {
      case AppLifecycleState.paused:
      case AppLifecycleState.hidden:
        _wentAway();
      case AppLifecycleState.detached:
        lockAll();
      case AppLifecycleState.resumed:
        _cameBack();
      case AppLifecycleState.inactive:
        break;
    }
  }

  void _wentAway() {
    if (_picking > 0 || !anyOpen || _leftAt != null) return;
    final minutes = settings.autoLockMinutes;
    if (minutes <= 0) {
      lockAll();
      return;
    }
    _leftAt = DateTime.now();
    _lockTimer?.cancel();
    _lockTimer = Timer(Duration(minutes: minutes), lockAll);
  }

  void _cameBack() {
    _lockTimer?.cancel();
    final left = _leftAt;
    _leftAt = null;
    if (left == null || _picking > 0) return;
    // Timers may not run while Android has the app suspended.
    if (DateTime.now().difference(left).inMinutes >= settings.autoLockMinutes) {
      lockAll();
    }
  }

  @override
  void dispose() {
    _lockTimer?.cancel();
    super.dispose();
  }
}

/// Makes the [AppController] reachable from every page.
class AppScope extends InheritedNotifier<AppController> {
  const AppScope({
    super.key,
    required AppController controller,
    required super.child,
  }) : super(notifier: controller);

  static AppController of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<AppScope>()!.notifier!;

  static AppController read(BuildContext context) =>
      context.getInheritedWidgetOfExactType<AppScope>()!.notifier!;
}
