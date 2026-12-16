import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:get/get.dart';

const String kPeerServerProfileKey = 'server_profile_id';

class ServerProfileItem {
  final String id;
  final String name;
  final int priority;
  final String idServer;
  final String relayServer;
  final bool reachable;
  final int? latencyMs;
  final bool active;

  const ServerProfileItem({
    required this.id,
    required this.name,
    required this.priority,
    required this.idServer,
    required this.relayServer,
    required this.reachable,
    required this.latencyMs,
    required this.active,
  });

  factory ServerProfileItem.fromJson(Map<String, dynamic> json) {
    final rawPriority = json['priority'] is int
        ? json['priority'] as int
        : int.tryParse('${json['priority'] ?? ''}') ?? 5;
    return ServerProfileItem(
      id: (json['id'] ?? '').toString(),
      name: (json['name'] ?? '').toString(),
      priority: rawPriority.clamp(0, 9),
      idServer: (json['id_server'] ?? '').toString(),
      relayServer: (json['relay_server'] ?? '').toString(),
      reachable: json['reachable'] == true,
      latencyMs: json['latency_ms'] is int
          ? json['latency_ms'] as int
          : int.tryParse('${json['latency_ms'] ?? ''}'),
      active: json['active'] == true,
    );
  }
}

class _EditableProfile {
  String id;
  int priority;
  final TextEditingController nameCtrl;
  final TextEditingController idServerCtrl;
  final TextEditingController relayServerCtrl;
  final TextEditingController keyCtrl;
  final TextEditingController apiServerCtrl;
  bool obscureKey = true;

  _EditableProfile({
    required this.id,
    this.priority = 5,
    String name = '',
    String idServer = '',
    String relayServer = '',
    String key = '',
    String apiServer = '',
  })  : nameCtrl = TextEditingController(text: name),
        idServerCtrl = TextEditingController(text: idServer),
        relayServerCtrl = TextEditingController(text: relayServer),
        keyCtrl = TextEditingController(text: key),
        apiServerCtrl = TextEditingController(text: apiServer);

  void dispose() {
    nameCtrl.dispose();
    idServerCtrl.dispose();
    relayServerCtrl.dispose();
    keyCtrl.dispose();
    apiServerCtrl.dispose();
  }

  Map<String, dynamic> toJson() => {
        'id': id,
        'name': nameCtrl.text.trim(),
        'priority': priority.clamp(0, 9),
        'id_server': idServerCtrl.text.trim(),
        'relay_server': relayServerCtrl.text.trim(),
        'api_server': apiServerCtrl.text.trim(),
        'key': keyCtrl.text.trim(),
      };
}

class ServerProfileController extends GetxController {
  static ServerProfileController get instance {
    if (Get.isRegistered<ServerProfileController>()) {
      return Get.find<ServerProfileController>();
    }
    return Get.put(ServerProfileController(), permanent: true);
  }

  final RxList<ServerProfileItem> profiles = <ServerProfileItem>[].obs;
  final RxString activeId = ''.obs;
  final RxBool autoSwitchEnabled = true.obs;
  final RxBool isProbing = false.obs;
  final RxBool isSwitching = false.obs;
  final RxInt peerTagVersion = 0.obs;

  Timer? _pollTimer;
  bool _initialized = false;

  @override
  void onInit() {
    super.onInit();
    _initOnce();
  }

  void _initOnce() {
    if (_initialized || isWeb) return;
    _initialized = true;
    refreshStatus(forceProbe: true);
    _pollTimer = Timer.periodic(const Duration(seconds: 20), (_) {
      refreshStatus(forceProbe: false);
    });
  }

  @override
  void onClose() {
    _pollTimer?.cancel();
    super.onClose();
  }

