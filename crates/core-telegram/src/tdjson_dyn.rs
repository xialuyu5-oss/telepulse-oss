//! 官方 TDLib (`tdjson`) 运行时动态加载绑定层（Boost Software License 1.0 兼容）。
//!
//! 通过动态符号加载 (`td_create_client_id` / `td_send` / `td_receive` / `td_execute`)，
//! 在未安装 C++ CMake 编译链的机器上也能零阻碍编译 Rust 核心；生产部署时只需放入官方预编译
//! `tdjson.dll` (Windows) / `libtdjson.so` (Linux/Android/TV) / `libtdjson.dylib` (iOS)。

use libloading::Library;
use serde_json::{json, Value};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int};
use std::path::Path;
use std::sync::Arc;

type FnCreateClientId = unsafe extern "C" fn() -> c_int;
type FnSend = unsafe extern "C" fn(c_int, *const c_char);
type FnReceive = unsafe extern "C" fn(c_double) -> *const c_char;
type FnExecute = unsafe extern "C" fn(*const c_char) -> *const c_char;

#[derive(Clone)]
pub struct DynamicTdJson {
    _lib: Arc<Library>,
    create_client_id: FnCreateClientId,
    send_fn: FnSend,
    receive_fn: FnReceive,
    execute_fn: FnExecute,
}

impl DynamicTdJson {
    /// 按环境变量 `TDJSON_LIB_PATH` 或平台标准动态库名称尝试加载官方 `tdjson`
    pub fn try_load_default() -> Result<Self, String> {
        if let Ok(custom) = std::env::var("TDJSON_LIB_PATH") {
            if !custom.trim().is_empty() {
                return Self::load_from_path(Path::new(&custom));
            }
        }

        let candidates: &[&str] = if cfg!(target_os = "windows") {
            &["tdjson.dll", "libtdjson.dll"]
        } else if cfg!(target_os = "macos") || cfg!(target_os = "ios") {
            &["libtdjson.dylib"]
        } else {
            &["libtdjson.so"]
        };

        let mut last_err = String::new();
        for name in candidates {
            match Self::load_from_path(Path::new(name)) {
                Ok(api) => return Ok(api),
                Err(e) => last_err = e,
            }
        }
        Err(format!("未检测到本地 tdjson 动态库 ({last_err})"))
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        // SAFETY: 仅加载标准官方 TDLib C-JSON 导出函数签名，所有指针交互均经过 UTF-8 与空指针校验。
        unsafe {
            let lib = Library::new(path).map_err(|e| e.to_string())?;
            let create_client_id = *lib
                .get::<FnCreateClientId>(b"td_create_client_id\0")
                .map_err(|e| e.to_string())?;
            let send_fn = *lib
                .get::<FnSend>(b"td_send\0")
                .map_err(|e| e.to_string())?;
            let receive_fn = *lib
                .get::<FnReceive>(b"td_receive\0")
                .map_err(|e| e.to_string())?;
            let execute_fn = *lib
                .get::<FnExecute>(b"td_execute\0")
                .map_err(|e| e.to_string())?;

            let api = Self {
                _lib: Arc::new(lib),
                create_client_id,
                send_fn,
                receive_fn,
                execute_fn,
            };
            // 静默冗余内部日志，防止刷屏
            let _ = api.execute(&json!({
                "@type": "setLogVerbosityLevel",
                "new_verbosity_level": 1
            }));
            Ok(api)
        }
    }

    pub fn new_client_id(&self) -> i32 {
        unsafe { (self.create_client_id)() }
    }

    pub fn send(&self, client_id: i32, request: &Value) -> Result<(), String> {
        let serialized = serde_json::to_string(request).map_err(|e| e.to_string())?;
        let c_str = CString::new(serialized).map_err(|e| e.to_string())?;
        unsafe {
            (self.send_fn)(client_id, c_str.as_ptr());
        }
        Ok(())
    }

    pub fn receive(&self, timeout_secs: f64) -> Option<Value> {
        unsafe {
            let ptr = (self.receive_fn)(timeout_secs);
            if ptr.is_null() {
                return None;
            }
            let raw = CStr::from_ptr(ptr).to_string_lossy();
            serde_json::from_str(&raw).ok()
        }
    }

    pub fn execute(&self, request: &Value) -> Option<Value> {
        let serialized = serde_json::to_string(request).ok()?;
        let c_str = CString::new(serialized).ok()?;
        unsafe {
            let ptr = (self.execute_fn)(c_str.as_ptr());
            if ptr.is_null() {
                return None;
            }
            let raw = CStr::from_ptr(ptr).to_string_lossy();
            serde_json::from_str(&raw).ok()
        }
    }
}

/// 官方 TDLib JSON 标准协议请求构造器
pub mod protocol {
    use serde_json::{json, Value};

    pub fn set_tdlib_parameters(
        api_id: i32,
        api_hash: &str,
        database_dir: &str,
        files_dir: &str,
        device_model: &str,
    ) -> Value {
        json!({
            "@type": "setTdlibParameters",
            "database_directory": database_dir,
            "files_directory": files_dir,
            "use_file_database": true,
            "use_chat_info_database": true,
            "use_message_database": true,
            "api_id": api_id,
            "api_hash": api_hash,
            "system_language_code": "zh-hans",
            "device_model": device_model,
            "application_version": "0.1.0"
        })
    }

    pub fn request_qr_code_authentication() -> Value {
        json!({
            "@type": "requestQrCodeAuthentication",
            "other_user_ids": []
        })
    }

    pub fn set_authentication_phone_number(phone: &str) -> Value {
        json!({
            "@type": "setAuthenticationPhoneNumber",
            "phone_number": phone
        })
    }

    pub fn check_authentication_code(code: &str) -> Value {
        json!({
            "@type": "checkAuthenticationCode",
            "code": code
        })
    }

    pub fn check_authentication_password(password: &str) -> Value {
        json!({
            "@type": "checkAuthenticationPassword",
            "password": password
        })
    }

    pub fn get_message_link_info(url: &str, extra: &str) -> Value {
        json!({
            "@type": "getMessageLinkInfo",
            "url": url,
            "@extra": extra
        })
    }

    pub fn download_file_slice(file_id: i32, offset: u64, limit: usize, priority: i32) -> Value {
        json!({
            "@type": "downloadFile",
            "file_id": file_id,
            "priority": priority.clamp(1, 32),
            "offset": offset,
            "limit": limit,
            "synchronous": true
        })
    }

    pub fn read_file_part(file_id: i32, offset: u64, count: usize, extra: &str) -> Value {
        json!({
            "@type": "readFilePart",
            "file_id": file_id,
            "offset": offset,
            "count": count,
            "@extra": extra
        })
    }
}
