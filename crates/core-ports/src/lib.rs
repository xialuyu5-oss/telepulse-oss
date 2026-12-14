//! `core-ports`: TelePulse 核心领域模型、Telegram 链接解析器、合规守卫与六边形扩展端口契约。
//!
//! 本模块不依赖任何具体的网络库或第三方 SDK，确保高内聚、低耦合与 100% 单元测试可验证性。

use async_trait::async_trait;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

pub mod fs_persist;
pub mod proc_guard;

/// 全局统一媒体唯一标识（如 `tg:chat_-100198273645:msg_889:file_42`）
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MediaId(pub String);

impl MediaId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 终端交互形态枚举（驱动内存水位与 UI 交互策略）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientFormFactor {
    /// Windows / Linux 桌面键鼠三栏工作台
    DesktopMouse,
    /// Android / iOS 触屏单手与滑动手势终端
    MobileTouch,
    /// Android TV / 智能电视盒子 10英尺遥控器五向焦点终端
    AndroidTvRemote,
}

/// Telegram 官方支持的所有视频消息链接形态
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TelegramLink {
    /// 公开频道/公开群视频：`https://t.me/<username>/<message_id>` 或 `t.me/s/<username>/<message_id>`
    PublicPost {
        username: String,
        message_id: i64,
        comment_id: Option<i64>,
    },
    /// 私密超级群/私密频道视频：`https://t.me/c/<internal_id>/<message_id>`
    /// 对应 TDLib `chat_id = -100<internal_id>`
    PrivatePost {
        internal_chat_id: i64,
        tdlib_chat_id: i64,
        topic_id: Option<i64>,
        message_id: i64,
        #[serde(default)]
        comment_id: Option<i64>,
    },
    /// 本人「收藏夹 (Saved Messages)」云同步源（专为 TV 端免输链接与跨端接力设计）
    SavedMessages { limit: usize },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LinkParseError {
    #[error("输入为空")]
    EmptyInput,
    #[error("非受支持的链接协议或域名（当前版本仅支持官方 Telegram 链接 t.me / tg://）")]
    UnsupportedDomain,
    #[error("Telegram 链接缺少有效的频道名或消息 ID: {0}")]
    MalformedPath(String),
    #[error("消息或群组 ID 必须为正整数: {0}")]
    InvalidNumericId(String),
}

impl TelegramLink {
    /// 解析任意合法的 Telegram 公开链接、私密群链接、话题群链接或 `tg://` 深链
    pub fn parse(raw: &str) -> Result<Self, LinkParseError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(LinkParseError::EmptyInput);
        }

        if trimmed.eq_ignore_ascii_case("tg://saved") || trimmed.eq_ignore_ascii_case("saved") {
            return Ok(Self::SavedMessages { limit: 50 });
        }

        // 处理 tg:// 深链协议
        if let Some(rest) = trimmed.strip_prefix("tg://") {
            return Self::parse_tg_scheme(rest);
        }

        // 剥离 http(s):// 与域名
        let without_scheme = trimmed
            .strip_prefix("https://")
            .or_else(|| trimmed.strip_prefix("http://"))
            .unwrap_or(trimmed);
        let without_www = without_scheme
            .strip_prefix("www.")
            .unwrap_or(without_scheme);

        let path_and_query = without_www
            .strip_prefix("t.me/")
            .or_else(|| without_www.strip_prefix("telegram.me/"))
            .or_else(|| without_www.strip_prefix("telegram.dog/"))
            .ok_or(LinkParseError::UnsupportedDomain)?;

        let without_frag = path_and_query.split('#').next().unwrap_or(path_and_query);
        let (path_part, query_part) = match without_frag.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (without_frag, None),
        };

        let comment_id = Self::extract_query_comment_i64(query_part)?;

        let segments: Vec<&str> = path_part
            .split('/')
            .filter(|seg| !seg.is_empty())
            .collect();

        match segments.as_slice() {
            // https://t.me/s/<username>/<msg_id>
            ["s", username, msg_str] => {
                Self::validate_username(username)?;
                let message_id = Self::parse_positive_msg_i64(msg_str)?;
                Ok(Self::PublicPost {
                    username: (*username).to_string(),
                    message_id,
                    comment_id,
                })
            }
            // https://t.me/c/<internal_id>/<msg_id>
            ["c", chat_str, msg_str] => {
                let internal_chat_id = Self::parse_positive_i64(chat_str)?;
                let message_id = Self::parse_positive_msg_i64(msg_str)?;
                let tdlib_chat_id = Self::to_tdlib_supergroup_id(internal_chat_id)?;
                Ok(Self::PrivatePost {
                    internal_chat_id,
                    tdlib_chat_id,
                    topic_id: None,
                    message_id,
                    comment_id,
                })
            }
            // https://t.me/c/<internal_id>/<topic_id>/<msg_id> (话题超级群)
            ["c", chat_str, topic_str, msg_str] => {
                let internal_chat_id = Self::parse_positive_i64(chat_str)?;
                let topic_id = Self::parse_positive_msg_i64(topic_str)?;
                let message_id = Self::parse_positive_msg_i64(msg_str)?;
                let tdlib_chat_id = Self::to_tdlib_supergroup_id(internal_chat_id)?;
                Ok(Self::PrivatePost {
                    internal_chat_id,
                    tdlib_chat_id,
                    topic_id: Some(topic_id),
                    message_id,
                    comment_id,
                })
            }
            // https://t.me/<username>/<msg_id>
            [username, msg_str] if *username != "c" && *username != "s" => {
                Self::validate_username(username)?;
                let message_id = Self::parse_positive_msg_i64(msg_str)?;
                Ok(Self::PublicPost {
                    username: (*username).to_string(),
                    message_id,
                    comment_id,
                })
            }
            _ => Err(LinkParseError::MalformedPath(trimmed.to_string())),
        }
    }

    /// 是否必须依赖本人有效登录态才可解析（私密群聊与收藏夹必须登录）
    pub fn requires_authenticated_session(&self) -> bool {
        matches!(self, Self::PrivatePost { .. } | Self::SavedMessages { .. })
    }

    /// 判断原始链接查询串是否显式携带 `?single`（单媒体定位标记）
    pub fn is_single_query(raw: &str) -> bool {
        let without_frag = raw.trim().split('#').next().unwrap_or("");
        let Some((_, query)) = without_frag.split_once('?') else {
            return false;
        };
        query.split('&').any(|pair| {
            let p = pair.trim();
            p.eq_ignore_ascii_case("single")
                || p.eq_ignore_ascii_case("single=1")
                || p.eq_ignore_ascii_case("single=true")
        })
    }

    fn parse_tg_scheme(rest: &str) -> Result<Self, LinkParseError> {
        let (action, raw_query) = rest
            .split_once('?')
            .ok_or_else(|| LinkParseError::MalformedPath(format!("tg://{rest}")))?;
        let query = raw_query.split('#').next().unwrap_or(raw_query);

        match action {
            "resolve" => {
                let domain = Self::extract_query_str(query, "domain")
                    .ok_or_else(|| LinkParseError::MalformedPath(rest.to_string()))?;
                Self::validate_username(domain)?;
                let post = Self::extract_query_msg_i64(query, "post")?
                    .ok_or_else(|| LinkParseError::MalformedPath(rest.to_string()))?;
                let comment_id = Self::extract_query_comment_i64(Some(query))?;
                Ok(Self::PublicPost {
                    username: domain.to_string(),
                    message_id: post,
                    comment_id,
                })
            }
            "privatepost" => {
                let internal_chat_id = Self::extract_query_i64(query, "channel")
                    .ok_or_else(|| LinkParseError::MalformedPath(rest.to_string()))?;
                let post = Self::extract_query_msg_i64(query, "post")?
                    .ok_or_else(|| LinkParseError::MalformedPath(rest.to_string()))?;
                let topic_id = Self::extract_query_msg_i64(query, "thread")?;
                let comment_id = Self::extract_query_comment_i64(Some(query))?;
                let tdlib_chat_id = Self::to_tdlib_supergroup_id(internal_chat_id)?;
                Ok(Self::PrivatePost {
                    internal_chat_id,
                    tdlib_chat_id,
                    topic_id,
                    message_id: post,
                    comment_id,
                })
            }
            _ => Err(LinkParseError::UnsupportedDomain),
        }
    }

    fn validate_username(u: &str) -> Result<(), LinkParseError> {
        if u.len() < 4
            || !u
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(LinkParseError::MalformedPath(u.to_string()));
        }
        Ok(())
    }

    fn parse_positive_i64(s: &str) -> Result<i64, LinkParseError> {
        // 支持裁剪末尾锚点 #
        let clean = s.split('#').next().unwrap_or(s);
        let val = clean
            .parse::<i64>()
            .map_err(|_| LinkParseError::InvalidNumericId(s.to_string()))?;
        if val <= 0 {
            return Err(LinkParseError::InvalidNumericId(s.to_string()));
        }
        Ok(val)
    }

    fn parse_positive_msg_i64(s: &str) -> Result<i64, LinkParseError> {
        let val = Self::parse_positive_i64(s)?;
        if i32::try_from(val).is_err() {
            return Err(LinkParseError::InvalidNumericId(s.to_string()));
        }
        Ok(val)
    }

    fn to_tdlib_supergroup_id(internal_id: i64) -> Result<i64, LinkParseError> {
        format!("-100{internal_id}")
            .parse::<i64>()
            .map_err(|_| LinkParseError::InvalidNumericId(internal_id.to_string()))
    }

    fn extract_query_str<'a>(query: &'a str, key: &str) -> Option<&'a str> {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == key && !v.is_empty() {
                    return Some(v);
                }
            }
        }
        None
    }

    fn extract_query_i64(query: &str, key: &str) -> Option<i64> {
        Self::extract_query_str(query, key)
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|&n| n > 0)
    }

    fn extract_query_msg_i64(query: &str, key: &str) -> Result<Option<i64>, LinkParseError> {
        let Some(raw) = Self::extract_query_str(query, key) else {
            return Ok(None);
        };
        let val = raw
            .parse::<i64>()
            .map_err(|_| LinkParseError::InvalidNumericId(raw.to_string()))?;
        if val <= 0 || i32::try_from(val).is_err() {
            return Err(LinkParseError::InvalidNumericId(raw.to_string()));
        }
        Ok(Some(val))
    }

    fn extract_query_comment_i64(query: Option<&str>) -> Result<Option<i64>, LinkParseError> {
        let Some(q) = query else {
            return Ok(None);
        };
        Self::extract_query_msg_i64(q, "comment")
    }
}

