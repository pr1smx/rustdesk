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
  final String idServer;
  final String relayServer;
  final bool reachable;
  final int? latencyMs;
  final bool active;

  const ServerProfileItem({
    required this.id,
    required this.name,
    required this.idServer,
    required this.relayServer,
    required this.reachable,
    required this.latencyMs,
    required this.active,
  });

  factory ServerProfileItem.fromJson(Map<String, dynamic> json) {
    return ServerProfileItem(
      id: (json['id'] ?? '').toString(),
      name: (json['name'] ?? '').toString(),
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
      }
    } catch (e) {
      debugPrint('Failed to load server profiles status: $e');
    } finally {
      if (forceProbe) {
        isProbing.value = false;
      }
    }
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
      if (ctrl.profiles.isEmpty) {
        return const SizedBox.shrink();
      }
      final theme = Theme.of(context);
      final isDark = theme.brightness == Brightness.dark;
      final primary = theme.colorScheme.primary;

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
                  ? '断线自动切换可达线路：已开启（点击关闭）'
                  : '断线自动切换可达线路：已关闭（点击开启）',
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
        '${item.name}\nID: ${item.idServer}${item.relayServer.isNotEmpty ? '\nRelay: ${item.relayServer}' : ''}\n状态: $latencyLabel';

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
                const SizedBox(width: 5),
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

class ServerProfileBadge extends StatelessWidget {
  final String peerId;

  const ServerProfileBadge({Key? key, required this.peerId}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    if (isWeb) return const SizedBox.shrink();
    final ctrl = ServerProfileController.instance;

    return Obx(() {
      // Subscribe to profiles list and tag updates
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
        tooltip: '所属网络：${profile.name}（点击可修改设备绑定线路）',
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
                  Text(p.name, style: const TextStyle(fontSize: 13)),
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
