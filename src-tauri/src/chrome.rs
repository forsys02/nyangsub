//! 전용 Chrome 프로필 기동 + CDP 제어. 기본 숨김(offscreen), 보임 토글.
//! 자동화 플래그(--enable-automation 등)는 의도적으로 쓰지 않는다.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tauri::State;

use crate::cdp::Cdp;
use crate::config::{self, Paths};
use crate::db::Db;

pub struct ChromeState {
    pub inner: tokio::sync::Mutex<ChromeSession>,
}

impl Default for ChromeState {
    fn default() -> Self {
        Self {
            inner: tokio::sync::Mutex::new(ChromeSession::default()),
        }
    }
}

#[derive(Default)]
pub struct ChromeSession {
    child: Option<Child>,
    port: Option<u16>,
    cdp: Option<Cdp>,
    pub visible: bool,
    /// 잠수함 모드(Alt+Tab·작업 표시줄 제외) 여부
    pub submarine: bool,
    /// 잠수함 스타일을 적용할 Chrome 최상위 창 핸들 (1회 탐색 후 캐시)
    hwnd: Option<isize>,
    pub profile_dir: Option<String>,
}

impl Drop for ChromeSession {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            // 런처만 죽이면 실제 브라우저 자식들이 살아남아 파이프/프로필을 붙잡는다 → 트리 종료
            let pid = child.id().to_string();
            let mut tk = std::process::Command::new("taskkill");
            crate::winproc::hide_console(&mut tk);
            let killed = tk
                .args(["/PID", &pid, "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !killed {
                let _ = child.kill();
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ChromeStatus {
    pub running: bool,
    pub visible: bool,
    /// "shown" | "hidden" | "submarine"
    pub mode: String,
    pub port: Option<u16>,
    pub login: String,
}

/// DB 설정(chrome_visible)을 3단 모드로 해석한다.
/// 기존 값 호환: "on"=보이기, "off"=숨기기, "sub"=잠수함.
pub fn visibility_mode(db: &Db) -> String {
    match db.get_setting("chrome_visible").ok().flatten().as_deref() {
        Some("sub") | Some("submarine") => "submarine".to_string(),
        Some("off") | Some("0") | Some("false") | Some("hidden") => "hidden".to_string(),
        _ => "shown".to_string(),
    }
}

/// 모드 저장값 (DB chrome_visible).
fn mode_setting(mode: &str) -> &'static str {
    match mode {
        "submarine" => "sub",
        "hidden" => "off",
        _ => "on",
    }
}

/// UI: 현재 Chrome 표시 모드 3단 토글 조회.
#[tauri::command]
pub fn chrome_visibility_get(db: State<'_, Db>) -> String {
    visibility_mode(&db)
}

/// UI: 보이기 / 숨기기 / 잠수함모드 3단 토글 설정 + 실행 중 Chrome 즉시 적용.
#[tauri::command]
pub async fn chrome_visibility_set(
    mode: String,
    db: State<'_, Db>,
    state: State<'_, ChromeState>,
) -> Result<String, String> {
    if !matches!(mode.as_str(), "shown" | "hidden" | "submarine") {
        return Err(format!("알 수 없는 Chrome 표시 모드: {mode}"));
    }
    db.set_setting("chrome_visible", mode_setting(&mode))
        .map_err(|e| e.to_string())?;
    let mut s = state.inner.lock().await;
    if s.cdp.is_some() {
        s.set_mode(&mode).await.map_err(|e| e.to_string())?;
    }
    Ok(mode)
}

#[tauri::command]
pub async fn chrome_launch(
    state: State<'_, ChromeState>,
    paths: State<'_, Paths>,
    visible: bool,
) -> Result<ChromeStatus, String> {
    let mut s = state.inner.lock().await;
    s.ensure(&paths, visible).await.map_err(|e| e.to_string())?;
    s.navigate("https://gemini.google.com/app")
        .await
        .map_err(|e| e.to_string())?;
    s.status().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn chrome_set_visible(
    state: State<'_, ChromeState>,
    visible: bool,
) -> Result<ChromeStatus, String> {
    let mut s = state.inner.lock().await;
    s.set_visible(visible).await.map_err(|e| e.to_string())?;
    s.status().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn chrome_close(state: State<'_, ChromeState>) -> Result<(), String> {
    let mut s = state.inner.lock().await;
    s.close();
    Ok(())
}

/// 스파크 작업 중 Chrome 창을 보일지 숨길지 '설정'을 읽는다 (기본: 표시).
/// (잠수함 모드는 보이지 않는 상태이므로 false)
#[tauri::command]
pub fn chrome_visible_pref_get(db: State<'_, Db>) -> bool {
    visibility_mode(&db) == "shown"
}

/// 표시/숨김 설정을 저장하고, Chrome 이 떠 있으면 즉시 적용한다. (구형 bool API 호환)
#[tauri::command]
pub async fn chrome_visible_pref_set(
    visible: bool,
    db: State<'_, Db>,
    state: State<'_, ChromeState>,
) -> Result<bool, String> {
    let mode = if visible { "shown" } else { "hidden" };
    db.set_setting("chrome_visible", mode_setting(mode))
        .map_err(|e| e.to_string())?;
    let mut s = state.inner.lock().await;
    if s.cdp.is_some() {
        s.set_mode(mode).await.map_err(|e| e.to_string())?;
    }
    Ok(visible)
}

/// UI: 앱 시작 시 현재 Chrome/CDP 상태를 복원한다.
/// 이미 떠 있는 전용 프로필 Chrome 에는 조용히 붙지만 **새로 띄우지는 않는다**.
#[tauri::command]
pub async fn chrome_status(
    state: State<'_, ChromeState>,
    paths: State<'_, Paths>,
) -> Result<ChromeStatus, String> {
    let mut s = state.inner.lock().await;
    if !s.is_running() {
        s.attach_existing(&paths).await;
    }
    s.status().await.map_err(|e| e.to_string())
}

impl ChromeSession {
    pub fn is_running(&self) -> bool {
        self.cdp.is_some()
    }

    /// 이미 실행 중인 전용 프로필 Chrome 에만 붙는다 (없으면 아무 것도 하지 않는다).
    /// 앱 재시작 후 UI 상태 복원용이며, 새 Chrome 을 띄우지 않는다.
    pub async fn attach_existing(&mut self, paths: &Paths) {
        let profile = paths.chrome_dir.join("default");
        let Some(port) = existing_debug_port(&profile) else {
            return;
        };
        if let Ok(ws) = wait_page_ws(port, Duration::from_secs(2)).await {
            if let Ok(cdp) = Cdp::connect(&ws).await {
                self.cdp = Some(cdp);
                self.port = Some(port);
                self.profile_dir = Some(profile.to_string_lossy().to_string());
                // 기존에 떠 있던 창은 사용자가 보던 상태로 간주한다 (숨김 여부는 Win32 없이 판별 불가).
                self.visible = true;
            }
        }
    }

    pub async fn ensure(&mut self, paths: &Paths, visible: bool) -> anyhow::Result<()> {
        if self.cdp.is_some() {
            self.set_visible(visible).await?;
            return Ok(());
        }
        let exe = config::chrome_exe().ok_or_else(|| anyhow::anyhow!("Chrome 미설치"))?;
        let profile = paths.chrome_dir.join("default");
        std::fs::create_dir_all(&profile)?;
        // 🔁 이미 같은 프로필로 Chrome 이 떠 있으면 새로 띄우지 않고 그 CDP 포트에 붙는다.
        //    (새로 띄우면 기존 인스턴스가 프로필을 점유해 실행 즉시 종료 → CDP 대기 타임아웃)
        if let Some(port) = existing_debug_port(&profile) {
            if let Ok(ws) = wait_page_ws(port, Duration::from_secs(5)).await {
                self.cdp = Some(Cdp::connect(&ws).await?);
                self.port = Some(port);
                self.profile_dir = Some(profile.to_string_lossy().to_string());
                self.visible = visible;
                // 기존 창도 옵션(노출/숨김)대로 위치를 맞춘다.
                let _ = self.set_visible(visible).await;
                return Ok(());
            }
        }
        patch_preferences(&profile);
        let port = free_port()?;
        let pos = if visible { "100,100" } else { "-3000,-3000" };

        let child = Command::new(exe)
            .arg(format!("--remote-debugging-port={port}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--hide-crash-restore-bubble",
                "--disable-session-crashed-bubble",
                "--disable-features=Translate,MediaRouter",
                "--window-size=1280,900",
            ])
            .arg(format!("--window-position={pos}"))
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        self.child = Some(child);
        self.port = Some(port);
        self.profile_dir = Some(profile.to_string_lossy().to_string());
        self.visible = visible;

        let ws = wait_page_ws(port, Duration::from_secs(30)).await?;
        self.cdp = Some(Cdp::connect(&ws).await?);
        Ok(())
    }

    pub async fn navigate(&mut self, url: &str) -> anyhow::Result<()> {
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        cdp.cmd("Page.navigate", json!({ "url": url })).await?;
        // 무거운 SPA(Gemini)는 콜드 로드에 수십 초 걸릴 수 있다 → 최대 60초 대기
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Ok(v) = cdp.eval("document.readyState").await {
                match v.as_str() {
                    Some("complete") | Some("interactive") => return Ok(()),
                    _ => {}
                }
            }
        }
        anyhow::bail!("페이지 로드 타임아웃: {url}")
    }

    pub async fn eval(&mut self, expr: &str) -> anyhow::Result<Value> {
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        cdp.eval(expr).await
    }

    pub async fn cdp(&mut self) -> anyhow::Result<&mut Cdp> {
        self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))
    }

    pub async fn set_visible(&mut self, visible: bool) -> anyhow::Result<()> {
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        let info = cdp.cmd("Target.getTargetInfo", json!({})).await?;
        let target_id = info
            .get("targetInfo")
            .and_then(|t| t.get("targetId"))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        let win = cdp
            .cmd("Browser.getWindowForTarget", json!({ "targetId": target_id }))
            .await?;
        let window_id = win.get("windowId").cloned().unwrap_or(Value::Null);
        // 🖥️ 실제 화면 크기를 읽어 창이 화면 밖으로 나가지 않게 배치한다.
        //    (예: 1600x900 노트북에서 1280x900 + 작업표시줄이면 아래가 잘린다)
        let dims = cdp
            .eval("JSON.stringify({w:screen.availWidth||screen.width,h:screen.availHeight||screen.height})")
            .await
            .ok()
            .and_then(|v| v.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()))
            .unwrap_or(Value::Null);
        let avail_w = dims.get("w").and_then(|v| v.as_u64()).unwrap_or(1280) as i64;
        let avail_h = dims.get("h").and_then(|v| v.as_u64()).unwrap_or(900) as i64;
        let width = (avail_w - 80).clamp(640, 1280);
        let height = (avail_h - 120).clamp(480, 900);
        let (left, top) = if visible {
            ((avail_w - width) / 2, 40)
        } else {
            (-3000, -3000)
        };
        cdp.cmd(
            "Browser.setWindowBounds",
            json!({
                "windowId": window_id,
                "bounds": { "windowState": "normal", "left": left, "top": top, "width": width, "height": height }
            }),
        )
        .await?;
        self.visible = visible;
        if visible {
            // 보이기 = 일반 창이어야 하므로 잠수함 스타일을 해제한다.
            if self.submarine {
                self.apply_submarine(false);
            }
        } else if self.submarine {
            // 숨김 상태에서도 잠수함 모드는 유지한다 (Alt+Tab 목록 갱신 포함).
            self.apply_submarine(true);
        }
        Ok(())
    }