/// Telegram 官方认证状态机（支撑 UI 层的扫码登录、手机号登录与 2FA 密码窗）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AuthState {
    LoggedOut,
    WaitingQrConfirmation {
        qr_link: String,
        qr_svg: String,
        expires_in_secs: i32,
    },
    WaitingPhoneNumber,
    WaitingVerificationCode {
        phone_masked: String,
    },
    WaitingTwoFactorPassword {
        hint: String,
    },
    Authorized {
        user_id: i64,
        display_name: String,
        username: Option<String>,
    },
}

/// 平台访问控制与防保存保护位（直接映射 TDLib `Chat.has_protected_content` 与 `Message.can_be_saved`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectionPolicy {
    /// 当前登录用户是否为该会话合法可访问成员（或公开频道）
    pub user_has_view_permission: bool,
    /// TDLib `message.can_be_saved`
    pub can_be_saved: bool,
    /// TDLib `chat.has_protected_content` (`noforwards`)
    pub chat_has_protected_content: bool,
    /// 是否为阅后即焚 / 自毁限时媒体
    pub is_self_destructing: bool,
}

/// 用户对媒体发起的操作意图
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionIntent {
    /// 应用内受控预览信息
    InspectMetadata,
    /// 通过本机环回流桥接器播放（仅当允许保存/播放且非受限自毁媒体时放行）
    LoopbackStreamPlay,
    /// 下载导出落盘保存
    DownloadToDisk,
    /// 转封装 / 格式转换导出
    ExternalTranscode,
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComplianceError {
    #[error("需要登录本人 Telegram 账号并确保已加入目标群组")]
    UnauthorizedAccess,
    #[error("该群组或消息开启了「禁止保存和转发内容 (noforwards)」保护，系统拒绝导出或桥接落盘")]
    ProtectedContentRestricted,
    #[error("阅后即焚或限时自毁媒体不允许导出或桥接")]
    SelfDestructingRestricted,
}

/// 合规模式：
/// - `Strict`（Store 合规版默认）：除 `InspectMetadata` 外，严格拦截 `noforwards` 保护内容与阅后即焚媒体；
/// - `Permissive`（Pro 版显式启用）：对于用户已加入且具有查看权限的群组，仅做信息提示，允许流播放与下载。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComplianceMode {
    #[default]
    Strict,
    Permissive,
}

