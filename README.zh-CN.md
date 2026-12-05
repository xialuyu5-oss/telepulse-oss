# TelePulse OSS

[English](README.md) | **简体中文** | [日本語](README.ja.md)

> **共同参与。** 本项目由 ChatGPT、Grok Build、Devin 与 Antigravity 共同参与完成。维护者设定目标、审阅结果，并决定最终取舍。这是独立项目，并非 OpenAI、xAI、Cognition 或 Google 的官方产品。

## 界面预览

![TelePulse OSS 工作台与 1080P 解析下载面板](docs/screenshots/01-workbench.png)

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/02-downloads.png" alt="多线程下载管理与分片断点位图" /><br />
      <sub><b>下载管理</b> — 实时速率曲线与 512 KB <code>.resume.json</code> 真实分片位图</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/03-quota-vault.png" alt="每日 2 视频本地加密配额保险箱" /><br />
      <sub><b>加密配额</b> — 每日固定 2 个独立视频，AES-256-GCM + DPAPI 防篡改保护</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/04-welcome.png" alt="欢迎页与多平台快速开始" /><br />
      <sub><b>欢迎工作台</b> — 自动识别 Telegram、B站、YouTube、X、TikTok 等 27+ 站点</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/images/telepulse-map.jpg" alt="TelePulse OSS 架构总览图" /><br />
      <sub><b>架构总览</b> — MTProto、每日 2 视频加密仓、环回 HTTP 206 与 1080P 上限</sub>
    </td>
  </tr>
</table>

![四道硬限制：加密会话、每天两个视频、本机 HTTP 206、1080P 上限](docs/diagrams/pipeline.svg)

## 一览

| 阶段 | 负责部分 | 硬限制 |
| --- | --- | --- |
| 登录与拉取 | `core-telegram` | 会话在本机加密保存 |
| 按日记账 | `daily_quota` | 每天 2 个独立视频，篡改即锁定 |
| 边下边播 | `core-stream-bridge` | 只在本机回环提供 HTTP 206 |
| 其他平台 | `multi_platform` | 最高 1080P，不提供 4K 或纯音频 |

**TelePulse OSS** 是纯 Rust 驱动的开源精简版 Telegram & 多平台视频解析/下载/流播放桌面客户端（Tauri v2 + React）。

相比商业版，**TelePulse OSS** 移除了全部付费会员、兑换码、订单支付、云端代解析节点、4K/无损音频通道、AI 字幕文案提取、多段视频剪辑导出与局域网快传模块，专注提供简洁稳定的核心体验，并内置**每日最多 2 个独立视频**的本地高强度加密配额限制（清晰度上限 1080P）。

---

## 核心特性

- **纯 Rust MTProto 官方协议客户端 (`core-telegram` / `grammers`)**
  - 支持扫码登录、手机号验证码与 2FA 两步验证；
  - 凭据 (`credentials.json`) 与会话密钥 (`mtproto_session.json`) 在 Windows 下经 DPAPI 加密保护落盘；
  - 支持解析公开频道、已加入私密群组 (`t.me/c/...`)、个人收藏夹 (`Saved Messages`) 及群内视频扫描；
  - 多独立 SenderPool 并发分片下载，支持 `.resume.json` 断点续传位图。
- **127.0.0.1 HTTP 206 环回流媒体桥 (`core-stream-bridge` + `local_media`)**
  - 按需从内存池 (`BoundedSlabPool`) 或已下载 `.part` 文件提供 `206 Partial Content` 边下边播，支持系统原生 `<video>` 与外部播放器 (PotPlayer / VLC / MPV)。
- **多平台 1080P 提取 (`multi_platform`)**
  - 集成直链 (`.mp4/.mov/.webm/.m3u8`) 与本机 `yt-dlp` 调用，强制限制最高输出清晰度为 **1080P**（不支持 4K / 纯音频直取）。
- **每日 2 个独立视频硬限额加密保险箱 (`daily_quota`)**
  - 限额常量 `DAILY_VIDEO_LIMIT = 2` 硬编码在二进制逻辑中，不接受任何环境变量、命令行或 UI 设置覆盖；
  - **按独立视频去重计数**：同一视频在同一天内多次解析、试播或下载仅占用 1 个名额；播放列表若超出剩余名额将自动截断至可消费上限；本机导入视频及已下载完成的本地文件离线播放不计数；
  - **单位置高强度加密存储**（无 Windows 注册表残留）：
    - Windows：`%LOCALAPPDATA%\.tp_oss_vault\q02.bin`（目录与文件均附加 `FILE_ATTRIBUTE_HIDDEN` 隐藏属性）
    - Unix / macOS：`$XDG_DATA_HOME/.tp_oss_vault/q02.bin`（`0o700` / `0o600` 权限）
    - 加密结构：内部记录附加 `HMAC-SHA256` 签名 → `AES-256-GCM` 认证加密 (`aws-lc-rs`) → 外层由 `Windows DPAPI` 绑定当前用户/主机保护，并持跨进程独占文件锁读写；
  - **日界与防绕过机制**：按固定 `UTC+8` 00:00 自动重置；内建单调时间戳水位与跨日回拨检测，文件篡改/截断严格 **fail-closed** 锁定。
- **多语言界面**：内置 21 种语言与 RTL 布局支持。

---

## 目录结构

```text
telepulse-oss/
├── Cargo.toml                  # 7-crate 精简 Rust 工作区
├── LICENSE                     # MIT 开源协议
├── THIRD_PARTY_LICENSES.md     # 第三方宽松许可证审计清单
├── crates/
│   ├── core-ports/             # 领域契约、DPAPI/原子写持久化、进程树看门狗
│   ├── core-memory/            # 有界 Slab 内存池与 LRU 淘汰
│   ├── core-bus/               # 有界背压事件总线与动态并发信号量
│   ├── core-telegram/          # 纯 Rust MTProto 会话、解析与并发分片下载器
│   ├── core-stream-bridge/     # 127.0.0.1 随机端口 HTTP 206 流服务
│   ├── ffi-bridge/             # 统一运行时门面
│   └── telepulse-tauri/        # Tauri v2 后端：每日 2 次加密保险箱 + 1080P 解析/下载/缓存清理
├── frontend/                   # React 19 + TypeScript + Tailwind v4 + Vite 桌面 UI
└── scripts/
    └── verify-oss.ps1          # 一键编译、测试、Clippy 与商业代码清洁度校验脚本
```

---

## 本地构建与验证

### 前置依赖

- Rust Stable (Edition 2021 / Cargo)
- Node.js 20+ 与 npm
- Windows 10/11（WebView2，或对应平台 Tauri 2 构建依赖）

### 构建前端并运行全量验证

```powershell
cd frontend
npm ci
npm run build
cd ..
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-oss.ps1
```

如果使用国内镜像与离线 Cargo 缓存，可附加参数：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-oss.ps1 -CargoMirrorRsproxy -Offline
```

---

## License

本项目依据 [MIT License](LICENSE) 发布。