  Future<void> refreshStatus({bool forceProbe = false}) async {
    if (isWeb) return;
    if (forceProbe && isProbing.value) return;
    if (forceProbe) {
      isProbing.value = true;
    }
    try {
      final raw = await bind.mainGetCommon(
        key: forceProbe ? 'server-profiles-probe' : 'server-profiles-status',
      );
      if (raw.isEmpty || raw.startsWith('error:')) return;
      final decoded = jsonDecode(raw);
      if (decoded is! Map<String, dynamic>) return;
      activeId.value = (decoded['active_id'] ?? '').toString();
      autoSwitchEnabled.value = decoded['auto_switch_enabled'] != false;
      final rawList = decoded['profiles'];
      if (rawList is List) {
        profiles.assignAll(
          rawList
              .whereType<Map>()
              .map((e) =>
                  ServerProfileItem.fromJson(Map<String, dynamic>.from(e)))
              .toList(),
        );
      } else {
        profiles.clear();
      }
    } catch (e) {
      debugPrint('Failed to load server profiles status: $e');
    } finally {
      if (forceProbe) {
        isProbing.value = false;
      }
    }
  }

  Future<Map<String, dynamic>> loadEditableConfig() async {
    if (isWeb) return {};
    try {
      final raw = await bind.mainGetCommon(key: 'server-profiles-config');
      if (raw.isEmpty || raw.startsWith('error:')) return {};
      final decoded = jsonDecode(raw);
      if (decoded is Map<String, dynamic>) return decoded;
    } catch (e) {
      debugPrint('Failed to load editable server config: $e');
    }
    return {};
  }

  Future<void> saveEditableConfig(Map<String, dynamic> payload) async {
    if (isWeb) return;
    await bind.mainSetCommon(
      key: 'server-profiles-save',
      value: jsonEncode(payload),
    );
    await refreshStatus(forceProbe: true);
  }

  Future<void> resetToBuiltinConfig() async {
    if (isWeb) return;
    await bind.mainSetCommon(key: 'server-profiles-reset', value: '');
    await refreshStatus(forceProbe: true);
  }

  Future<bool> switchProfile(String profileId) async {
    if (isWeb || profileId.isEmpty) return false;
    if (isSwitching.value) return false;
    isSwitching.value = true;
    try {
      await bind.mainSetCommon(key: 'server-profile-switch', value: profileId);
      activeId.value = profileId;
      await refreshStatus(forceProbe: false);
      return true;
    } catch (e) {
      debugPrint('Failed to switch server profile $profileId: $e');
      return false;
    } finally {
      isSwitching.value = false;
    }
  }

  Future<void> toggleAutoSwitch() async {
    if (isWeb) return;
    final next = !autoSwitchEnabled.value;
    autoSwitchEnabled.value = next;
    try {
      await bind.mainSetCommon(
        key: 'server-profile-auto-switch',
        value: next ? 'Y' : 'N',
      );
    } catch (e) {
      debugPrint('Failed to toggle auto switch: $e');
    }
  }

  ServerProfileItem? findById(String profileId) {
    if (profileId.isEmpty) return null;
    for (final p in profiles) {
      if (p.id == profileId) return p;
    }
    return null;
  }

  int indexOfId(String profileId) {
    return profiles.indexWhere((p) => p.id == profileId);
  }

  String getPeerProfileId(String peerId) {
    if (isWeb || peerId.isEmpty) return '';
    try {
      return bind
          .mainGetPeerFlutterOptionSync(id: peerId, k: kPeerServerProfileKey)
          .trim();
    } catch (_) {
      return '';
    }
  }

  void setPeerProfileId(String peerId, String profileId) {
    if (isWeb || peerId.isEmpty) return;
    try {
      bind.mainSetPeerFlutterOptionSync(
        id: peerId,
        k: kPeerServerProfileKey,
        v: profileId,
      );
      peerTagVersion.value++;
    } catch (e) {
      debugPrint('Failed to save peer server profile: $e');
    }
  }