/// 合规与权限安全守卫：按版本合规模式执行平台保护检查。
pub struct ComplianceGuard;

impl ComplianceGuard {
    pub fn verify_with_mode(
        policy: &ProtectionPolicy,
        intent: ActionIntent,
        mode: ComplianceMode,
    ) -> Result<(), ComplianceError> {
        if !policy.user_has_view_permission {
            return Err(ComplianceError::UnauthorizedAccess);
        }
        if mode == ComplianceMode::Strict && intent != ActionIntent::InspectMetadata {
            if policy.is_self_destructing {
                return Err(ComplianceError::SelfDestructingRestricted);
            }
            if policy.chat_has_protected_content || !policy.can_be_saved {
                return Err(ComplianceError::ProtectedContentRestricted);
            }
        }
        Ok(())
    }

    pub fn verify(policy: &ProtectionPolicy, intent: ActionIntent) -> Result<(), ComplianceError> {
        Self::verify_with_mode(policy, intent, ComplianceMode::Strict)
    }
}

/// 视频流技术元数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoStreamMeta {
    pub file_name: String,
    pub mime_type: String,
    pub file_size_bytes: u64,
    pub duration_secs: u32,
    pub width: u32,
    pub height: u32,
    pub video_codec: String,
    pub audio_codec: String,
    pub supports_streaming: bool,
    pub dc_id: u8,
}