    /// 보이기 / 숨기기 / 잠수함모드 3단 적용.
    pub async fn set_mode(&mut self, mode: &str) -> anyhow::Result<()> {
        match mode {
            "shown" => self.set_visible(true).await,
            "hidden" => {
                self.apply_submarine(false);
                self.set_visible(false).await
            }
            "submarine" => {
                self.set_visible(false).await?;
                self.apply_submarine(true);
                Ok(())
            }
            _ => anyhow::bail!("알 수 없는 Chrome 표시 모드: {mode}"),
        }
    }

    /// 잠수함 모드 on/off (창 스타일 변경). 창을 못 찾으면 조용히 플래그만 유지한다.
    fn apply_submarine(&mut self, on: bool) {
        if let Some(hwnd) = self.chrome_hwnd() {
            crate::winwindow::set_submarine(hwnd, on);
        }
        self.submarine = on;
    }

    /// 잠수함 스타일을 적용할 Chrome 최상위 창 핸들을 찾는다 (세션당 1회 캐시).
    fn chrome_hwnd(&mut self) -> Option<isize> {
        if let Some(h) = self.hwnd {
            return Some(h);
        }
        let mut pids: Vec<u32> = Vec::new();
        if let Some(child) = self.child.as_ref() {
            pids.push(child.id());
        }
        if let Some(profile) = self.profile_dir.as_deref() {
            for p in profile_chrome_pids(std::path::Path::new(profile)) {
                if !pids.contains(&p) {
                    pids.push(p);
                }
            }
        }
        let hwnd = crate::winwindow::find_chrome_window(&pids)?;
        self.hwnd = Some(hwnd);
        Some(hwnd)
    }