  Future<void> ensureProfileBeforeConnect(
      BuildContext context, String peerId) async {
    if (isWeb || peerId.isEmpty) return;
    if (profiles.isEmpty) {
      await refreshStatus(forceProbe: false);
    }
    if (profiles.isEmpty) return;

    final boundId = getPeerProfileId(peerId);
    if (boundId.isEmpty) {
      if (activeId.value.isNotEmpty) {
        setPeerProfileId(peerId, activeId.value);
      }
      return;
    }

    if (boundId == activeId.value) return;

    final target = findById(boundId);
    if (target == null) return;

    if (!target.reachable) {
      await refreshStatus(forceProbe: true);
      final refreshed = findById(boundId);
      if (refreshed != null && !refreshed.reachable) {
        final messenger = ScaffoldMessenger.maybeOf(context);
        messenger?.hideCurrentSnackBar();
        messenger?.showSnackBar(
          SnackBar(
            content: Text(
              '设备所属线路【${refreshed.name}】当前探测不可达，正在尝试切换连接...',
            ),
            duration: const Duration(seconds: 3),
          ),
        );
      }
    }

    await switchProfile(boundId);
    await Future.delayed(const Duration(milliseconds: 350));
  }
}

Future<void> ensureServerProfileForPeer(
    BuildContext context, String peerId) async {
  if (isWeb) return;
  await ServerProfileController.instance
      .ensureProfileBeforeConnect(context, peerId);
}

Future<void> showServerProfilesConfigDialog(BuildContext context) async {
  if (isWeb) return;
  await showDialog<void>(
    context: context,
    barrierDismissible: false,
    builder: (_) => const _ServerProfilesConfigDialog(),
  );
}

Color _profileBadgeColor(int index) {
  const palette = <Color>[
    Color(0xFF1976D2),
    Color(0xFF2E7D32),
    Color(0xFF8E24AA),
    Color(0xFFEF6C00),
    Color(0xFF00838F),
  ];
  if (index < 0) return palette[0];
  return palette[index % palette.length];
}