/// 完整解析后的媒体描述符
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaDescriptor {
    pub media_id: MediaId,
    pub tdlib_file_id: i32,
    pub chat_id: i64,
    pub message_id: i64,
    pub title: String,
    pub source_label: String,
    pub original_link: String,
    pub video: VideoStreamMeta,
    pub protection: ProtectionPolicy,
    /// 相册合集 ID（不为 None 时表示同一条 Media Group 包含多段视频）
    pub media_album_id: Option<i64>,
    /// 本机 HTTP 206 边下边播流地址（仅当 `ComplianceGuard` 校验通过时生成）
    pub loopback_stream_url: Option<String>,
}

/// HTTP 206 字节区间（闭区间 `[start, end]`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteRange {
    pub start: u64,
    /// `None` 表示直到文件末尾
    pub end_inclusive: Option<u64>,
}

impl ByteRange {
    pub fn clamped_end(&self, total_size: u64) -> Option<(u64, u64)> {
        if total_size == 0 || self.start >= total_size {
            return None;
        }
        let max_idx = total_size - 1;
        let end = self.end_inclusive.unwrap_or(max_idx).min(max_idx);
        if end < self.start {
            None
        } else {
            Some((self.start, end))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestContext {
    pub form_factor: ClientFormFactor,
    pub prefer_album_expansion: bool,
}

#[derive(Debug, Error)]
pub enum PortError {
    #[error("链接格式错误: {0}")]
    InvalidLink(#[from] LinkParseError),
    #[error("需要登录验证: {0}")]
    AuthRequired(String),
    #[error("合规保护拦截: {0}")]
    ComplianceBlocked(#[from] ComplianceError),
    #[error("未找到目标媒体消息: {0}")]
    NotFound(String),
    #[error("底层引擎错误: {0}")]
    Engine(String),
}

// ============================================================================
// 六边形扩展端口契约（面向 Phase 1 核心与 Phase 2 未来扩展解耦）
// ============================================================================

/// 端口 1：媒体源解析端口（首期实现 Telegram TDLib 解析器）
#[async_trait]
pub trait MediaResolverPort: Send + Sync {
    fn provider_name(&self) -> &'static str;
    fn can_handle(&self, raw_input: &str) -> bool;
    async fn resolve(
        &self,
        raw_input: &str,
        ctx: &RequestContext,
    ) -> Result<Vec<MediaDescriptor>, PortError>;
}

/// 端口 2：本机边下边播与分片按需读取端口
#[async_trait]
pub trait StreamSessionPort: Send + Sync {
    async fn lookup_descriptor(&self, media_id: &MediaId) -> Result<MediaDescriptor, PortError>;
    async fn read_chunk(
        &self,
        media_id: &MediaId,
        offset: u64,
        length: usize,
    ) -> Result<Bytes, PortError>;
    fn update_playback_cursor(&self, media_id: &MediaId, byte_offset: u64);
}

/// 端口 3：在线/本地统一播放器内核控制端口（对接 ExoPlayer / AVPlayer / LGPL libmpv）
#[async_trait]
pub trait PlayerEnginePort: Send + Sync {
    fn engine_name(&self) -> &'static str;
    async fn load_source(&self, stream_or_file_uri: &str, start_secs: f64) -> Result<(), PortError>;
    #[allow(clippy::ptr_arg)]
    async fn attach_external_subtitle(&self, subtitle_path: &PathBuf) -> Result<(), PortError>;
}

/// 端口 4：AI 字幕管线端口（预留：音频抽取 -> VAD -> whisper.cpp 本地识别 -> 双语字幕）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleRequest {
    pub media_id: MediaId,
    pub source_lang: Option<String>,
    pub translate_to: Option<String>,
    pub model_tier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub primary_text: String,
    pub translated_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub media_id: MediaId,
    pub format: String,
    pub cues: Vec<SubtitleCue>,
}

#[async_trait]
pub trait SubtitlePipelinePort: Send + Sync {
    fn backend_name(&self) -> &'static str;
    async fn generate_subtitles(&self, req: SubtitleRequest) -> Result<SubtitleTrack, PortError>;
}

/// 端口 5：智能自动剪辑与无损转码端口（预留：零重编码 Remux / 静音剔除 / 场景切分）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertJob {
    pub media_id: MediaId,
    pub input_path: PathBuf,
    pub target_container: String,
    /// `true` 时仅重封装容器头（MKV/TS -> MP4），毫秒级完成且无画质损失、免专利编码器风险
    pub copy_streams_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoClipJob {
    pub media_id: MediaId,
    pub remove_silence_below_db: f32,
    pub min_clip_duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub label: String,
}

/// 本地已下载视频的「就地剪辑」任务参数
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipTrimJob {
    pub input_path: PathBuf,
    pub start_secs: f64,
    pub end_secs: f64,
    /// `true` 使用流拷贝 (`-c copy`) 毫秒级无损秒切；`false` 使用重编码帧级精准裁剪
    pub lossless_stream_copy: bool,
}

#[async_trait]
pub trait MediaProcessorPort: Send + Sync {
    async fn remux_or_convert(&self, job: ConvertJob) -> Result<PathBuf, PortError>;
    async fn detect_auto_clips(&self, job: AutoClipJob) -> Result<Vec<ClipSegment>, PortError>;
    async fn clip_local_video(&self, job: ClipTrimJob) -> Result<PathBuf, PortError>;
}

/// 端口 6：已授权会话媒体聚合发现端口（仅在本人已加入的合法群组/收藏夹内按条件筛选视频）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaDiscoveryFilter {
    pub min_duration_secs: Option<u32>,
    pub min_height: Option<u32>,
    pub keyword: Option<String>,
    pub limit: usize,
}

#[async_trait]
pub trait ChatMediaDiscoveryPort: Send + Sync {
    async fn discover_in_authorized_chat(
        &self,
        tdlib_chat_id: i64,
        filter: MediaDiscoveryFilter,
    ) -> Result<Vec<MediaDescriptor>, PortError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_public_and_web_preview_links() {
        let link = TelegramLink::parse("https://t.me/open_cinema_lab/1042?comment=55").unwrap();
        assert_eq!(
            link,
            TelegramLink::PublicPost {
                username: "open_cinema_lab".into(),
                message_id: 1042,
                comment_id: Some(55),
            }
        );
        assert!(!link.requires_authenticated_session());

        let preview = TelegramLink::parse("https://t.me/s/rustlang_videos/88").unwrap();
        assert_eq!(
            preview,
            TelegramLink::PublicPost {
                username: "rustlang_videos".into(),
                message_id: 88,
                comment_id: None,
            }
        );
    }

    #[test]
    fn parses_private_supergroup_and_topic_links() {
        let priv_link = TelegramLink::parse("https://t.me/c/198273645/889").unwrap();
        assert_eq!(
            priv_link,
            TelegramLink::PrivatePost {
                internal_chat_id: 198273645,
                tdlib_chat_id: -100198273645,
                topic_id: None,
                message_id: 889,
                comment_id: None,
            }
        );
        assert!(priv_link.requires_authenticated_session());

        let topic_link = TelegramLink::parse("https://t.me/c/198273645/12/889").unwrap();
        assert_eq!(
            topic_link,
            TelegramLink::PrivatePost {
                internal_chat_id: 198273645,
                tdlib_chat_id: -100198273645,
                topic_id: Some(12),
                message_id: 889,
                comment_id: None,
            }
        );
    }

    #[test]
    fn parses_tg_deep_links_and_saved_messages() {
        let deep =
            TelegramLink::parse("tg://privatepost?channel=198273645&post=889&thread=7").unwrap();
        assert_eq!(
            deep,
            TelegramLink::PrivatePost {
                internal_chat_id: 198273645,
                tdlib_chat_id: -100198273645,
                topic_id: Some(7),
                message_id: 889,
                comment_id: None,
            }
        );

        let saved = TelegramLink::parse("tg://saved").unwrap();
        assert_eq!(saved, TelegramLink::SavedMessages { limit: 50 });
    }

    #[test]
    fn parses_comment_and_single_links() {
        let raw_pub = "https://t.me/demo_channel/919?single&comment=167\u{00A0}";
        let pub_comment = TelegramLink::parse(raw_pub).unwrap();
        assert_eq!(
            pub_comment,
            TelegramLink::PublicPost {
                username: "demo_channel".into(),
                message_id: 919,
                comment_id: Some(167),
            }
        );
        assert!(TelegramLink::is_single_query(raw_pub));

        let raw_www = "https://www.t.me/demo_channel/919?comment=167#top";
        let www_comment = TelegramLink::parse(raw_www).unwrap();
        assert_eq!(www_comment, pub_comment);
        assert!(!TelegramLink::is_single_query(raw_www));

        let raw_priv = "https://t.me/c/198273645/919?single&comment=167";
        let priv_comment = TelegramLink::parse(raw_priv).unwrap();
        assert_eq!(
            priv_comment,
            TelegramLink::PrivatePost {
                internal_chat_id: 198273645,
                tdlib_chat_id: -100198273645,
                topic_id: None,
                message_id: 919,
                comment_id: Some(167),
            }
        );
        assert!(TelegramLink::is_single_query(raw_priv));

        let deep_priv =
            TelegramLink::parse("tg://privatepost?channel=198273645&post=889&thread=7&comment=167")
                .unwrap();
        assert_eq!(
            deep_priv,
            TelegramLink::PrivatePost {
                internal_chat_id: 198273645,
                tdlib_chat_id: -100198273645,
                topic_id: Some(7),
                message_id: 889,
                comment_id: Some(167),
            }
        );
    }

    #[test]
    fn rejects_non_telegram_urls() {
        assert_eq!(
            TelegramLink::parse("https://www.netflix.com/watch/12345"),
            Err(LinkParseError::UnsupportedDomain)
        );
        assert!(matches!(
            TelegramLink::parse("https://t.me/telegram/3000000000"),
            Err(LinkParseError::InvalidNumericId(_))
        ));
        assert!(matches!(
            TelegramLink::parse("https://t.me/telegram/123?comment=3000000000"),
            Err(LinkParseError::InvalidNumericId(_))
        ));
    }

    #[test]
    fn compliance_guard_enforces_strict_vs_permissive_modes() {
        let protected = ProtectionPolicy {
            user_has_view_permission: true,
            can_be_saved: false,
            chat_has_protected_content: true,
            is_self_destructing: false,
        };
        assert!(ComplianceGuard::verify(&protected, ActionIntent::InspectMetadata).is_ok());
        assert_eq!(
            ComplianceGuard::verify(&protected, ActionIntent::DownloadToDisk),
            Err(ComplianceError::ProtectedContentRestricted)
        );
        assert_eq!(
            ComplianceGuard::verify_with_mode(
                &protected,
                ActionIntent::LoopbackStreamPlay,
                ComplianceMode::Strict
            ),
            Err(ComplianceError::ProtectedContentRestricted)
        );
        assert!(ComplianceGuard::verify_with_mode(
            &protected,
            ActionIntent::DownloadToDisk,
            ComplianceMode::Permissive
        )
        .is_ok());

        let self_destruct = ProtectionPolicy {
            user_has_view_permission: true,
            can_be_saved: false,
            chat_has_protected_content: false,
            is_self_destructing: true,
        };
        assert_eq!(
            ComplianceGuard::verify(&self_destruct, ActionIntent::DownloadToDisk),
            Err(ComplianceError::SelfDestructingRestricted)
        );
        assert!(ComplianceGuard::verify_with_mode(
            &self_destruct,
            ActionIntent::DownloadToDisk,
            ComplianceMode::Permissive
        )
        .is_ok());

        let no_permission = ProtectionPolicy {
            user_has_view_permission: false,
            can_be_saved: true,
            chat_has_protected_content: false,
            is_self_destructing: false,
        };
        assert_eq!(
            ComplianceGuard::verify_with_mode(
                &no_permission,
                ActionIntent::DownloadToDisk,
                ComplianceMode::Permissive
            ),
            Err(ComplianceError::UnauthorizedAccess)
        );
    }
}
