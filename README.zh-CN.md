# TelePulse OSS

[English](README.md) · **简体中文** · [日本語](README.ja.md) · **[作品集](https://crazysop.github.io/projects/telepulse-oss/?lang=zh-CN)**

<a href="https://crazysop.github.io/projects/telepulse-oss/?lang=zh-CN"><img align="right" src=".github/rootseeker.png" width="80" alt="TelePulse OSS"></a>

`仅源码` · Rust · Tauri 2 · React

**在桌面管理本地视频，通过本机 HTTP 服务串流 Telegram 媒体。**

本地可批量导入，按时长或大小排序。在线提取每天限两个不同视频，最高 1080p。

[工作台截图](docs/screenshots/01-workbench.png)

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
      <sub><b>欢迎工作台</b> — 自动识别 Telegram、B站、YouTube、X、TikTok 等 32+ 站点</sub>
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

## 最新更新

- **UI 3.0 静奢双轨排版、真液态玻璃空间抽屉与一键迁入未完成传输**：离线内嵌 `Geist Variable` / `Geist Mono Variable`（`.woff2`）可变字体与五级光学字阶，优化零孤字双行文案、零滚动 3 列 Bento 欢迎舞台与 RTL 安全滑动 `Lens Tabs`；升级 Portal 隔离的真液态玻璃抽屉（`GlassDrawer` + `useDrawerPresence` 按需挂载、非模态悬浮详情面板、背景空间后退与老板键 0ms 瞬时回收），并将传输队列中的暂停/失败任务置顶展示。历史归档页支持**整条点击「上次有 N 个未完成传输」一键仅迁入「本次内容」并自动切换**（不自动开始下载，卡片悬停亦可一键调入），严格保留最高 1080P 与每日 2 个独立视频硬限额。
- **冷启动零暴露会话隔离、磨砂历史抽屉与国内外平台分层**：启动默认进入纯净「本次内容」视图，隐藏往期标题、缩略图、数量及待恢复任务详情；新增磨砂玻璃 `HistoryDrawer`（支持分页加载、展开网格保留筛选条件与一键调入本次会话），左侧栏/空状态/Cookies 保险箱统一按「国内平台 · 直连 / 海外平台 · 代理」分层并保持 Telegram 独立统计；完善老板键全局状态收敛与阅后即焚缩略图防悬停解模糊保护（严格保留 1080P 与每日 2 个独立视频硬限额）。
- **UI 2.5 静奢高级感与双主题（`Silver Noir` / `Paper Zinc`）**：落地静奢双主题设计变量，包含 `Silver Noir` 深色曜石锌灰壳层、`Paper Zinc` 浅色纸白壳层、跟随系统主题、`Nordic Fjord` / `Obsidian Pine` 矿物强调色、反相高对比主按钮、浮层液态玻璃 `TransferQueueDrawer`、rAF 节流指针高光边框（遵循减动画/减透明度偏好）以及隐私模式与全局老板键（`Alt+Q`）。
- **加密多账号 Telegram 会话保险箱与分平台 Cookies 隔离**：新增 DPAPI 加密保护的多账号槽位与一键切换，全面补齐账号代次（epoch）缓存/取消/进度隔离、严格校验的浏览器 Profile 参数（`--cookies-from-browser BROWSER:PROFILE`）、fail-closed 分平台 `cookies.txt` 隔离，并将站点覆盖扩展至 **32+**（严格保留网页最高 1080P 与每日 2 个独立视频硬限额）。
- **可自由拖放的群聊嗅探器与自适应比例浮窗播放器**：重构群组视频嗅探窗口（`ChatBrowserModal`）与流式播放器（`StreamPlayer`）为非阻塞可拖拽、可调尺寸、可折叠/关闭的双层悬浮窗，预览窗口按视频真实宽高比自动适配视口并常驻可拖动进度条。
- **Telegram 评论链接解析、MTProto 自动自愈与异步脱敏日志**：支持 `?comment=` 与 `?single` 评论区视频解析、`SenderPoolRunner` 掉线重连与离线本地分片直读、严格断点清单/分片校验，以及按条异步脱敏落盘的解析诊断日志（`diag_log`）。
- **整批一键下载与完整媒体删除交互**：支持多选/解析结果一键「全部下载」，并为媒体卡片、详情面板和批次栏补充右键菜单、可见删除按钮与 `Delete` 快捷键，删除时联动取消并清理关联后台任务。
- **前端虚拟化/分包与安全进程加固**：接入 Vite 分包、`React.lazy` 懒加载与虚拟列表（`VirtualMediaGrid`），完善 Windows 挂起进程先绑定 Job Object（`proc_guard`）、CSPRNG 每日配额密钥及持久化 URL 别名映射。
- **媒体列表刷新与本地删除同步**：新增工作台手动「刷新」按钮及启动/窗口重新聚焦时的本地文件元信息校验（`check_local_files_meta_cmd`），自动清理硬盘中已删除的本地导入条目、将本地文件已被删除的远程任务状态还原为「未下载」，并在启动时正确恢复已登记本地视频路径。
- **批量本地导入与多维排序**：支持多选导入本地视频（`pick_local_videos_cmd`）、新增「本地」筛选标签与卡片直接播放/打开文件夹入口，支持按文件日期、文件大小、分辨率、视频时长与最近添加排序并切换升降序。
- **Windows 资源管理器精准定位**：改用 Win32 `ILCreateFromPathW` + `SHOpenFolderAndSelectItems`（附带规范化 `/select,"..."` 回退），修复路径含空格、逗号、中文字符或 `\\?\` 前缀时跳转错误目录的问题。
- **大文件寻址与界面/进程优化**：开放式本地 HTTP `206` Range 单次响应封顶 `8 MB` 以加快拖放定位；配置 WebView2 精简启动参数控制渲染与缓存占用；全面修复 `Segmented`、`Modal`、`ProxyPicker` 与设置项在窄屏下的溢出与横向滚动条问题。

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

---

> **共同参与。** 本项目由 ChatGPT、Grok Build、Devin 与 Antigravity 共同参与完成。维护者设定目标、审阅结果，并决定最终取舍。这是独立项目，并非 OpenAI、xAI、Cognition 或 Google 的官方产品。

---

[← RootSeeker · 全部作品](https://github.com/xialuyu5-oss/xialuyu5-oss/blob/main/README.zh-CN.md)