class ServerProfileBar extends StatelessWidget {
  const ServerProfileBar({Key? key}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    if (isWeb) return const SizedBox.shrink();
    final ctrl = ServerProfileController.instance;

    return Obx(() {
      final theme = Theme.of(context);
      final isDark = theme.brightness == Brightness.dark;
      final primary = theme.colorScheme.primary;
      final hasProfiles = ctrl.profiles.isNotEmpty;

      return Container(
        margin: const EdgeInsets.only(top: 10, right: 12),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
        decoration: BoxDecoration(
          color: isDark
              ? Colors.white.withAlpha(12)
              : Colors.black.withAlpha(8),
          borderRadius: BorderRadius.circular(8),
          border: Border.all(
            color: theme.dividerColor.withAlpha(120),
          ),
        ),
        child: Row(
          children: [
            Icon(
              Icons.hub_outlined,
              size: 15,
              color: theme.textTheme.bodySmall?.color,
            ),
            const SizedBox(width: 6),
            if (!hasProfiles) ...[
              Expanded(
                child: Text(
                  '多网络线路：未配置',
                  style: TextStyle(
                    fontSize: 12,
                    color: theme.textTheme.bodySmall?.color,
                  ),
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              InkWell(
                borderRadius: BorderRadius.circular(6),
                onTap: () => showServerProfilesConfigDialog(context),
                child: Container(
                  padding:
                      const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                  decoration: BoxDecoration(
                    color: primary.withAlpha(28),
                    borderRadius: BorderRadius.circular(6),
                    border: Border.all(color: primary.withAlpha(140)),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(Icons.tune, size: 13, color: primary),
                      const SizedBox(width: 4),
                      Text(
                        '配置三台服务器',
                        style: TextStyle(
                          fontSize: 11.5,
                          fontWeight: FontWeight.w500,
                          color: primary,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ] else ...[
              Expanded(
                child: SingleChildScrollView(
                  scrollDirection: Axis.horizontal,
                  child: Row(
                    children: [
                      for (int i = 0; i < ctrl.profiles.length; i++)
                        _buildProfileChip(
                          context,
                          ctrl,
                          ctrl.profiles[i],
                          i,
                          primary,
                          isDark,
                        ),
                    ],
                  ),
                ),
              ),
              const SizedBox(width: 4),
              Tooltip(
                message: ctrl.autoSwitchEnabled.value
                    ? '按权重 (0-9) 自动选路与高权重回切：已开启（点击关闭）'
                    : '按权重 (0-9) 自动选路与高权重回切：已关闭（点击开启）',
                child: InkWell(
                  borderRadius: BorderRadius.circular(6),
                  onTap: ctrl.toggleAutoSwitch,
                  child: Container(
                    padding:
                        const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
                    decoration: BoxDecoration(
                      color: ctrl.autoSwitchEnabled.value
                          ? primary.withAlpha(28)
                          : Colors.transparent,
                      borderRadius: BorderRadius.circular(6),
                      border: Border.all(
                        color: ctrl.autoSwitchEnabled.value
                            ? primary.withAlpha(130)
                            : theme.dividerColor,
                      ),
                    ),
                    child: Text(
                      ctrl.autoSwitchEnabled.value ? '自动' : '手动',
                      style: TextStyle(
                        fontSize: 11,
                        color: ctrl.autoSwitchEnabled.value
                            ? primary
                            : theme.textTheme.bodySmall?.color,
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 2),
              Tooltip(
                message: '重新探测全部服务器连通性与延迟',
                child: SizedBox(
                  width: 26,
                  height: 26,
                  child: IconButton(
                    padding: EdgeInsets.zero,
                    iconSize: 15,
                    onPressed: ctrl.isProbing.value
                        ? null
                        : () => ctrl.refreshStatus(forceProbe: true),
                    icon: ctrl.isProbing.value
                        ? const SizedBox(
                            width: 12,
                            height: 12,
                            child: CircularProgressIndicator(strokeWidth: 1.8),
                          )
                        : const Icon(Icons.refresh),
                  ),
                ),
              ),
              Tooltip(
                message: '管理 / 配置多线路服务器与权重',
                child: SizedBox(
                  width: 26,
                  height: 26,
                  child: IconButton(
                    padding: EdgeInsets.zero,
                    iconSize: 15,
                    onPressed: () => showServerProfilesConfigDialog(context),
                    icon: const Icon(Icons.settings_outlined),
                  ),
                ),
              ),
            ],
          ],
        ),
      );
    });
  }

  Widget _buildProfileChip(
    BuildContext context,
    ServerProfileController ctrl,
    ServerProfileItem item,
    int index,
    Color primary,
    bool isDark,
  ) {
    final isActive = item.id == ctrl.activeId.value || item.active;
    final statusColor = item.reachable
        ? const Color.fromARGB(255, 50, 190, 166)
        : const Color.fromARGB(255, 224, 79, 95);
    final latencyLabel = item.reachable
        ? (item.latencyMs != null ? '${item.latencyMs}ms' : '在线')
        : '不可达';
    final tooltipText =
        '${item.name}（权重 ${item.priority}，0-9 越高越优先）\nID: ${item.idServer}${item.relayServer.isNotEmpty ? '\nRelay: ${item.relayServer}' : ''}\n状态: $latencyLabel';

    return Padding(
      padding: EdgeInsets.only(right: index == ctrl.profiles.length - 1 ? 0 : 6),
      child: Tooltip(
        message: tooltipText,
        child: InkWell(
          borderRadius: BorderRadius.circular(14),
          onTap: ctrl.isSwitching.value
              ? null
              : () async {
                  await ctrl.switchProfile(item.id);
                },
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 160),
            padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
            decoration: BoxDecoration(
              color: isActive
                  ? primary.withAlpha(isDark ? 65 : 30)
                  : (isDark
                      ? Colors.white.withAlpha(10)
                      : Colors.white.withAlpha(210)),
              borderRadius: BorderRadius.circular(14),
              border: Border.all(
                color: isActive
                    ? primary
                    : Theme.of(context).dividerColor.withAlpha(140),
                width: isActive ? 1.2 : 1.0,
              ),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Container(
                  width: 7,
                  height: 7,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: statusColor,
                  ),
                ),
                const SizedBox(width: 4),
                Container(
                  padding:
                      const EdgeInsets.symmetric(horizontal: 4, vertical: 0.5),
                  decoration: BoxDecoration(
                    color: isActive
                        ? primary.withAlpha(36)
                        : Theme.of(context).dividerColor.withAlpha(60),
                    borderRadius: BorderRadius.circular(4),
                  ),
                  child: Text(
                    'W${item.priority}',
                    style: TextStyle(
                      fontSize: 9.5,
                      fontWeight: FontWeight.w600,
                      color: isActive
                          ? primary
                          : Theme.of(context).textTheme.bodySmall?.color,
                    ),
                  ),
                ),
                const SizedBox(width: 4),
                Text(
                  item.name,
                  style: TextStyle(
                    fontSize: 12,
                    fontWeight: isActive ? FontWeight.w600 : FontWeight.normal,
                    color: isActive ? primary : null,
                  ),
                ),
                const SizedBox(width: 4),
                Text(
                  latencyLabel,
                  style: TextStyle(
                    fontSize: 10.5,
                    color: item.reachable
                        ? Theme.of(context).textTheme.bodySmall?.color
                        : statusColor,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _ServerProfilesConfigDialog extends StatefulWidget {
  const _ServerProfilesConfigDialog({Key? key}) : super(key: key);

  @override
  State<_ServerProfilesConfigDialog> createState() =>
      _ServerProfilesConfigDialogState();
}

class _ServerProfilesConfigDialogState
    extends State<_ServerProfilesConfigDialog> {
  final List<_EditableProfile> _items = [];
  bool _loading = true;
  bool _saving = false;
  bool _autoSwitch = true;
  int _probeTimeoutMs = 1800;
  int _cooldownSecs = 8;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final data = await ServerProfileController.instance.loadEditableConfig();
    if (!mounted) return;
    _autoSwitch = data['auto_switch_enabled'] != false;
    if (data['probe_timeout_ms'] is int) {
      _probeTimeoutMs = data['probe_timeout_ms'] as int;
    }
    if (data['failover_cooldown_secs'] is int) {
      _cooldownSecs = data['failover_cooldown_secs'] as int;
    }

    final rawList = data['profiles'];
    if (rawList is List && rawList.isNotEmpty) {
      for (int i = 0; i < rawList.length; i++) {
        final m = Map<String, dynamic>.from(rawList[i] as Map);
        final rawPriority = m['priority'] is int
            ? m['priority'] as int
            : int.tryParse('${m['priority'] ?? ''}') ?? 5;
        _items.add(_EditableProfile(
          id: (m['id'] ?? 'net${i + 1}').toString(),
          priority: rawPriority.clamp(0, 9),
          name: (m['name'] ?? '网络${i + 1}').toString(),
          idServer: (m['id_server'] ?? '').toString(),
          relayServer: (m['relay_server'] ?? '').toString(),
          key: (m['key'] ?? '').toString(),
          apiServer: (m['api_server'] ?? '').toString(),
        ));
      }
    } else {
      const defaultWeights = [9, 6, 3];
      for (int i = 0; i < 3; i++) {
        _items.add(_EditableProfile(
          id: 'net${i + 1}',
          name: '网络${i + 1}',
          priority: defaultWeights[i],
        ));
      }
    }

    setState(() {
      _loading = false;
    });
  }

  @override
  void dispose() {
    for (final item in _items) {
      item.dispose();
    }
    super.dispose();
  }

  void _addProfile() {
    final next = _items.length + 1;
    setState(() {
      _items.add(_EditableProfile(
        id: 'net$next',
        name: '网络$next',
        priority: 5,
      ));
    });
  }

  void _removeProfile(int index) {
    setState(() {
      final removed = _items.removeAt(index);
      removed.dispose();
    });
  }

  Future<void> _save() async {
    setState(() => _saving = true);
    try {
      final payload = {
        'auto_switch_enabled': _autoSwitch,
        'probe_timeout_ms': _probeTimeoutMs,
        'failover_cooldown_secs': _cooldownSecs,
        'profiles': _items
            .where((e) => e.idServerCtrl.text.trim().isNotEmpty)
            .map((e) => e.toJson())
            .toList(),
      };
      await ServerProfileController.instance.saveEditableConfig(payload);
      if (mounted) {
        Navigator.of(context).pop();
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.maybeOf(context)?.showSnackBar(
          SnackBar(content: Text('保存失败：$e')),
        );
      }
    } finally {
      if (mounted) {
        setState(() => _saving = false);
      }
    }
  }

  Future<void> _resetDefaults() async {
    setState(() => _saving = true);
    try {
      await ServerProfileController.instance.resetToBuiltinConfig();
      if (mounted) {
        Navigator.of(context).pop();
      }
    } finally {
      if (mounted) {
        setState(() => _saving = false);
      }
    }
  }

  String _weightLabel(int w) {
    if (w == 9) return '9 (最高)';
    if (w == 0) return '0 (最低)';
    return '$w';
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final isDark = theme.brightness == Brightness.dark;
    final screenWidth = MediaQuery.of(context).size.width;
    final dialogWidth = screenWidth > 720 ? 620.0 : screenWidth * 0.94;

    return AlertDialog(
      titlePadding: const EdgeInsets.fromLTRB(20, 16, 14, 8),
      contentPadding: const EdgeInsets.fromLTRB(20, 4, 20, 8),
      actionsPadding: const EdgeInsets.fromLTRB(16, 4, 16, 12),
      title: Row(
        children: [
          const Icon(Icons.hub_outlined, size: 20),
          const SizedBox(width: 8),
          const Expanded(
            child: Text(
              '多网络服务器配置（权重 0-9 越高越优先）',
              style: TextStyle(fontSize: 15.5, fontWeight: FontWeight.w600),
            ),
          ),
          IconButton(
            tooltip: '关闭',
            iconSize: 18,
            onPressed: _saving ? null : () => Navigator.of(context).pop(),
            icon: const Icon(Icons.close),
          ),
        ],
      ),
      content: SizedBox(
        width: dialogWidth,
        height: 440,
        child: _loading
            ? const Center(child: CircularProgressIndicator())
            : Column(
                children: [
                  Row(
                    children: [
                      Expanded(
                        child: Text(
                          '开启自动选路：按权重 0–9 从高到低选第一台可达服务器；高权重恢复且空闲时自动回切',
                          style: TextStyle(
                            fontSize: 12,
                            color: theme.textTheme.bodySmall?.color,
                          ),
                        ),
                      ),
                      Switch(
                        value: _autoSwitch,
                        onChanged: _saving
                            ? null
                            : (v) => setState(() => _autoSwitch = v),
                      ),
                    ],
                  ),
                  const Divider(height: 12),
                  Expanded(
                    child: ListView.builder(
                      itemCount: _items.length,
                      itemBuilder: (context, index) {
                        final item = _items[index];
                        final accent = _profileBadgeColor(index);
                        return Container(
                          margin: const EdgeInsets.only(bottom: 10),
                          padding: const EdgeInsets.all(12),
                          decoration: BoxDecoration(
                            color: isDark
                                ? Colors.white.withAlpha(10)
                                : Colors.black.withAlpha(6),
                            borderRadius: BorderRadius.circular(8),
                            border: Border.all(
                              color: theme.dividerColor.withAlpha(130),
                            ),
                          ),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Row(
                                children: [
                                  Container(
                                    padding: const EdgeInsets.symmetric(
                                        horizontal: 6, vertical: 2),
                                    decoration: BoxDecoration(
                                      color: accent.withAlpha(32),
                                      borderRadius: BorderRadius.circular(4),
                                    ),
                                    child: Text(
                                      '#${index + 1}',
                                      style: TextStyle(
                                        fontSize: 11,
                                        fontWeight: FontWeight.w600,
                                        color: accent,
                                      ),
                                    ),
                                  ),
                                  const SizedBox(width: 8),
                                  Expanded(
                                    flex: 3,
                                    child: TextField(
                                      controller: item.nameCtrl,
                                      style: const TextStyle(fontSize: 13),
                                      decoration: const InputDecoration(
                                        isDense: true,
                                        labelText: '线路名称',
                                        hintText: '例如：主线 / 备线1',
                                        border: OutlineInputBorder(),
                                      ),
                                    ),
                                  ),
                                  const SizedBox(width: 8),
                                  SizedBox(
                                    width: 118,
                                    child: DropdownButtonFormField<int>(
                                      value: item.priority.clamp(0, 9),
                                      isDense: true,
                                      decoration: const InputDecoration(
                                        isDense: true,
                                        labelText: '权重 (0-9)',
                                        contentPadding: EdgeInsets.symmetric(
                                            horizontal: 8, vertical: 9),
                                        border: OutlineInputBorder(),
                                      ),
                                      items: [
                                        for (int w = 9; w >= 0; w--)
                                          DropdownMenuItem<int>(
                                            value: w,
                                            child: Text(
                                              _weightLabel(w),
                                              style:
                                                  const TextStyle(fontSize: 12.5),
                                            ),
                                          ),
                                      ],
                                      onChanged: _saving
                                          ? null
                                          : (val) {
                                              if (val != null) {
                                                setState(() {
                                                  item.priority = val;
                                                });
                                              }
                                            },
                                    ),
                                  ),
                                  const SizedBox(width: 2),
                                  IconButton(
                                    tooltip: '删除此线路',
                                    iconSize: 18,
                                    onPressed: _saving
                                        ? null
                                        : () => _removeProfile(index),
                                    icon: const Icon(Icons.delete_outline),
                                  ),
                                ],
                              ),
                              const SizedBox(height: 8),
                              Row(
                                children: [
                                  Expanded(
                                    child: TextField(
                                      controller: item.idServerCtrl,
                                      style: const TextStyle(fontSize: 12.5),
                                      decoration: const InputDecoration(
                                        isDense: true,
                                        labelText: 'ID 服务器 *',
                                        hintText: 'IP或域名:21116',
                                        border: OutlineInputBorder(),
                                      ),
                                    ),
                                  ),
                                  const SizedBox(width: 8),
                                  Expanded(
                                    child: TextField(
                                      controller: item.relayServerCtrl,
                                      style: const TextStyle(fontSize: 12.5),
                                      decoration: const InputDecoration(
                                        isDense: true,
                                        labelText: '中继服务器 (Relay)',
                                        hintText: '可选，如 IP:21117',
                                        border: OutlineInputBorder(),
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                              const SizedBox(height: 8),
                              Row(
                                children: [
                                  Expanded(
                                    flex: 3,
                                    child: TextField(
                                      controller: item.keyCtrl,
                                      obscureText: item.obscureKey,
                                      style: const TextStyle(fontSize: 12.5),
                                      decoration: InputDecoration(
                                        isDense: true,
                                        labelText: 'Key（公钥）',
                                        hintText: '服务端 id_ed25519.pub',
                                        border: const OutlineInputBorder(),
                                        suffixIcon: IconButton(
                                          iconSize: 16,
                                          onPressed: () {
                                            setState(() {
                                              item.obscureKey =
                                                  !item.obscureKey;
                                            });
                                          },
                                          icon: Icon(
                                            item.obscureKey
                                                ? Icons.visibility_outlined
                                                : Icons.visibility_off_outlined,
                                          ),
                                        ),
                                      ),
                                    ),
                                  ),
                                  const SizedBox(width: 8),
                                  Expanded(
                                    flex: 2,
                                    child: TextField(
                                      controller: item.apiServerCtrl,
                                      style: const TextStyle(fontSize: 12.5),
                                      decoration: const InputDecoration(
                                        isDense: true,
                                        labelText: 'API 服务器',
                                        hintText: '可选，留空即可',
                                        border: OutlineInputBorder(),
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                            ],
                          ),
                        );
                      },
                    ),
                  ),
                  Align(
                    alignment: Alignment.centerLeft,
                    child: TextButton.icon(
                      onPressed: _saving ? null : _addProfile,
                      icon: const Icon(Icons.add, size: 16),
                      label:
                          const Text('添加服务器线路', style: TextStyle(fontSize: 12.5)),
                    ),
                  ),
                ],
              ),
      ),
      actions: [
        TextButton(
          onPressed: _saving ? null : _resetDefaults,
          child: const Text('恢复内置默认'),
        ),
        const SizedBox(width: 8),
        TextButton(
          onPressed: _saving ? null : () => Navigator.of(context).pop(),
          child: const Text('取消'),
        ),
        ElevatedButton.icon(
          onPressed: _saving ? null : _save,
          icon: _saving
              ? const SizedBox(
                  width: 14,
                  height: 14,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Icon(Icons.check, size: 16),
          label: const Text('保存并按权重选路'),
        ),
      ],
    );
  }
}

class ServerProfileBadge extends StatelessWidget {
  final String peerId;

  const ServerProfileBadge({Key? key, required this.peerId}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    if (isWeb) return const SizedBox.shrink();
    final ctrl = ServerProfileController.instance;

    return Obx(() {
      if (ctrl.peerTagVersion.value < 0 || ctrl.profiles.isEmpty) {
        return const SizedBox.shrink();
      }

      final profileId = ctrl.getPeerProfileId(peerId);
      if (profileId.isEmpty) return const SizedBox.shrink();
      final idx = ctrl.indexOfId(profileId);
      if (idx < 0) return const SizedBox.shrink();
      final profile = ctrl.profiles[idx];
      final color = _profileBadgeColor(idx);

      return PopupMenuButton<String>(
        tooltip: '所属网络：${profile.name}（权重 ${profile.priority}，点击可修改设备绑定线路）',
        padding: EdgeInsets.zero,
        onSelected: (value) {
          ctrl.setPeerProfileId(peerId, value == '__clear__' ? '' : value);
        },
        itemBuilder: (_) => [
          for (final p in ctrl.profiles)
            PopupMenuItem<String>(
              value: p.id,
              height: 34,
              child: Row(
                children: [
                  Icon(
                    p.id == profileId
                        ? Icons.radio_button_checked
                        : Icons.radio_button_unchecked,
                    size: 14,
                  ),
                  const SizedBox(width: 6),
                  Text('W${p.priority} ${p.name}',
                      style: const TextStyle(fontSize: 13)),
                ],
              ),
            ),
          const PopupMenuDivider(height: 6),
          const PopupMenuItem<String>(
            value: '__clear__',
            height: 32,
            child: Text('清除线路绑定', style: TextStyle(fontSize: 12)),
          ),
        ],
        child: Container(
          margin: const EdgeInsets.only(left: 4),
          padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
          decoration: BoxDecoration(
            color: color.withAlpha(28),
            borderRadius: BorderRadius.circular(4),
            border: Border.all(color: color.withAlpha(110), width: 0.7),
          ),
          child: Text(
            profile.name,
            style: TextStyle(
              fontSize: 10,
              color: color,
              fontWeight: FontWeight.w500,
            ),
          ),
        ),
      );
    });
  }
}
