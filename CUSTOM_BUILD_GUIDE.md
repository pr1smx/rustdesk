# RustDesk 三网隔离自定义客户端使用与发布指南

本项目基于官方 `rustdesk/rustdesk` 做了极简、低冲突的模块化解耦改造，服务端（`hbbs` / `hbbr`）无需做任何改动。

## 核心新增能力

1. **三套独立服务器档案（`custom_servers.json` + `src/server_profiles.rs`）**
   - 编译时自动内置（支持通过 GitHub Secret `CUSTOM_SERVERS_JSON` 注入，公开仓库也不泄露服务器 IP 和 Key）。
   - 运行时支持同目录或配置目录下的 `servers.json` 热覆盖，换 IP 无需重新发包。
2. **后台服务自动探活切服（`src/rendezvous_mediator.rs`）**
   - 首次启动若未配置服务器，自动并发探测 3 台 `hbbs`（21116 端口），优先连上当前网络唯一可达的那台。
   - 断线后若当前线路不可达而另一台可达，自动无感切服并重连（带防抖冷却）。
   - 全员分发同一份安装包即可，装在哪个隔离网络就自动连哪台服务器。
3. **首页一键切换条 & 设备所属线路绑定（`flutter/lib/common/widgets/server_profile_bar.dart`）**
   - 主界面顶部实时展示 3 条线路的通断状态和延迟（ms），点击 1 秒切换，支持开/关自动切服与手动刷新探测。
   - 每台设备自动记忆所属线路并显示彩色角标（点击角标可修改/清除绑定），双击连接其他线路设备时自动先切服再连接。
4. **指向自己 GitHub 仓库的官方级加密自动更新（`src/custom_update.rs`）**
   - 通过 `CUSTOM_UPDATE_GITHUB_REPO` 与 `CUSTOM_UPDATE_ED25519_PUBLIC_KEY` 在编译期绑定到你的 GitHub 仓库。
   - 完整保留 RustDesk 官方 Ed25519 签名 + SHA256 校验与后台静默更新能力。
5. **自动同步上游主线 & 自动编译发布（`.github/workflows/`）**
   - `auto-sync-upstream.yml`：每日自动拉取 `rustdesk/rustdesk` 最新稳定版（或 `master`）；无冲突则自动合并、打 Tag 并触发构建发布；若有冲突则自动中止合并并创建 GitHub Issue 提醒。
   - `custom-release.yml`：自动编译四端安装包并统一发布到你的 GitHub Releases：
     - **Windows**：x86_64 便携自解压 `.exe` + `.msi`（接入 Ed25519 自动更新）
     - **macOS**：Apple Silicon (`aarch64`) + Intel (`x86_64`) `.dmg`（接入 Ed25519 自动更新）
     - **Android**：`aarch64` (arm64-v8a) + `armv7` (armeabi-v7a) `.apk`（应用内自动提示跳转到你的 GitHub Release 下载新版）
     - **Linux**：x86_64 `.deb` + `.rpm` + `.AppImage`

---

## 第一步：填写你的 3 台服务器信息

方式 A（推荐，适合公开仓库，不泄露 IP/Key）：
在 GitHub 仓库 `Settings -> Secrets and variables -> Actions -> Secrets` 新增：
- Name: `CUSTOM_SERVERS_JSON`
- Value:
```json
{
  "auto_switch_enabled": true,
  "probe_timeout_ms": 1800,
  "failover_cooldown_secs": 8,
  "profiles": [
    {
      "id": "net1",
      "name": "网络A",
      "id_server": "1.1.1.1:21116",
      "relay_server": "1.1.1.1:21117",
      "api_server": "",
      "key": "服务器A的公钥"
    },
    {
      "id": "net2",
      "name": "网络B",
      "id_server": "2.2.2.2:21116",
      "relay_server": "2.2.2.2:21117",
      "api_server": "",
      "key": "服务器B的公钥"
    },
    {
      "id": "net3",
      "name": "网络C",
      "id_server": "3.3.3.3:21116",
      "relay_server": "3.3.3.3:21117",
      "api_server": "",
      "key": "服务器C的公钥"
    }
  ]
}
```

方式 B（私有仓库或本地编译）：直接修改根目录的 `custom_servers.json`。

---

## 第二步：生成自动更新 Ed25519 签名密钥

```bash
python scripts/setup_custom_release_keys.py
```

把输出的两项填入你的 GitHub 仓库 `Settings -> Secrets and variables -> Actions`：
1. **Secrets** 新增 `RUSTDESK_UPDATE_ED25519_SEED`（私钥种子，妥善保密）
2. **Variables** 新增 `RUSTDESK_UPDATE_ED25519_PUBLIC_KEY`（公钥，编译时自动写入客户端）
3. 可选 **Variables** 新增 `UPSTREAM_SYNC_MODE`：`latest-tag`（默认，只跟进官方正式版）或 `master`（跟进主线开发版）

同时在 `Settings -> Actions -> General -> Workflow permissions` 确保勾选 **Read and write permissions**。

---

## 第三步：推送到你的 GitHub 并首次发版

```bash
git remote rename origin upstream
git remote add origin https://github.com/<你的用户名>/<你的仓库名>.git
git push -u origin master
# 推送首个版本 Tag 触发自动编译与发布：
git tag v1.5.5
git push origin v1.5.5
```

之后客户端即可自动检测你的 GitHub Releases 新版本并一键/自动升级。
