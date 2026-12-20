# TelePulse OSS 第三方开源许可审计清单 (Permissive Licenses Only)

TelePulse OSS 本体采用 **MIT License** 开源，核心 Rust 工作区与前端依赖均严格选用非传染性宽松开源协议（MIT / Apache-2.0 / BSD / ISC / Unicode-3.0）。

## 核心架构与许可证摘要

| 组件 | 用途 | 许可证 |
| --- | --- | --- |
| `grammers-*` (Pure Rust MTProto) | Telegram 原生协议连接、扫码/验证码/2FA 登录与媒体分片拉取 | MIT OR Apache-2.0 |
| `tauri` / `wry` / `tao` | 桌面应用框架与系统 WebView 宿主 | Apache-2.0 OR MIT |
| `tokio` / `tower-http` / `axum` / `hyper` | 异步运行时与 `127.0.0.1` HTTP 206 Range 环回流媒体桥接 | MIT |
| `reqwest` / `rustls` | HTTP/TLS 网络传输 | MIT OR Apache-2.0 |
| `aws-lc-rs` | 本地加密配额保险箱 (`AES-256-GCM` / `HMAC-SHA256` / `SHA-256`) | ISC AND (Apache-2.0 OR ISC) AND OpenSSL |
| `serde` / `serde_json` | 结构化配置、状态持久化与 IPC 序列化 | MIT OR Apache-2.0 |
| `dirs` | 跨平台系统本地应用数据目录定位 | MIT OR Apache-2.0 |
| `tracing` / `tracing-subscriber` | 结构化诊断日志 | MIT |
| `react` / `react-dom` / `vite` | 前端 UI 渲染与构建工具链 | MIT |
| `lucide-react` | 前端矢量图标库 | ISC |
| `tailwindcss` | 前端原子化样式框架 | MIT |
| `@fontsource-variable/geist` / `@fontsource-variable/geist-mono` | 离线内嵌拉丁/等宽可变 `.woff2` 字体（UI 3.0 双轨排版） | SIL OFL 1.1 / MIT |

## 外部 CLI 工具说明（非静态/动态链接）

- **`ffmpeg`（可选）**：仅通过独立子进程 CLI 调用用于提取单帧封面图，未静态或动态链接任何 GPL/LGPL 代码库。
- **`yt-dlp`（可选）**：仅在用户触发外部多平台链接解析或下载时作为独立外部 CLI 进程按需调用。
