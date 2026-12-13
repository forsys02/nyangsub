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

#[derive(Clone)]
pub struct ChromeState {
    pub inner: std::sync::Arc<tokio::sync::Mutex<ChromeSession>>,
}

impl Default for ChromeState {
    fn default() -> Self {
        Self {
            inner: std::sync::Arc::new(tokio::sync::Mutex::new(ChromeSession::default())),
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
    /// 사용자가 [로그인 열기] 등으로 명시적으로 창을 표시한 상태 (페르소나 워밍이 잠수함으로 되돌리지 않음)
    pub manual_visible_override: bool,
    /// 잠수함 스타일을 적용할 Chrome 최상위 창 핸들 (1회 탐색 후 캐시)
    hwnd: Option<isize>,
    pub profile_dir: Option<String>,
    /// 창이 없을 때 저장만 된 표시 모드 (다음 Chrome 기동 시 적용)
    pub pending_mode: Option<String>,
    /// 페르소나 채팅 전용 탭 (자막 작업 탭과 완전 분리)
    persona_target_id: Option<String>,
    persona_session_id: Option<String>,
    /// 릴리 목소리(Muse) 전용 탭 — 요청마다 새 탭을 열지 않고 재사용
    muse_target_id: Option<String>,
    muse_session_id: Option<String>,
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
    // 사용자가 명시적으로 모드를 바꾸거나 복귀했으므로 임시 표시 오버라이드를 해제한다.
    s.manual_visible_override = false;
    // [fix] 설정값 저장은 항상 성공으로 처리한다. 창이 있으면 즉시 적용하고,
    // 창이 없거나 CDP 연결이 끊겼으면(10053 등) 에러를 내지 않고 대기 상태로 남겨
    // 다음에 Chrome이 열릴 때 저장된 모드를 적용한다.
    let alive = s.is_cdp_alive().await;
    if alive {
        if s.set_mode(&mode).await.is_ok() {
            // 즉시 적용에 성공했으면 이전 대기 모드는 소멸한다.
            s.pending_mode = None;
        } else {
            // 적용 도중 연결이 끊겼으면 대기 상태로 전환하고 죽은 CDP/핸들을 비운다.
            s.pending_mode = Some(mode.clone());
            s.reset_connection_state();
        }
    } else {
        if s.cdp.is_some() {
            s.reset_connection_state();
        }
        s.pending_mode = Some(mode.clone());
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
    if visible {
        s.manual_visible_override = true;
    }
    s.ensure(&paths, visible).await.map_err(|e| e.to_string())?;
    // [로그인 열기] 등 명시적 표시 요청 시 이미 실행·잠수함·화면밖이던 창도 반드시 화면 중앙·전면으로 복원
    if visible {
        s.set_mode("shown").await.map_err(|e| e.to_string())?;
        // 명시적 표시 요청이 대기 중이던 모드보다 우선한다.
        s.pending_mode = None;
    }
    // 이미 열린 페르소나 Gemini 탭이 살아있으면 그 탭을 전면 활성화해 바로 로그인/상태를 보여준다.
    let mut activated_gemini = false;
    if visible {
        if let (Some(tid), Some(sid)) = (s.persona_target_id.clone(), s.persona_session_id.clone()) {
            let ok = match s.cdp.as_mut() {
                Some(cdp) => cdp
                    .eval_in_timeout("location.href", &sid, Duration::from_secs(3))
                    .await
                    .ok()
                    .and_then(|v| v.as_str().map(|u| u.contains("gemini.google.com") || u.contains("accounts.google.com")))
                    .unwrap_or(false),
                None => false,
            };
            if ok {
                if let Some(cdp) = s.cdp.as_mut() {
                    let _ = cdp
                        .cmd_timeout("Target.activateTarget", json!({ "targetId": tid }), Duration::from_secs(3))
                        .await;
                    activated_gemini = true;
                }
            }
        }
    }
    if !activated_gemini {
        let cur = match s.cdp.as_mut() {
            Some(cdp) => cdp
                .eval_timeout("location.href", Duration::from_secs(3))
                .await
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            None => String::new(),
        };
        if !cur.contains("gemini.google.com") && !cur.contains("accounts.google.com") {
            s.navigate("https://gemini.google.com/app")
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    s.status().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn chrome_set_visible(
    state: State<'_, ChromeState>,
    visible: bool,
) -> Result<ChromeStatus, String> {
    let mut s = state.inner.lock().await;
    s.manual_visible_override = visible;
    s.set_visible(visible).await.map_err(|e| e.to_string())?;
    s.status().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn chrome_close(
    state: State<'_, ChromeState>,
    paths: State<'_, Paths>,
) -> Result<(), String> {
    let mut s = state.inner.lock().await;
    s.close_profile(&paths.chrome_dir.join("default")).await;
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
    // 창이 없을 때 저장만 된 모드가 있으면, 복원된 Chrome에 지금 적용한다.
    if s.is_running() {
        if let Some(m) = s.pending_mode.take() {
            if s.set_mode(&m).await.is_err() {
                s.pending_mode = Some(m);
            }
        }
    }
    s.status().await.map_err(|e| e.to_string())
}

impl ChromeSession {
    pub fn is_running(&self) -> bool {
        self.cdp.is_some()
    }

    /// CDP WebSocket 및 브라우저 프로세스 생존 여부를 3초 내에 판정한다.
    /// (Browser.getVersion은 브라우저 프로세스가 직접 응답하므로 멈춘 페이지 렌더러의 영향을 받지 않는다)
    pub async fn is_cdp_alive(&mut self) -> bool {
        match self.cdp.as_mut() {
            Some(cdp) => cdp
                .cmd_timeout("Browser.getVersion", json!({}), Duration::from_secs(3))
                .await
                .is_ok(),
            None => false,
        }
    }

    /// 연결이 끊기거나 재연결이 필요할 때 CDP·창 핸들·페르소나 탭 캐시를 함께 비운다.
    pub fn reset_connection_state(&mut self) {
        self.cdp = None;
        self.hwnd = None;
        self.persona_target_id = None;
        self.persona_session_id = None;
        self.muse_target_id = None;
        self.muse_session_id = None;
    }

    /// 현재 페르소나 탭 핸들 캐시를 비우고 가능하면 좀비 타깃을 닫는다.
    pub async fn invalidate_persona_tab(&mut self) {
        if let (Some(cdp), Some(tid)) = (self.cdp.as_mut(), self.persona_target_id.take()) {
            let _ = cdp
                .cmd_timeout(
                    "Target.closeTarget",
                    json!({ "targetId": tid }),
                    Duration::from_secs(3),
                )
                .await;
        }
        self.persona_session_id = None;
    }

    /// 이미 실행 중인 전용 프로필 Chrome 에만 붙는다 (없으면 아무 것도 하지 않는다).
    /// 앱 재시작 후 UI 상태 복원용이며, 새 Chrome 을 띄우지 않는다.
    pub async fn attach_existing(&mut self, paths: &Paths) {
        let profile = paths.chrome_dir.join("default");
        let Some(port) = existing_debug_port(&profile) else {
            return;
        };
        if let Ok(mut cdp) = connect_healthy_page_ws(port, Duration::from_secs(3)).await {
            // 실제 창 위치·잠수함 상태를 읽어 visible/submarine 을 정확히 복원한다.
            let mut real_visible = true;
            if let Ok(info) = cdp
                .cmd_timeout("Target.getTargetInfo", json!({}), Duration::from_secs(3))
                .await
            {
                if let Some(tid) = info
                    .get("targetInfo")
                    .and_then(|t| t.get("targetId"))
                    .and_then(|t| t.as_str())
                {
                    if let Ok(win) = cdp
                        .cmd_timeout(
                            "Browser.getWindowForTarget",
                            json!({ "targetId": tid }),
                            Duration::from_secs(3),
                        )
                        .await
                    {
                        let left = win
                            .pointer("/bounds/left")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let state = win
                            .pointer("/bounds/windowState")
                            .and_then(|v| v.as_str())
                            .unwrap_or("normal");
                        if left < -500 || state == "minimized" {
                            real_visible = false;
                        }
                    }
                }
            }
            self.cdp = Some(cdp);
            self.port = Some(port);
            self.hwnd = None;
            self.profile_dir = Some(profile.to_string_lossy().to_string());
            self.visible = real_visible;
            if let Some(hwnd) = self.chrome_hwnd() {
                self.submarine = crate::winwindow::is_submarine(hwnd);
                if self.submarine {
                    self.visible = false;
                }
            }
        }
    }

    pub async fn ensure(&mut self, paths: &Paths, visible: bool) -> anyhow::Result<()> {
        if self.cdp.is_some() {
            if self.is_cdp_alive().await {
                if visible && (!self.visible || self.submarine) {
                    self.set_mode("shown").await?;
                } else if !visible && self.visible {
                    self.set_visible(false).await?;
                }
                return Ok(());
            }
            // 끊긴 CDP·창 핸들·탭 세션을 깨끗이 비우고 재연결/재기동으로 넘어간다.
            self.reset_connection_state();
        }
        let exe = config::chrome_exe().ok_or_else(|| anyhow::anyhow!("Chrome 미설치"))?;
        let profile = paths.chrome_dir.join("default");
        std::fs::create_dir_all(&profile)?;
        // 🔁 이미 같은 프로필로 Chrome 이 떠 있으면 새로 띄우지 않고 그 CDP 포트에 붙는다.
        //    (새로 띄우면 기존 인스턴스가 프로필을 점유해 실행 즉시 종료 → CDP 대기 타임아웃)
        if let Some(port) = existing_debug_port(&profile) {
            if let Ok(cdp) = connect_healthy_page_ws(port, Duration::from_secs(5)).await {
                self.cdp = Some(cdp);
                self.port = Some(port);
                self.hwnd = None;
                self.profile_dir = Some(profile.to_string_lossy().to_string());
                self.visible = visible;
                if let Some(hwnd) = self.chrome_hwnd() {
                    self.submarine = crate::winwindow::is_submarine(hwnd);
                }
                // 기존 창도 옵션(노출/숨김)대로 위치를 맞춘다.
                if visible {
                    self.set_mode("shown").await?;
                } else {
                    let _ = self.set_visible(false).await;
                }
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
                // [fix] CalculateNativeWinOcclusion: 화면 밖(잠수함) 창을 Chrome 이 '가려짐'으로 판정해
                //   모든 탭을 hidden 으로 만들면 Gemini 가 전송 버튼/Enter 를 무시한다(첫 메시지 실패 원인).
                "--disable-features=Translate,MediaRouter,CalculateNativeWinOcclusion",
                // [fix] 숨김/가려짐 창에서도 렌더러·타이머를 백그라운드로 강등하지 않는다.
                "--disable-backgrounding-occluded-windows",
                "--disable-renderer-backgrounding",
                "--disable-background-timer-throttling",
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
        self.hwnd = None;
        self.profile_dir = Some(profile.to_string_lossy().to_string());
        self.visible = visible;
        self.submarine = false;

        let cdp = connect_healthy_page_ws(port, Duration::from_secs(30)).await?;
        self.cdp = Some(cdp);
        if visible {
            let _ = self.set_mode("shown").await;
        }
        Ok(())
    }

    /// 이미 실행 중인 Chrome 의 현재 표시 모드(표시/숨김/잠수함)를 건드리지 않고 연결만 보장한다.
    /// 새로 띄울 때만 `default_mode` ("shown" | "hidden" | "submarine") 를 적용한다.
    pub async fn ensure_keep_mode(
        &mut self,
        paths: &Paths,
        default_mode: &str,
    ) -> anyhow::Result<()> {
        if self.cdp.is_some() {
            // 브라우저 프로세스 기준으로 초경량(3초) 생존 체크; 끊겼으면 재연결
            if self.is_cdp_alive().await {
                // 살아있으면 대기 중이던 모드를 지금 적용한다 (실패 시 대기 유지).
                if let Some(m) = self.pending_mode.take() {
                    if self.set_mode(&m).await.is_err() {
                        self.pending_mode = Some(m);
                    }
                }
                return Ok(());
            }
            self.reset_connection_state();
        }
        // 창이 없을 때 저장만 된 모드가 있으면 그 모드가 기본값보다 우선한다.
        let mode = self
            .pending_mode
            .take()
            .unwrap_or_else(|| default_mode.to_string());
        let want_visible = mode == "shown";
        self.ensure(paths, want_visible).await?;
        if mode == "submarine" && !self.submarine {
            self.apply_submarine(true);
        }
        Ok(())
    }

    /// 페르소나 채팅용 자동 기동: 이미 떠 있으면 표시 모드를 존중하고,
    /// 안 떠 있으면 잠수함 모드로 조용히 띄운다 (첫 대화 시 손 안 가게).
    /// 사용자가 [로그인 열기]로 명시적으로 연 창(`manual_visible_override`)은 잠수함으로 되돌리지 않는다.
    pub async fn ensure_for_persona(&mut self, paths: &Paths) -> anyhow::Result<()> {
        self.ensure_keep_mode(paths, "submarine").await?;
        if self.cdp.is_some() && !self.manual_visible_override && (self.visible || !self.submarine) {
            self.pending_mode = None;
            let _ = self.set_mode("submarine").await;
        }
        Ok(())
    }

    /// 페르소나 채팅 전용 탭(Target)을 확보하고 flatten `sessionId` 를 돌려준다.
    /// - 기존 살아있는 Gemini 탭을 우선 재사용하고, 응답 없는 좀비 탭은 즉시 닫아 누적을 막는다.
    /// - 숨김/잠수함 창이거나 `activate=true` 면 `background: false` 로 열어 Chrome 158의
    ///   백그라운드 탭 렌더러 동결을 원천 방지한다(잠수함 창은 화면 밖이므로 OS 포커스를 뺏지 않음).
    pub async fn ensure_persona_tab(&mut self, activate: bool) -> anyhow::Result<String> {
        let should_activate = activate || !self.visible;
        if let Some(sid) = self.persona_session_id.clone() {
            let alive = match self.cdp.as_mut() {
                Some(cdp) => cdp
                    .eval_in_timeout("location.href", &sid, Duration::from_secs(3))
                    .await
                    .is_ok(),
                None => false,
            };
            if alive {
                if should_activate {
                    if let (Some(cdp), Some(tid)) = (self.cdp.as_mut(), self.persona_target_id.clone()) {
                        let _ = cdp
                            .cmd_timeout(
                                "Target.activateTarget",
                                json!({ "targetId": tid }),
                                Duration::from_secs(3),
                            )
                            .await;
                    }
                }
                return Ok(sid);
            }
            // 응답 없거나 죽은 이전 탭은 닫아서 좀비 탭이 쌓이지 않게 한다.
            self.invalidate_persona_tab().await;
        }

        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        let main_tid = cdp
            .cmd_timeout("Target.getTargetInfo", json!({}), Duration::from_secs(3))
            .await
            .ok()
            .and_then(|v| {
                v.pointer("/targetInfo/targetId")
                    .and_then(|x| x.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();

        // 기존에 열려 있는 Gemini 페이지 탭이 있으면 정상 탭 1개를 재사용하고, 나머지 좀비/중복 탭은 정리한다.
        let mut reused: Option<(String, String)> = None;
        if let Ok(targets_res) = cdp
            .cmd_timeout("Target.getTargets", json!({}), Duration::from_secs(4))
            .await
        {
            if let Some(infos) = targets_res.get("targetInfos").and_then(|v| v.as_array()) {
                let gemini_tids: Vec<String> = infos
                    .iter()
                    .filter(|t| t.get("type").and_then(|x| x.as_str()) == Some("page"))
                    .filter(|t| {
                        let url = t.get("url").and_then(|x| x.as_str()).unwrap_or("");
                        url.contains("gemini.google.com") || url.contains("accounts.google.com")
                    })
                    .filter_map(|t| t.get("targetId").and_then(|x| x.as_str()).map(str::to_string))
                    .filter(|tid| tid != &main_tid)
                    .collect();

                for tid in gemini_tids {
                    if reused.is_some() {
                        // 중복 누적된 Gemini 탭 정리
                        let _ = cdp
                            .cmd_timeout(
                                "Target.closeTarget",
                                json!({ "targetId": tid }),
                                Duration::from_secs(3),
                            )
                            .await;
                        continue;
                    }
                    if let Ok(att) = cdp
                        .cmd_timeout(
                            "Target.attachToTarget",
                            json!({ "targetId": tid, "flatten": true }),
                            Duration::from_secs(4),
                        )
                        .await
                    {
                        if let Some(sid) = att.get("sessionId").and_then(|v| v.as_str()) {
                            if should_activate {
                                let _ = cdp
                                    .cmd_timeout(
                                        "Target.activateTarget",
                                        json!({ "targetId": tid }),
                                        Duration::from_secs(3),
                                    )
                                    .await;
                            }
                            if cdp
                                .eval_in_timeout("location.href", sid, Duration::from_secs(3))
                                .await
                                .is_ok()
                            {
                                reused = Some((tid, sid.to_string()));
                                continue;
                            }
                        }
                    }
                    // 렌더러가 멈춘 좀비 탭은 즉시 닫는다.
                    let _ = cdp
                        .cmd_timeout(
                            "Target.closeTarget",
                            json!({ "targetId": tid }),
                            Duration::from_secs(3),
                        )
                        .await;
                }
            }
        }

        if let Some((tid, sid)) = reused {
            self.persona_target_id = Some(tid);
            self.persona_session_id = Some(sid.clone());
            return Ok(sid);
        }

        let created = cdp
            .cmd_timeout(
                "Target.createTarget",
                json!({ "url": "https://gemini.google.com/app", "background": !should_activate }),
                Duration::from_secs(10),
            )
            .await?;
        let target_id = created
            .get("targetId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("페르소나 전용 탭 생성 실패"))?
            .to_string();
        if should_activate {
            let _ = cdp
                .cmd_timeout(
                    "Target.activateTarget",
                    json!({ "targetId": target_id }),
                    Duration::from_secs(3),
                )
                .await;
        }
        let attached = cdp
            .cmd_timeout(
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                Duration::from_secs(5),
            )
            .await?;
        let sid = attached
            .get("sessionId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("페르소나 전용 탭 연결 실패"))?
            .to_string();
        self.persona_target_id = Some(target_id);
        self.persona_session_id = Some(sid.clone());
        Ok(sid)
    }


    /// 릴리 목소리용 Muse 탭을 재사용한다. 이미 열린 muse.ai 탭이 있으면 그 탭을 쓰고
    /// (음성 요청으로 쌓인 중복 muse 탭은 정리), 없으면 하나만 연다.
    pub async fn muse_voice_tab(&mut self) -> anyhow::Result<(String, String)> {
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        let mut muse_tids: Vec<String> = Vec::new();
        if let Ok(targets_res) = cdp
            .cmd_timeout("Target.getTargets", json!({}), Duration::from_secs(4))
            .await
        {
            if let Some(infos) = targets_res.get("targetInfos").and_then(|v| v.as_array()) {
                muse_tids = infos
                    .iter()
                    .filter(|t| t.get("type").and_then(|x| x.as_str()) == Some("page"))
                    .filter(|t| {
                        t.get("url")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .contains("muse.ai")
                    })
                    .filter_map(|t| t.get("targetId").and_then(|x| x.as_str()).map(str::to_string))
                    .collect();
            }
        }
        // 캐시된 탭을 우선 재사용, 없으면 첫 muse 탭
        if let Some(cached) = self.muse_target_id.clone() {
            if let Some(pos) = muse_tids.iter().position(|t| t == &cached) {
                let tid = muse_tids.remove(pos);
                muse_tids.insert(0, tid);
            }
        }
        let mut reused: Option<(String, String)> = None;
        for tid in muse_tids {
            if reused.is_some() {
                // 음성 요청으로 쌓인 중복 muse 탭 정리 (전용 프로필 안)
                let _ = cdp
                    .cmd_timeout(
                        "Target.closeTarget",
                        json!({ "targetId": tid }),
                        Duration::from_secs(3),
                    )
                    .await;
                continue;
            }
            if let Ok(att) = cdp
                .cmd_timeout(
                    "Target.attachToTarget",
                    json!({ "targetId": tid, "flatten": true }),
                    Duration::from_secs(4),
                )
                .await
            {
                if let Some(sid) = att.get("sessionId").and_then(|v| v.as_str()) {
                    if cdp
                        .eval_in_timeout("location.href", sid, Duration::from_secs(3))
                        .await
                        .is_ok()
                    {
                        reused = Some((tid, sid.to_string()));
                        continue;
                    }
                }
            }
            // 응답 없는 좀비 탭은 닫고 다음 후보로
            let _ = cdp
                .cmd_timeout(
                    "Target.closeTarget",
                    json!({ "targetId": tid }),
                    Duration::from_secs(3),
                )
                .await;
        }
        if let Some((tid, sid)) = reused {
            eprintln!("[muse-voice] 기존 Muse 탭 재사용");
            // 재사용 탭이 Gemini 탭 뒤에 가려져 hidden 상태가 되지 않도록 활성화
            let _ = cdp
                .cmd_timeout(
                    "Target.activateTarget",
                    json!({ "targetId": tid }),
                    Duration::from_secs(3),
                )
                .await;
            self.muse_target_id = Some(tid.clone());
            self.muse_session_id = Some(sid.clone());
            return Ok((tid, sid));
        }
        let created = cdp
            .cmd_timeout(
                "Target.createTarget",
                json!({ "url": "https://muse.ai", "background": false }),
                Duration::from_secs(10),
            )
            .await?;
        let target_id = created
            .get("targetId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Muse 탭 생성 실패"))?
            .to_string();
        let attached = cdp
            .cmd_timeout(
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                Duration::from_secs(5),
            )
            .await?;
        let sid = attached
            .get("sessionId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Muse 탭 연결 실패"))?
            .to_string();
        self.muse_target_id = Some(target_id.clone());
        self.muse_session_id = Some(sid.clone());
        Ok((target_id, sid))
    }

    /// 서브 타겟(페르소나 전용 탭)을 지정 URL 로 빠르게 이동한다.
    /// (벽시계 상한 25초 + 개별 eval 4초 + 연속 3회 CDP 오류 시 즉시 중단해 락 교착을 차단)
    pub async fn navigate_in(&mut self, session_id: &str, url: &str) -> anyhow::Result<()> {
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        cdp.cmd_in_timeout(
            "Page.navigate",
            json!({ "url": url }),
            session_id,
            Duration::from_secs(15),
        )
        .await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        let mut err_streak: u32 = 0;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(150)).await;
            match cdp
                .eval_in_timeout("document.readyState", session_id, Duration::from_secs(4))
                .await
            {
                Ok(v) => {
                    err_streak = 0;
                    match v.as_str() {
                        Some("complete") | Some("interactive") => return Ok(()),
                        _ => {}
                    }
                }
                Err(e) => {
                    err_streak += 1;
                    if err_streak >= 3 {
                        anyhow::bail!("페르소나 탭 응답 없음 (CDP 오류/타임아웃): {e}");
                    }
                }
            }
        }
        anyhow::bail!("페이지 로드 타임아웃: {url}")
    }

    pub async fn navigate(&mut self, url: &str) -> anyhow::Result<()> {
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        cdp.cmd_timeout("Page.navigate", json!({ "url": url }), Duration::from_secs(15))
            .await?;
        // 무거운 SPA(Gemini)는 콜드 로드에 시간이 걸릴 수 있다 → 벽시계 최대 45초, 연속 3회 오류 시 즉시 중단
        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        let mut err_streak: u32 = 0;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(400)).await;
            match cdp
                .eval_timeout("document.readyState", Duration::from_secs(4))
                .await
            {
                Ok(v) => {
                    err_streak = 0;
                    match v.as_str() {
                        Some("complete") | Some("interactive") => return Ok(()),
                        _ => {}
                    }
                }
                Err(e) => {
                    err_streak += 1;
                    if err_streak >= 3 {
                        anyhow::bail!("페이지 탭 응답 없음 (CDP 오류/타임아웃): {e}");
                    }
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
        // 보이기 전환 시에는 잠수함 확장 스타일(WS_EX_TOOLWINDOW)을 먼저 해제해
        // 작업 표시줄·Alt+Tab 및 OS 창 좌표 갱신이 정상 반영되게 한다.
        if visible {
            self.apply_submarine(false);
        }

        // 🖥️ 실제 모니터 작업 영역을 Win32 API로 즉시 읽어 먹통 렌더러의 영향을 피한다.
        let win_work = crate::winwindow::work_area();
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        let info = cdp
            .cmd_timeout("Target.getTargetInfo", json!({}), Duration::from_secs(5))
            .await?;
        let target_id = info
            .get("targetInfo")
            .and_then(|t| t.get("targetId"))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        let win = cdp
            .cmd_timeout(
                "Browser.getWindowForTarget",
                json!({ "targetId": target_id }),
                Duration::from_secs(5),
            )
            .await?;
        let window_id = win.get("windowId").cloned().unwrap_or(Value::Null);

        let (avail_w, avail_h) = if let Some((_, _, w, h)) = win_work {
            (w as i64, h as i64)
        } else {
            let dims = cdp
                .eval_timeout(
                    "JSON.stringify({w:screen.availWidth||screen.width,h:screen.availHeight||screen.height})",
                    Duration::from_secs(2),
                )
                .await
                .ok()
                .and_then(|v| v.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()))
                .unwrap_or(Value::Null);
            (
                dims.get("w").and_then(|v| v.as_u64()).unwrap_or(1280) as i64,
                dims.get("h").and_then(|v| v.as_u64()).unwrap_or(900) as i64,
            )
        };
        let width = (avail_w - 80).clamp(640, 1280);
        let height = (avail_h - 120).clamp(480, 900);
        let (left, top) = if visible {
            let base_x = win_work.map(|(x, _, _, _)| x as i64).unwrap_or(0);
            let base_y = win_work.map(|(_, y, _, _)| y as i64).unwrap_or(0);
            (base_x + (avail_w - width) / 2, base_y + 40)
        } else {
            (-3000, -3000)
        };
        let bounds_res = cdp
            .cmd_timeout(
                "Browser.setWindowBounds",
                json!({
                    "windowId": window_id,
                    "bounds": { "windowState": "normal", "left": left, "top": top, "width": width, "height": height }
                }),
                Duration::from_secs(5),
            )
            .await;
        if visible {
            let _ = cdp
                .cmd_timeout("Page.bringToFront", json!({}), Duration::from_secs(3))
                .await;
            self.visible = true;
            // Win32 물리 좌표 이동 + 전면 복원으로 DPI/잠수함 해제 후에도 반드시 눈에 보이게 보장한다.
            if let Some(hwnd) = self.chrome_hwnd() {
                crate::winwindow::set_submarine(hwnd, false);
                crate::winwindow::move_and_show_front(
                    hwnd,
                    left as i32,
                    top as i32,
                    width as i32,
                    height as i32,
                );
            } else {
                bounds_res?;
            }
        } else {
            bounds_res?;
            self.visible = false;
            if self.submarine {
                // 숨김 상태에서도 잠수함 모드는 유지한다 (Alt+Tab 목록 갱신 포함).
                self.apply_submarine(true);
            }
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

    /// 잠수함 스타일을 적용할 Chrome 최상위 창 핸들을 찾는다 (유효성 검증 후 캐시).
    fn chrome_hwnd(&mut self) -> Option<isize> {
        if let Some(h) = self.hwnd {
            if crate::winwindow::is_valid_window(h) {
                return Some(h);
            }
            self.hwnd = None;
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
        // [fix] 페르소나 탭이 있으면 그 탭 기준으로 로그인 상태를 판정한다.
        //   기존엔 브라우저 기본 타깃(about:blank 등)을 검사해 정상 로그인 상태에서도
        //   'unknown' 이 나와 UI 에 "로그인 필요" 칩이 계속 남았다.
        let persona_sid = self.persona_session_id.clone();
        let cdp = self.cdp.as_mut().ok_or_else(|| anyhow::anyhow!("Chrome 미실행"))?;
        let js = r#"(function(){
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
                })()"#;
        let v = match persona_sid {
            Some(sid) => cdp.eval_in_timeout(js, &sid, Duration::from_secs(3)).await.ok(),
            None => cdp.eval_timeout(js, Duration::from_secs(3)).await.ok(),
        }
        .unwrap_or(Value::Null);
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

    pub fn has_owned_child(&self) -> bool {
        self.child.is_some()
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
        // 기존 고아 Chrome 에 붙은 경우(child 없음)에도 전용 프로필 프로세스를 실제로 정리한다.
        if let Some(profile) = self.profile_dir.clone() {
            kill_profile_chrome_pids(std::path::Path::new(&profile));
        }
        self.child = None;
        self.port = None;
        self.manual_visible_override = false;
        self.reset_connection_state();
    }

    /// [크롬종료] 전용: CDP Browser.close 로 정상 종료 시도 후, 해당 전용 프로필의 잔여 고아 프로세스까지 완전 종료.
    pub async fn close_profile(&mut self, default_profile: &std::path::Path) {
        if let Some(cdp) = self.cdp.as_mut() {
            let _ = cdp.notify("Browser.close", json!({})).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        let target_profile = self
            .profile_dir
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| default_profile.to_path_buf());
        self.close();
        kill_profile_chrome_pids(&target_profile);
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
        self.port = None;
        self.manual_visible_override = false;
        self.reset_connection_state();
    }
}

fn kill_profile_chrome_pids(profile: &std::path::Path) {
    #[cfg(windows)]
    {
        for pid in profile_chrome_pids(profile) {
            let mut tk = std::process::Command::new("taskkill");
            crate::winproc::hide_console(&mut tk);
            let _ = tk.args(["/PID", &pid.to_string(), "/T", "/F"]).output();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = profile;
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

/// /json/list 에서 살아있는(eval 응답하는) page 타깃을 골라 CDP 연결한다.
/// - `about:blank` 를 우선 선택해 제어 채널이 무거운 SPA/동결 렌더러에 묶이지 않게 한다.
/// - 모든 기존 페이지가 응답 없으면 첫 소켓으로 새 `about:blank` 탭을 만들어 붙는다.
async fn connect_healthy_page_ws(port: u16, timeout: Duration) -> anyhow::Result<Cdp> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if tokio::time::Instant::now() > deadline {
            anyhow::bail!("Chrome CDP 엔드포인트 대기 타임아웃 (port {port})");
        }
        if let Ok(resp) = ureq::get(&format!("http://127.0.0.1:{port}/json/list"))
            .timeout(Duration::from_secs(2))
            .call()
        {
            if let Ok(list) = resp.into_json::<Vec<Value>>() {
                let mut pages: Vec<(bool, String)> = list
                    .iter()
                    .filter(|t| t.get("type").and_then(|x| x.as_str()) == Some("page"))
                    .filter_map(|t| {
                        let ws = t.get("webSocketDebuggerUrl")?.as_str()?.to_string();
                        let url = t.get("url").and_then(|x| x.as_str()).unwrap_or("");
                        let prefer = url == "about:blank" || url.starts_with("chrome://newtab");
                        Some((prefer, ws))
                    })
                    .collect();
                // about:blank / newtab 을 앞으로 정렬 (가볍고 멈추지 않음)
                pages.sort_by_key(|(prefer, _)| !*prefer);

                let mut fallback_ws: Option<String> = None;
                for (_, ws) in pages {
                    if fallback_ws.is_none() {
                        fallback_ws = Some(ws.clone());
                    }
                    if let Ok(mut cdp) = Cdp::connect(&ws).await {
                        if cdp
                            .eval_timeout("1", Duration::from_secs(2))
                            .await
                            .is_ok()
                        {
                            return Ok(cdp);
                        }
                    }
                }
                // 기존 탭들이 전부 멈춰있다면 첫 소켓(브라우저 프로세스)으로 새 about:blank 탭을 생성
                if let Some(ws) = fallback_ws {
                    if let Ok(mut cdp) = Cdp::connect(&ws).await {
                        if let Ok(created) = cdp
                            .cmd_timeout(
                                "Target.createTarget",
                                json!({ "url": "about:blank" }),
                                Duration::from_secs(4),
                            )
                            .await
                        {
                            if let Some(new_tid) =
                                created.get("targetId").and_then(|v| v.as_str())
                            {
                                let new_ws =
                                    format!("ws://127.0.0.1:{port}/devtools/page/{new_tid}");
                                if let Ok(new_cdp) = Cdp::connect(&new_ws).await {
                                    return Ok(new_cdp);
                                }
                            }
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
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
