//! Windows 서브프로세스 콘솔 창 숨김("잠수함 모드").
//! GUI 앱(콘솔 없음)에서 rclone/ffmpeg 등을 띄우면 검은 콘솔이 깜빡이므로
//! CREATE_NO_WINDOW 플래그를 일괄 적용한다.

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// std::process::Command 용
pub fn hide_console(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// tokio::process::Command 용
pub fn hide_console_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.as_std_mut().creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}
