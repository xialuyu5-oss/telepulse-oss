//! 共享子进程树生命周期管理与有界同步探测原语（修复 P1-06 + Opt #3）。
//!
//! 统一收敛各模块中的平台子进程查杀与版本探测：
//! - Windows：通过 `CREATE_NO_WINDOW` 隐藏控制台，并立即为子进程绑定内核 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）；超时/取消/析构时调用 `TerminateJobObject` 一次性终结整棵进程树——**即使父进程已先退出、孙子进程成为孤儿且继承 stdout 管道，内核仍将其完整回收**（仅在极端受限嵌套 Job 环境不可用时退回 `taskkill /F /T /PID`）。
//! - Unix：通过 `setpgid(0, 0)` 为子进程建立独立进程组，超时/取消时用 `kill(-pgid, SIGKILL)` 一次终止整个进程组及全部孙子进程。
//! - 同步版本探测（`probe_cmd_stdout_bounded`）：总截止时间同时约束子进程运行与 stdout 读取端；进程树终结后阻塞等待读取线程 `.join()` 收敛，零线程泄漏。

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;
#[cfg(target_os = "windows")]
pub const CREATE_SUSPENDED: u32 = 0x0000_0004;

#[cfg(unix)]
extern "C" {
    fn setpgid(pid: i32, pgid: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(target_os = "windows")]
mod win_job {
    use std::ffi::c_void;

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;

    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: [u64; 6],
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "Kernel32")]
    extern "system" {
        fn CreateJobObjectW(sec_attr: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            h_job: *mut c_void,
            info_class: u32,
            info: *const c_void,
            info_len: u32,
        ) -> i32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, pid: u32) -> *mut c_void;
        fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        fn TerminateJobObject(h_job: *mut c_void, exit_code: u32) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtResumeProcess(process_handle: *mut c_void) -> i32;
    }

    pub struct WinJobHandle(*mut c_void);

    // Windows 内核 Job Object 句柄跨线程安全
    unsafe impl Send for WinJobHandle {}
    unsafe impl Sync for WinJobHandle {}

    impl WinJobHandle {
        pub fn attach_pid_impl(pid: u32, resume_suspended: bool) -> Option<Self> {
            if pid == 0 {
                return None;
            }
            unsafe {
                let access = if resume_suspended {
                    PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_SUSPEND_RESUME
                } else {
                    PROCESS_SET_QUOTA | PROCESS_TERMINATE
                };
                let proc_h = OpenProcess(access, 0, pid);
                if proc_h.is_null() {
                    return None;
                }

                let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
                let mut attached: Option<Self> = None;
                if !job.is_null() {
                    let info = JobObjectExtendedLimitInformation {
                        basic_limit_information: JobObjectBasicLimitInformation {
                            per_process_user_time_limit: 0,
                            per_job_user_time_limit: 0,
                            limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                            minimum_working_set_size: 0,
                            maximum_working_set_size: 0,
                            active_process_limit: 0,
                            affinity: 0,
                            priority_class: 0,
                            scheduling_class: 0,
                        },
                        io_info: [0; 6],
                        process_memory_limit: 0,
                        job_memory_limit: 0,
                        peak_process_memory_used: 0,
                        peak_job_memory_used: 0,
                    };
                    let ok_set = SetInformationJobObject(
                        job,
                        JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                        &info as *const _ as *const c_void,
                        std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                    );
                    if ok_set != 0 && AssignProcessToJobObject(job, proc_h) != 0 {
                        attached = Some(Self(job));
                    } else {
                        CloseHandle(job);
                    }
                }

                if resume_suspended {
                    let _ = NtResumeProcess(proc_h);
                }
                CloseHandle(proc_h);
                attached
            }
        }

        pub fn attach_pid(pid: u32) -> Option<Self> {
            Self::attach_pid_impl(pid, false)
        }

        pub fn attach_suspended_pid(pid: u32) -> Option<Self> {
            Self::attach_pid_impl(pid, true)
        }

        pub fn terminate_and_close(mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = TerminateJobObject(self.0, 1);
                    let _ = CloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    impl Drop for WinJobHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }
}

/// 在 Unix `pre_exec` 钩子中调用，将子进程设为独立进程组组长，确保 `kill_process_tree` 可一次终结全部后代。
#[cfg(unix)]
pub fn pre_exec_setpgid() -> std::io::Result<()> {
    let rc = unsafe { setpgid(0, 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// 配置标准库 `std::process::Command` 的隐藏窗口与独立进程组隔离。
pub fn configure_std_cmd_isolated(cmd: &mut std::process::Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(pre_exec_setpgid);
        }
    }
}

/// 配置标准库 `std::process::Command` 为「Windows 挂起创建（供零竞态挂接 Job Object 后再恢复）」与 Unix `setpgid`。
pub fn configure_std_cmd_suspended(cmd: &mut std::process::Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    #[cfg(unix)]
    {
        configure_std_cmd_isolated(cmd);
    }
}

/// 终止指定根进程及其全部后代子进程（Windows 进程树回退 / Unix 进程组）。
pub fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        const SIGKILL: i32 = 9;
        let pgid = -(pid as i32);
        unsafe {
            let _ = kill(pgid, SIGKILL);
            let _ = kill(pid as i32, SIGKILL);
        }
    }
}

