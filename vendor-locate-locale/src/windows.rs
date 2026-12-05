const LOCALE_NAME_MAX_LENGTH: usize = 85;

fn read_locale(getter: unsafe extern "system" fn(*mut u16, i32) -> i32) -> String {
    let mut buffer = [0u16; LOCALE_NAME_MAX_LENGTH];
    // Get*DefaultLocaleName 返回写入的字符数（含结尾空字符），失败时返回 0。
    let written =
        unsafe { getter(buffer.as_mut_ptr(), buffer.len() as i32) }.max(0) as usize;
    let written = written.min(buffer.len());
    let end = buffer[..written].iter().position(|&c| c == 0).unwrap_or(written);
    String::from_utf16(&buffer[..end]).unwrap_or_default()
}

pub fn system() -> String {
    read_locale(winapi::um::winnls::GetSystemDefaultLocaleName)
}

pub fn user() -> String {
    read_locale(winapi::um::winnls::GetUserDefaultLocaleName)
}