    pub async fn login_state(&mut self) -> anyhow::Result<String> {
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        let v = cdp
            .eval(
                r#"(function(){
                    const href = location.href;
                    if (href.includes('accounts.google.com')) return 'login_required';
                    const els = [...document.querySelectorAll('a, button')];
                    const signIn = els.some(el => {
                        const t = (el.innerText || el.getAttribute('aria-label') || '').trim();
                        return /^(로그인|로그인하기|sign ?in)$/i.test(t);
                    });
                    const text = document.body ? document.body.innerText : '';
                    if (signIn || text.includes('로그인하세요') || /sign in to/i.test(text)) return 'login_required';
                    const composer = !!document.querySelector('div[contenteditable="true"], textarea');
                    return composer ? 'logged_in' : 'unknown';
                })()"#,
            )
            .await?;
        Ok(v.as_str().unwrap_or("unknown").to_string())
    }

    pub async fn status(&mut self) -> anyhow::Result<ChromeStatus> {
        let login = if self.cdp.is_some() {
            self.login_state().await.unwrap_or_else(|_| "unknown".into())
        } else {
            "not_running".into()
        };
        let mode = if self.submarine {
            "submarine"
        } else if self.visible {
            "shown"
        } else {
            "hidden"
        };
        Ok(ChromeStatus {
            running: self.cdp.is_some(),
            visible: self.visible,
            mode: mode.to_string(),
            port: self.port,
            login,
        })
    }

    pub fn close(&mut self) {
        if let Some(child) = self.child.as_mut() {
            // Chrome 은 자식 프로세스(tab/renderer)를 많이 띄운다 → 트리 전체를 정리한다.
            #[cfg(windows)]
            {
                let mut tk = std::process::Command::new("taskkill");
                crate::winproc::hide_console(&mut tk);
                let _ = tk
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .output();
            }
            let _ = child.kill();
        }
        self.child = None;
        self.cdp = None;
        self.port = None;
        self.hwnd = None;
    }

    /// CDP Browser.close 로 정상 종료 → 쿠키/세션이 디스크에 기록되게 한다.
    /// (이미 실행 중이던 Chrome 에 붙은 경우(child 없음)는 소유가 아니므로 닫지 않는다)
    pub async fn shutdown(&mut self) {
        if self.child.is_some() {
            if let Some(cdp) = self.cdp.as_mut() {
                let _ = cdp.notify("Browser.close", json!({})).await;
            }
        }
        if let Some(child) = self.child.as_mut() {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if std::time::Instant::now() < deadline => {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    _ => {
                        let _ = child.kill();
                        break;
                    }
                }
            }
        }
        self.child = None;
        self.cdp = None;
        self.port = None;
        self.hwnd = None;
    }
}