/// RAII 子进程树回收守卫：
/// - Windows 上在创建时即把子进程绑定至内核 Job Object（`KILL_ON_JOB_CLOSE`），即使父进程提前退出，孙子进程仍归属同一 Job 并在 `kill_now()` / `Drop` 时被内核彻底终结。
/// - Unix 上按独立进程组 `-pgid` 整组查杀。
pub struct ChildTreeGuard {
    pid: Option<u32>,
    #[cfg(target_os = "windows")]
    job: Option<win_job::WinJobHandle>,
}

impl ChildTreeGuard {
    pub fn new(pid: Option<u32>) -> Self {
        #[cfg(target_os = "windows")]
        let job = pid.and_then(win_job::WinJobHandle::attach_pid);
        Self {
            pid,
            #[cfg(target_os = "windows")]
            job,
        }
    }

    /// 对以 `CREATE_SUSPENDED` 创建的子进程先完成内核 Job Object 绑定再恢复执行，彻底消除 spawn->attach 之间孙子进程逃逸窗口。
    pub fn from_suspended_pid(pid: Option<u32>) -> Self {
        #[cfg(target_os = "windows")]
        let job = pid.and_then(win_job::WinJobHandle::attach_suspended_pid);
        Self {
            pid,
            #[cfg(target_os = "windows")]
            job,
        }
    }

    /// 正常退出且已确认输出管道关闭后解除强制查杀（Windows Job 句柄随后安全释放）。
    pub fn disarm(&mut self) {
        self.pid = None;
        #[cfg(target_os = "windows")]
        {
            // 若父进程正常退出但仍有残留孤儿后代，关闭带 KILL_ON_JOB_CLOSE 的 Job 句柄会自动清扫；
            // 为避免正常情况下额外逻辑，直接 drop 句柄即可由内核回收任意残余后台后代。
            let _ = self.job.take();
        }
    }

    pub fn kill_now(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if let Some(job) = self.job.take() {
                job.terminate_and_close();
                self.pid = None;
                return;
            }
        }
        if let Some(pid) = self.pid.take() {
            kill_process_tree(pid);
        }
    }
}

impl Drop for ChildTreeGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

/// 在严格的总截止时间与输出字节上限内同步运行轻量探测命令（如 `--version`）。
/// 截止时间同时覆盖进程退出与 stdout 管道读取端；终结进程树后会显式 `.join()` 回收读取线程。
pub fn probe_cmd_stdout_bounded(
    program: &Path,
    args: &[&str],
    timeout_dur: Duration,
    max_stdout: usize,
) -> Option<String> {
    let mut cmd = std::process::Command::new(program);
    configure_std_cmd_suspended(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let mut tree_guard = ChildTreeGuard::from_suspended_pid(Some(pid));
    let stdout_pipe = child.stdout.take()?;

    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(max_stdout as u64).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let deadline = Instant::now() + timeout_dur;
    let out_opt = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // 父进程已退出，在剩余截止时间内等待输出管道关闭；若孙子进程继承管道卡住，立即经 Job Object / 进程组清杀全部后代
                let remain = deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(25));
                match rx.recv_timeout(remain) {
                    Ok(out) => {
                        tree_guard.disarm();
                        if !status.success() {
                            break None;
                        }
                        let text = String::from_utf8_lossy(&out).trim().to_string();
                        break (!text.is_empty()).then_some(text);
                    }
                    Err(_) => {
                        tree_guard.kill_now();
                        break None;
                    }
                }
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    tree_guard.kill_now();
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                tree_guard.kill_now();
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    // 进程树已终结，所有 stdout 写端均已由内核关闭，显式 join 回收读取线程（修复 P1-06 线程泄漏）
    let _ = reader_handle.join();
    out_opt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_probe_enforces_deadline_even_when_parent_exits_and_grandchild_inherits_stdout() {
        let started = Instant::now();
        // 专门测试“父进程立即退出，但后台孙子进程继承 stdout 管道持续挂起”的真实场景（验证 Windows Job Object 与 Unix 进程组及 reader_handle.join()）
        #[cfg(windows)]
        let res = probe_cmd_stdout_bounded(
            Path::new("cmd"),
            &[
                "/C",
                "start /B \"\" ping -n 10 127.0.0.1 && exit /B 0",
            ],
            Duration::from_millis(350),
            1024,
        );
        #[cfg(not(windows))]
        let res = probe_cmd_stdout_bounded(
            Path::new("sh"),
            &["-c", "(sleep 8; echo late) & exit 0"],
            Duration::from_millis(350),
            1024,
        );
        assert!(
            res.is_none(),
            "orphaned grandchild holding stdout must be terminated by job/pgid guard and return None"
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "bounded probe exceeded deadline or hung on reader_handle.join(): {:?}",
            started.elapsed()
        );
    }
}
