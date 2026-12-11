//! Windows 창 핸들 조작: Chrome 을 Alt+Tab/작업 표시줄에서도 숨기는 '잠수함 모드'.
//!
//! - 숨기기   : 창을 화면 밖(-3000,-3000)으로 이동 → 화면엔 안 보이지만 Alt+Tab 에는 남는다.
//! - 잠수함   : 화면 밖 이동 + `WS_EX_TOOLWINDOW` 확장 스타일 → Alt+Tab·작업 표시줄에서 완전 제외.
//!              (`WS_EX_APPWINDOW` 는 제거해야 강제 표시가 해제된다)
//!
//! 실현 가능성: Windows 의 Alt+Tab/작업 표시줄 목록은 확장 스타일로 결정되므로
//! CDP 로 띄운 전용 Chrome 창에도 적용 가능하다. (Win32 API 직접 호출, 외부 크레이트 불필요)

#[cfg(windows)]
mod imp {
    type Hwnd = isize;

    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_APPWINDOW: isize = 0x0004_0000;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    const SW_HIDE: i32 = 0;
    const SW_SHOW: i32 = 5;
    const SW_SHOWNA: i32 = 8;
    const SW_RESTORE: i32 = 9;
    const SPI_GETWORKAREA: u32 = 0x0030;

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: unsafe extern "system" fn(Hwnd, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
        fn IsIconic(hwnd: Hwnd) -> i32;
        fn IsWindow(hwnd: Hwnd) -> i32;
        fn ShowWindow(hwnd: Hwnd, n_cmd_show: i32) -> i32;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
        fn GetClassNameW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
        fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
        fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
        fn GetCurrentProcessId() -> u32;
        fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
        fn SystemParametersInfoW(
            ui_action: u32,
            ui_param: u32,
            pv_param: *mut Rect,
            f_win_ini: u32,
        ) -> i32;
        fn SetWindowPos(
            hwnd: Hwnd,
            after: Hwnd,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    struct FindCtx {
        pids: Vec<u32>,
        found: Hwnd,
        fallback_hidden: Hwnd,
    }

    struct MainCtx {
        pid: u32,
        found: Hwnd,
    }

    unsafe extern "system" fn main_enum_proc(hwnd: Hwnd, lparam: isize) -> i32 {
        let ctx = &mut *(lparam as *mut MainCtx);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != ctx.pid {
            return 1;
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if class == "Tauri Window" {
            ctx.found = hwnd;
            return 0; // stop
        }
        1
    }

    unsafe extern "system" fn enum_proc(hwnd: Hwnd, lparam: isize) -> i32 {
        let ctx = &mut *(lparam as *mut FindCtx);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !ctx.pids.contains(&pid) {
            return 1; // 계속
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if class.starts_with("Chrome_WidgetWin_1") {
            if IsWindowVisible(hwnd) != 0 {
                ctx.found = hwnd;
                return 0; // 중단
            }
            if ctx.fallback_hidden == 0 && GetWindowTextLengthW(hwnd) > 0 {
                ctx.fallback_hidden = hwnd;
            }
        }
        1
    }

    /// 주어진 프로세스들에 속한 Chrome 최상위 창 핸들을 찾는다.
    pub fn find_chrome_window(pids: &[u32]) -> Option<isize> {
        if pids.is_empty() {
            return None;
        }
        let mut ctx = FindCtx {
            pids: pids.to_vec(),
            found: 0,
            fallback_hidden: 0,
        };
        unsafe {
            EnumWindows(enum_proc, &mut ctx as *mut FindCtx as isize);
        }
        let h = if ctx.found != 0 {
            ctx.found
        } else {
            ctx.fallback_hidden
        };
        (h != 0).then_some(h)
    }

    pub fn is_valid_window(hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(hwnd) } != 0
    }

    /// 주 모니터의 작업 영역(작업 표시줄 제외, 물리 픽셀): (left, top, width, height)
    pub fn work_area() -> Option<(i32, i32, i32, i32)> {
        let mut r = Rect::default();
        let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut Rect, 0) };
        if ok != 0 && r.right > r.left && r.bottom > r.top {
            Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
        } else {
            None
        }
    }

    /// 잠수함 모드 on/off. (on: Alt+Tab·작업 표시줄 제외 / off: 일반 창 + 작업 표시줄 복원)
    pub fn set_submarine(hwnd: isize, on: bool) -> bool {
        if unsafe { IsWindow(hwnd) } == 0 {
            return false;
        }
        unsafe {
            let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = if on {
                (cur | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW
            } else {
                (cur & !WS_EX_TOOLWINDOW) | WS_EX_APPWINDOW
            };
            if next != cur {
                // Windows Shell(작업 표시줄/Alt+Tab)은 WS_VISIBLE 상태에서 EXSTYLE만 바꿔서는
                // 목록을 갱신하지 않는다 → 잠시 숨겼다가 스타일 반영 후 다시 표시한다.
                let was_visible = IsWindowVisible(hwnd) != 0;
                if was_visible {
                    ShowWindow(hwnd, SW_HIDE);
                }
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                if was_visible || !on {
                    ShowWindow(hwnd, if on { SW_SHOWNA } else { SW_SHOW });
                }
            } else if !on && IsWindowVisible(hwnd) == 0 {
                ShowWindow(hwnd, SW_SHOW);
            }
            SetWindowPos(
                hwnd,
                0,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        true
    }

    pub fn is_submarine(hwnd: isize) -> bool {
        if unsafe { IsWindow(hwnd) } == 0 {
            return false;
        }
        unsafe { (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW) != 0 }
    }

    /// Find this process' main Tauri window, visible or not.
    /// (Used to restore a window hidden without the app's own hide() call:
    /// Tauri show() alone does not bring such a window back - reproduced.)
    pub fn find_main_window() -> Option<isize> {
        let pid = unsafe { GetCurrentProcessId() };
        let mut ctx = MainCtx { pid, found: 0 };
        unsafe {
            EnumWindows(main_enum_proc, &mut ctx as *mut MainCtx as isize);
        }
        (ctx.found != 0).then_some(ctx.found)
    }

    pub fn bring_to_front(hwnd: isize) {
        if unsafe { IsWindow(hwnd) } == 0 {
            return;
        }
        unsafe {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }

    /// 지정 물리 좌표로 창을 옮기고(화면 밖→안 복원 포함) 전면으로 띄운다.
    pub fn move_and_show_front(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
        if unsafe { IsWindow(hwnd) } == 0 {
            return;
        }
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            } else {
                ShowWindow(hwnd, SW_SHOW);
            }
            SetWindowPos(hwnd, 0, x, y, w, h, SWP_SHOWWINDOW | SWP_FRAMECHANGED);
            SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(windows)]
pub use imp::{
    bring_to_front, find_chrome_window, find_main_window, is_submarine, is_valid_window,
    move_and_show_front, set_submarine, work_area,
};

#[cfg(not(windows))]
pub fn find_chrome_window(_pids: &[u32]) -> Option<isize> {
    None
}

#[cfg(not(windows))]
pub fn is_valid_window(_hwnd: isize) -> bool {
    false
}

#[cfg(not(windows))]
pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    None
}

#[cfg(not(windows))]
pub fn set_submarine(_hwnd: isize, _on: bool) -> bool {
    false
}

#[cfg(not(windows))]
pub fn is_submarine(_hwnd: isize) -> bool {
    false
}

#[cfg(not(windows))]
pub fn find_main_window() -> Option<isize> {
    None
}

#[cfg(not(windows))]
pub fn bring_to_front(_hwnd: isize) {}

#[cfg(not(windows))]
pub fn move_and_show_front(_hwnd: isize, _x: i32, _y: i32, _w: i32, _h: i32) {}