fn free_port() -> anyhow::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

/// 같은 프로필로 이미 실행 중인 Chrome 의 원격 디버깅 포트를 찾는다.
/// (wmic 우선, 실패 시 PowerShell 폴백)
fn existing_debug_port(profile: &std::path::Path) -> Option<u16> {
    let profile_s = profile.to_string_lossy().to_string();
    let parse = |text: &str| -> Option<u16> {
        for line in text.lines() {
            if !line.contains(&profile_s) {
                continue;
            }
            if let Some(i) = line.find("--remote-debugging-port=") {
                let num: String = line[i + "--remote-debugging-port=".len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(p) = num.parse::<u16>() {
                    return Some(p);
                }
            }
        }
        None
    };
    let mut wmic = std::process::Command::new("wmic");
    crate::winproc::hide_console(&mut wmic);
    if let Some(p) = wmic
        .args(["process", "where", "name='chrome.exe'", "get", "commandline"])
        .output()
        .ok()
        .and_then(|o| parse(&String::from_utf8_lossy(&o.stdout)))
    {
        return Some(p);
    }
    let mut ps = std::process::Command::new("powershell");
    crate::winproc::hide_console(&mut ps);
    ps
        .args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_Process -Filter \"Name='chrome.exe'\" | ForEach-Object { $_.CommandLine }",
        ])
        .output()
        .ok()
        .and_then(|o| parse(&String::from_utf8_lossy(&o.stdout)))
}

/// 같은 프로필로 실행 중인 chrome.exe 프로세스 ID 목록 (잠수함 모드 창 탐색용).
/// PowerShell 1회 호출로 PID 만 받는다 (프로필 경로로 정확히 필터).
fn profile_chrome_pids(profile: &std::path::Path) -> Vec<u32> {
    let profile_s = profile.to_string_lossy().to_string();
    let filter = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='chrome.exe'\" | Where-Object {{ $_.CommandLine -like '*{}*' }} | ForEach-Object {{ $_.ProcessId }}",
        profile_s.replace('\'', "''")
    );
    let mut ps = std::process::Command::new("powershell");
    crate::winproc::hide_console(&mut ps);
    ps.args(["-NoProfile", "-NonInteractive", "-Command", &filter])
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.trim().parse::<u32>().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Chrome 이 비정상 종료 후 "복구" 창을 띄우지 않도록,
/// 그리고 세션 쿠키(로그인)가 다음 실행에도 남도록 Preferences 를 병합 패치한다.
/// (Chrome 이 실행 중이 아닐 때만 호출해야 한다)
fn patch_preferences(profile: &std::path::Path) {
    let dir = profile.join("Default");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let file = dir.join("Preferences");
    let mut prefs: Value = std::fs::read_to_string(&file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));

    prefs["profile"] = merge_json(
        prefs.get("profile"),
        json!({ "exit_type": "Normal", "exited_cleanly": true }),
    );
    // 5 = New Tab page → "이전 탭 복원" 프롬프트/이어서 하기 옵션이 뜨지 않는다.
    // (로그인 유지·대화 기록은 서버/쿠키 쪽이라 이 설정과 무관하다)
    prefs["session"] = merge_json(prefs.get("session"), json!({ "restore_on_startup": 5 }));

    if let Ok(text) = serde_json::to_string(&prefs) {
        let _ = std::fs::write(&file, text);
    }
    clear_restore_state(profile);
}

/// 강제 종료로 남은 세션 파일을 지워 "페이지 복원" 대화상자를 원천 차단한다.
/// (Sessions/Current·Last Session|Tabs 만 삭제 — 쿠키/로그인은 Network/Cookies 에 있어 보존됨)
fn clear_restore_state(profile: &std::path::Path) {
    let default = profile.join("Default");
    for f in ["Current Session", "Current Tabs", "Last Session", "Last Tabs"] {
        let _ = std::fs::remove_file(default.join(f));
    }
    let _ = std::fs::remove_dir_all(default.join("Sessions"));
}

fn merge_json(base: Option<&Value>, patch: Value) -> Value {
    let mut out = base.cloned().unwrap_or_else(|| json!({}));
    if let (Some(map), Value::Object(p)) = (out.as_object_mut(), patch) {
        for (k, v) in p {
            map.insert(k, v);
        }
    }
    out
}

async fn wait_page_ws(port: u16, timeout: Duration) -> anyhow::Result<String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if tokio::time::Instant::now() > deadline {
            anyhow::bail!("Chrome CDP 엔드포인트 대기 타임아웃 (port {port})");
        }
        if let Ok(resp) = ureq::get(&format!("http://127.0.0.1:{port}/json/list")).call() {
            if let Ok(list) = resp.into_json::<Vec<Value>>() {
                if let Some(ws) = list
                    .iter()
                    .find(|t| t.get("type").and_then(|x| x.as_str()) == Some("page"))
                    .and_then(|t| t.get("webSocketDebuggerUrl"))
                    .and_then(|x| x.as_str())
                {
                    return Ok(ws.to_string());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 Chrome(숨김) 기동 + CDP 평가. `cargo test -- --ignored` 로 실행.
    #[tokio::test]
    #[ignore = "실제 Chrome 기동이 필요"]
    async fn launches_hidden_chrome_and_evals() {
        let paths = Paths::resolve().unwrap();
        paths.ensure().unwrap();
        let mut session = ChromeSession::default();
        session.ensure(&paths, false).await.unwrap();
        session.navigate("about:blank").await.unwrap();
        let sum = session.eval("1+1").await.unwrap();
        assert_eq!(sum.as_i64(), Some(2));
        let ua = session.eval("navigator.userAgent").await.unwrap();
        assert!(ua.as_str().unwrap_or("").contains("Chrome"));
        session.close();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
