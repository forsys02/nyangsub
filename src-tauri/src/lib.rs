mod alias;
mod audio;
mod cdp;
mod chrome;
mod config;
mod db;
mod deps;
mod harvest;
mod ingest;
mod mcp;
mod models;
mod persona;
mod potplayer;
mod preview;
mod quota;
mod queue;
mod rclone_setup;
mod review;
mod skill;
mod spark;
mod subs;
mod ui_commands;
mod usage;
mod winproc;
mod winwindow;
mod youtube;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

/// Bring the main window to the front, robustly.
/// Reproduced: a window hidden without the app's own hide() call does NOT
/// come back with Tauri unminimize()/show()/set_focus() alone, while a
/// minimized window does. So after the Tauri calls, also restore the raw
/// HWND directly (ShowWindow SW_RESTORE + SetForegroundWindow), which was
/// verified to work on the exact hidden window.
fn bring_main_to_front(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    if let Some(hwnd) = winwindow::find_main_window() {
        winwindow::bring_to_front(hwnd);
    }
}

/// 트레이로 숨기지 않고 앱을 즉시 완전 종료한다.
/// `app.exit(0)`은 `RunEvent::Exit`을 거쳐 MCP 서버 정리 및 DB 체크포인트 후 종료된다.
#[tauri::command]
fn app_force_quit(app: tauri::AppHandle) {
    app.exit(0);
}

pub fn run() {
    tauri::Builder::default()
        // 두 번째 인스턴스는 새 창을 띄우지 않고 기존 창을 앞으로 가져온다.
        // (같은 SQLite DB·Chrome 프로필을 두 프로세스가 동시에 쓰는 사고 방지)
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            bring_main_to_front(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let paths = config::Paths::resolve().map_err(|e| e.to_string())?;
            paths.ensure().map_err(|e| e.to_string())?;
            skill::ensure_skill_file(&paths.skill_dir).map_err(|e| e.to_string())?;
            let database = db::Db::open(&paths.db_file()).map_err(|e| e.to_string())?;
            let _ = database.ensure_default_account(&paths.chrome_dir.join("default").to_string_lossy());
            app.manage(database);
            let deps_paths = paths.clone();
            app.manage(paths);
            app.manage(chrome::ChromeState::default());
            app.manage(mcp::McpState::default());
            app.manage(persona::PersonaRuntime::default());

            // 🐾 시스템 트레이 아이콘 (MCP 서버 백그라운드 유지용)
            if let Ok(item_show) = MenuItem::with_id(app, "tray_show", "냥자막 열기", true, None::<&str>) {
                if let (Ok(item_mcp), Ok(item_quit)) = (
                    MenuItem::with_id(app, "tray_mcp_toggle", "MCP 서버 켜기 / 끄기", true, None::<&str>),
                    MenuItem::with_id(app, "tray_quit", "완전 종료", true, None::<&str>),
                ) {
                    if let Ok(menu) = Menu::with_items(app, &[&item_show, &item_mcp, &item_quit]) {
                        let mut builder = TrayIconBuilder::with_id("nyangsub-tray")
                            .menu(&menu)
                            .tooltip("냥자막 (NyangSub)")
                            .show_menu_on_left_click(false)
                            .on_menu_event(|app, event| match event.id.as_ref() {
                                "tray_show" => bring_main_to_front(app),
                                "tray_mcp_toggle" => {
                                    let handle = app.clone();
                                    tauri::async_runtime::spawn(async move {
                                        let db = handle.state::<db::Db>();
                                        let paths = handle.state::<config::Paths>();
                                        let mcp = handle.state::<mcp::McpState>();
                                        let _ = mcp.toggle(&db, &paths, Some(&handle)).await;
                                    });
                                }
                                "tray_quit" => app.exit(0),
                                _ => {}
                            })
                            .on_tray_icon_event(|tray, event| {
                                if let TrayIconEvent::Click {
                                    button: MouseButton::Left,
                                    button_state: MouseButtonState::Up,
                                    ..
                                } = event
                                {
                                    let app = tray.app_handle();
                                    bring_main_to_front(app);
                                }
                            });
                        if let Some(icon) = app.default_window_icon() {
                            builder = builder.icon(icon.clone());
                        }
                        let _ = builder.build(app);
                    }
                }
            }

            // 필수 외부 도구(rclone·ffmpeg) 자동 준비 — exe 하나만 배포해도 첫 실행 시 내려받는다.
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    use tauri::Emitter;
                    let need = ["rclone", "ffmpeg", "ffprobe"]
                        .iter()
                        .any(|n| deps::find_tool(&deps_paths, n).is_none());
                    if !need {
                        return;
                    }
                    let _ = handle.emit(
                        "deps-status",
                        serde_json::json!({
                            "phase": "start",
                            "message": "필수 도구(rclone·ffmpeg)를 내려받는 중입니다… 잠시만 기다려 주세요"
                        }),
                    );
                    let report = deps::ensure_all(&deps_paths);
                    let phase = if report.failed.is_empty() { "done" } else { "failed" };
                    let _ = handle.emit(
                        "deps-status",
                        serde_json::json!({ "phase": phase, "message": report.message }),
                    );
                });
            }
            queue::spawn_maintenance(app.handle().clone());
            harvest::spawn_watcher(app.handle().clone());
            usage::spawn_watcher(app.handle().clone());
            mcp::spawn_autostart(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let hide_to_tray = app
                    .try_state::<db::Db>()
                    .map(|db| {
                        let cfg = mcp::McpState::load_config(&db);
                        if !cfg.close_to_tray {
                            return false;
                        }
                        // 실제 가동 상태 우선 (시작 실패·크래시 시엔 트레이로 숨기지 않음)
                        match app.try_state::<mcp::McpState>() {
                            Some(st) => st.is_running_quick().unwrap_or(cfg.enabled),
                            None => cfg.enabled,
                        }
                    })
                    .unwrap_or(false);
                if hide_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            db::list_jobs,
            db::list_events,
            db::clear_completed_jobs,
            db::delete_job,
            db::clear_events,
            db::mark_running,
            ingest::ingest_paths,
            audio::prepare_jobs,
            audio::prepare_job,
            queue::sweep_cache,
            queue::reconcile_now,
            chrome::chrome_launch,
            chrome::chrome_set_visible,
            chrome::chrome_close,
            chrome::chrome_status,
            chrome::chrome_visible_pref_get,
            chrome::chrome_visible_pref_set,
            chrome::chrome_visibility_get,
            chrome::chrome_visibility_set,
            spark::spark_dispatch,
            models::scan_models,
            quota::accounts_status,
            quota::set_model_pref,
            quota::clear_account_block,
            harvest::harvest_now,
            harvest::finish_empty,
            harvest::auto_delete_chat_get,
            harvest::auto_delete_chat_set,
            harvest::delete_chat_cmd,
            harvest::purge_chats_cmd,
            potplayer::potplayer_current,
            skill::skill_preview,
            skill::verify_skill,
            skill::mark_skill_installed,
            ui_commands::review_srt_cmd,
            ui_commands::ask_file_cmd,
            ui_commands::skill_update_cmd,
            ui_commands::skill_sync_cmd,
            ui_commands::fetch_latest_cmd,
            ui_commands::open_in_explorer,
            ui_commands::open_url,
            ui_commands::open_overlay_preview,
            ui_commands::play_media,
            rclone_setup::rclone_status,
            rclone_setup::rclone_saved_account,
            rclone_setup::rclone_setup,
            rclone_setup::rclone_add_account,
            rclone_setup::rclone_list_details,
            rclone_setup::rclone_select_remote,
            rclone_setup::rclone_delete_remote,
            rclone_setup::rclone_save_conf,
            youtube::add_youtube_link,
            youtube::generate_youtube_html,
            youtube::open_in_browser,
            usage::usage_status,
            mcp::mcp_get_config,
            mcp::mcp_save_config,
            mcp::mcp_status,
            mcp::mcp_toggle,
            mcp::mcp_start,
            mcp::mcp_stop,
            mcp::mcp_regenerate_token,
            mcp::mcp_toggle_cua,
            mcp::mcp_logs,
            mcp::mcp_clear_logs,
            mcp::mcp_ensure_cloudflared,
            mcp::mcp_add_firewall_rule,
            mcp::mcp_auto_detect_cert,
            mcp::mcp_tailscale_diagnose,
            mcp::mcp_tailscale_install,
            mcp::mcp_tailscale_up,
            mcp::mcp_cua_status,
            mcp::mcp_install_cua_driver,
            mcp::mcp_run_pc_tool,
            persona::persona_list_sessions,
            persona::persona_create_session,
            persona::persona_update_session,
            persona::persona_delete_session,
            persona::persona_list_messages,
            persona::persona_delete_message,
            persona::persona_delete_messages_from,
            persona::persona_list_presets,
            persona::persona_save_preset,
            persona::persona_delete_preset,
            persona::persona_list_memories,
            persona::persona_add_memory,
            persona::persona_delete_memory,
            persona::persona_compress_session,
            persona::persona_list_voices,
            persona::persona_read_image,
            persona::persona_save_clipboard_image,
            persona::persona_capture_screen_preview,
            persona::persona_tts_config_get,
            persona::persona_tts_config_set,
            persona::persona_user_name_get,
            persona::persona_user_name_set,
            persona::persona_synthesize_speech,
            persona::persona_muse_voice,
            persona::persona_cancel_turn,
            persona::persona_warm_session,
            persona::persona_bootstrap_session,
            persona::persona_send_message,
            app_force_quit
        ])
        .build(tauri::generate_context!())
        .expect("냥자막 실행 중 오류")
        .run(|handle, event| {
            // 종료 직전 MCP 정리 + WAL 체크포인트 → 재시작 후에도 작업 큐와 MCP 설정이 그대로 이어진다.
            // [수정] 런타임 안에서 block_on 하지 않고 동기 정리(터널은 taskkill)로 데드락 위험 제거.
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(chrome) = handle.try_state::<chrome::ChromeState>() {
                    if let Ok(mut guard) = chrome.inner.try_lock() {
                        if guard.has_owned_child() {
                            guard.close();
                        }
                    }
                }
                if let Some(mcp) = handle.try_state::<mcp::McpState>() {
                    mcp.shutdown_blocking();
                }
                if let Some(db) = handle.try_state::<db::Db>() {
                    let _ = db.checkpoint();
                }
            }
        });
}

/// CLI: /srt 자동완성이 뜨는지 확인 (스킬 등록 상태 점검).
pub fn skill_check_flow() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        if let Err(e) = session.ensure(&paths, false).await {
            println!("Chrome 기동 실패: {e}");
            std::process::exit(1);
        }
        if let Err(e) = session.navigate("https://gemini.google.com/app").await {
            println!("페이지 이동 실패: {e}");
        }
        println!("login: {}", session.login_state().await.unwrap_or_default());
        // 컴포저 포커스 후 사람처럼 한 글자씩 입력 (슬래시 메뉴/자동완성은 key 이벤트에 반응)
        let focused = session
            .eval(
                r#"(function(){
                    const el=document.querySelector('div[contenteditable="true"]')||document.querySelector('textarea');
                    if(!el) return false;
                    el.focus();
                    return document.activeElement===el;
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("composer_focused={focused}");
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        // 이전 드래프트가 남아 있으면 슬래시 메뉴가 열리지 않는다 → 먼저 비운다
        let cleared = session
            .eval(
                r#"(function(){
                    const el=document.querySelector('div[contenteditable="true"]')||document.querySelector('textarea');
                    if(!el) return 'no-el';
                    el.focus();
                    document.execCommand('selectAll', false, null);
                    document.execCommand('delete', false, null);
                    return (el.innerText||el.value||'').trim().length;
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("composer_after_clear_len={cleared}");
        let popup_query = r#"(function(){
            const nodes=[...document.querySelectorAll('[role="option"], [role="menuitem"], [role="listbox"], [role="menu"], li, [class*="suggest"], [class*="autocomplete"], [class*="command"], [class*="menu"], [class*="popup"]')];
            const items=nodes.map(n=>(n.innerText||'').trim()).filter(t=>t && t.length<200);
            return JSON.stringify([...new Set(items)].slice(0,25));
        })()"#;
        // 검증된 주입 방식(execCommand + InputEvent/change 디스패치)으로 /srt 입력
        let st = fill_control(&mut session, 0, "/srt").await;
        println!("fill_composer={st}");
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let raw = session.eval(popup_query).await.unwrap_or_default();
        println!("autocomplete={}", raw.as_str().unwrap_or("[]"));
        let composer = session
            .eval(
                r#"(function(){
                    const el=document.querySelector('div[contenteditable="true"]')||document.querySelector('textarea');
                    return el ? (el.innerText||el.value||'') : '';
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("composer={:?}", composer.as_str().unwrap_or(""));
        let shot = {
            let cdp = session.cdp().await.expect("cdp");
            cdp.cmd("Page.captureScreenshot", serde_json::json!({ "format": "png" }))
                .await
        };
        if let Ok(v) = shot {
            if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
                let out = paths.data_dir.join("skill_probe.png.b64");
                if std::fs::write(&out, b64).is_ok() {
                    println!("screenshot-b64={}", out.display());
                }
            }
        }
        if let Ok(cdp) = session.cdp().await {
            let _ = cdp.press_escape().await;
        }
        session.shutdown().await;
    });
}

/// 최근 대화에서 가명 SRT 를 브라우저로 직접 내려받아 원본 옆에 배치한다.
/// (구드 수신이 불가할 때의 대안 경로 — rclone 계정과 Chrome 계정이 다를 수 있음)
pub fn fetch_latest_srt(alias: &str) {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        let _ = session.navigate("https://gemini.google.com/app").await;
        settle(&mut session).await;
        let opened = session
            .eval(
                r#"(function(){
                    const links=[...document.querySelectorAll('a')].filter(a=>(a.getAttribute('href')||'').includes('/app/'));
                    if(!links.length) return false;
                    links[0].click(); return true;
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("opened_latest={opened}");
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;

        if let Ok(cdp) = session.cdp().await {
            let _ = cdp
                .cmd(
                    "Page.setDownloadBehavior",
                    serde_json::json!({
                        "behavior": "allow",
                        "downloadPath": paths.cache_dir.to_string_lossy()
                    }),
                )
                .await;
        }
        // 대화에 있는 드라이브 링크를 모아 직접 다운로드 URL로 변환한다
        let hrefs_raw = session
            .eval(
                r#"(function(){
                    return JSON.stringify([...document.querySelectorAll('a')]
                        .map(a=>a.getAttribute('href')||'')
                        .filter(h=>/drive\.google\.com|export=download/.test(h))
                        .slice(0,10));
                })()"#,
            )
            .await
            .unwrap_or_default();
        let hrefs: Vec<String> = serde_json::from_str(hrefs_raw.as_str().unwrap_or("[]")).unwrap_or_default();
        println!("drive_links={hrefs:?}");
        let id_of = |h: &str| -> Option<String> {
            for pat in ["/d/", "id="] {
                if let Some(i) = h.find(pat) {
                    let rest = &h[i + pat.len()..];
                    let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
                    if id.len() > 10 {
                        return Some(id);
                    }
                }
            }
            None
        };
        let direct = hrefs
            .iter()
            .find(|h| h.contains("export=download"))
            .cloned()
            .or_else(|| {
                hrefs.iter().find_map(|h| {
                    id_of(h).map(|id| format!("https://drive.google.com/uc?export=download&id={id}"))
                })
            });
        let Some(url) = direct else {
            println!("직접 다운로드 링크 없음");
            session.shutdown().await;
            return;
        };
        println!("download_url={url}");
        if let Ok(cdp) = session.cdp().await {
            let _ = cdp.cmd("Page.navigate", serde_json::json!({ "url": url })).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(12)).await;

        // 내려받은 SRT 찾아 원본 옆(.ko.srt)으로 이동
        let got = std::fs::read_dir(&paths.cache_dir).ok().map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("srt")).unwrap_or(false)
                })
                .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        });
        let Some(Some(file)) = got else {
            println!("SRT NOT FOUND in cache");
            session.shutdown().await;
            return;
        };
        let source: Option<String> = session
            .eval(&format!(
                r#"(function(){{ return (window.__nyangsub_src || ''); }})()"#
            ))
            .await
            .ok()
            .and_then(|v| v.as_str().map(str::to_string));
        let _ = source;
        // 원본 경로는 DB 의 alias 매핑에서 찾는다
        let db = db::Db::open(&paths.db_file()).expect("DB");
        let target = db
            .job_source_by_alias(alias)
            .ok()
            .flatten()
            .map(std::path::PathBuf::from);
        let dest = match target {
            Some(src) => {
                let dir = src.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| paths.cache_dir.clone());
                let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let mut out = dir.join(format!("{stem}.srt"));
                let mut n = 2;
                while out.exists() {
                    out = dir.join(format!("{stem}.{n}.srt"));
                    n += 1;
                }
                out
            }
            None => paths.cache_dir.join(format!("{alias}.srt")),
        };
        match std::fs::rename(&file, &dest).or_else(|_| std::fs::copy(&file, &dest).map(|_| ())) {
            Ok(_) => println!("SRT PLACED: {}", dest.display()),
            Err(e) => println!("move 실패: {e} ({})", file.display()),
        }
        session.shutdown().await;
    });
}

/// Google Drive 커넥터 연결 시도: 맞춤설정 → 커넥터 → Drive 연결.
pub fn drive_connect() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        let _ = session.navigate("https://gemini.google.com/app").await;
        settle(&mut session).await;
        let a = click_exact_text(&mut session, "맞춤설정").await;
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let b = click_exact_text(&mut session, "커넥터").await;
        tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
        println!("open_connectors: 맞춤설정={a} 커넥터={b}");
        let body = session
            .eval("(document.body?document.body.innerText:'').slice(0,2500)")
            .await
            .unwrap_or_default();
        println!("--- connectors ---\n{}", body.as_str().unwrap_or(""));

        // Drive 행의 연결 버튼 클릭 시도
        let clicked = session
            .eval(
                r#"(function(){
                    const rows=[...document.querySelectorAll('*')].filter(el=>el.childElementCount<=3 && /Drive/.test(el.innerText||''));
                    for (const row of rows) {
                        const scope=row.closest('li, [role="listitem"], section, div[class]') || row;
                        const btn=[...scope.querySelectorAll('button, [role="button"], a')].find(b=>/연결|connect/i.test((b.innerText||'')+(b.getAttribute('aria-label')||'')));
                        if (btn) { btn.click(); return 'clicked:' + ((btn.innerText||btn.getAttribute('aria-label')||'').trim().slice(0,30)); }
                    }
                    return 'no-connect-button';
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("drive_connect_click={clicked}");
        tokio::time::sleep(std::time::Duration::from_millis(3000)).await;
        let after = session
            .eval("(document.body?document.body.innerText:'').slice(0,2000)")
            .await
            .unwrap_or_default();
        println!("--- after click ---\n{}", after.as_str().unwrap_or(""));
        let shot = {
            let cdp = session.cdp().await.expect("cdp");
            cdp.cmd("Page.captureScreenshot", serde_json::json!({ "format": "png" }))
                .await
        };
        if let Ok(v) = shot {
            if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
                let out = paths.data_dir.join("drive_connect.png.b64");
                if std::fs::write(&out, b64).is_ok() {
                    println!("screenshot-b64={}", out.display());
                }
            }
        }
        session.shutdown().await;
    });
}

/// 최근 대화 진단: 사이드바 최근 채팅 첫 항목을 열고 본문을 덤프한다.
pub fn chat_probe() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        let _ = session.navigate("https://gemini.google.com/app").await;
        settle(&mut session).await;
        let clicked = session
            .eval(
                r#"(function(){
                    const links=[...document.querySelectorAll('a')].filter(a=>(a.getAttribute('href')||'').includes('/app/'));
                    if(!links.length) return 'none';
                    links[0].click();
                    return links[0].getAttribute('href') || 'clicked';
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("opened={}", clicked.as_str().unwrap_or(""));
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        let text = session
            .eval("(document.body?document.body.innerText:'').slice(-3500)")
            .await
            .unwrap_or_default();
        println!("--- conversation tail ---\n{}", text.as_str().unwrap_or(""));
        let shot = {
            let cdp = session.cdp().await.expect("cdp");
            cdp.cmd("Page.captureScreenshot", serde_json::json!({ "format": "png" }))
                .await
        };
        if let Ok(v) = shot {
            if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
                let out = paths.data_dir.join("chat_probe.png.b64");
                if std::fs::write(&out, b64).is_ok() {
                    println!("screenshot-b64={}", out.display());
                }
            }
        }
        session.shutdown().await;
    });
}

/// 업로드 단계 진단: 파일 인풋에 MP3 를 주입하고 30초간 DOM 반응을 관찰한다.
pub fn upload_probe(file: &str) {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        let _ = session.navigate("https://gemini.google.com/app").await;
        settle(&mut session).await;
        println!("login: {}", session.login_state().await.unwrap_or_default());

        let cdp = session.cdp().await.expect("cdp");
        let mut obj = cdp
            .eval_object("document.querySelector('input[type=file]')")
            .await
            .unwrap_or(None);
        if obj.is_none() {
            let clicked = cdp
                .eval(
                    r#"(function(){
                        const b=[...document.querySelectorAll('button')].find(x=>/upload|업로드|파일|첨부/i.test((x.getAttribute('aria-label')||'')+x.innerText));
                        if(!b) return false; b.click(); return true;
                    })()"#,
                )
                .await
                .unwrap_or_default();
            println!("upload_button_clicked={clicked}");
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            obj = cdp
                .eval_object("document.querySelector('input[type=file]')")
                .await
                .unwrap_or(None);
        }
        let Some(obj) = obj else {
            println!("NO FILE INPUT");
            session.shutdown().await;
            return;
        };
        let set = cdp
            .cmd(
                "DOM.setFileInputFiles",
                serde_json::json!({ "files": [file], "objectId": obj }),
            )
            .await;
        println!("set_file_input={:?}", set.map(|_| "ok"));
        for i in 0..15 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let dump = session
                .eval(
                    r#"(function(){
                        const els=[...document.querySelectorAll('*')];
                        const busy = !!document.querySelector('[role="progressbar"]')
                            || els.some(e=>e.childElementCount===0 && /uploading|업로드 중/i.test(e.innerText||''));
                        const chip = els.some(e=>e.childElementCount===0 && /\.mp3/i.test(e.innerText||''));
                        const tail = (document.body?document.body.innerText:'').slice(-300);
                        return JSON.stringify({ busy, chip, tail });
                    })()"#,
                )
                .await
                .unwrap_or_default();
            println!("poll[{i}]={}", dump.as_str().unwrap_or(""));
        }
        let shot = {
            let cdp = session.cdp().await.expect("cdp");
            cdp.cmd("Page.captureScreenshot", serde_json::json!({ "format": "png" }))
                .await
        };
        if let Ok(v) = shot {
            if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
                let out = paths.data_dir.join("upload_probe.png.b64");
                if std::fs::write(&out, b64).is_ok() {
                    println!("screenshot-b64={}", out.display());
                }
            }
        }
        session.shutdown().await;
    });
}

/// CLI: SRT 를 원본 미디어의 VAD 음성 구간과 대조해 검수 결과를 JSON 으로 출력한다.
pub fn review_flow(srt_path: &str, media: &str) {
    let paths = config::Paths::resolve().expect("경로");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let text = std::fs::read_to_string(srt_path).unwrap_or_default();
        let media_path = std::path::Path::new(media);
        let duration = ingest::probe_duration(&paths.ffprobe(), media_path)
            .await
            .unwrap_or(0.0);
        let speech = review::detect_speech(&paths.ffmpeg(), media_path, duration).await;
        let r = review::review(&text, &speech, duration);
        println!(
            "{}",
            serde_json::to_string_pretty(&r).unwrap_or_default()
        );
        println!("VERDICT: {}", r.verdict);
    });
}

/// CLI: 파일의 프롬프트를 Gemini 에 보내고 답변이 안정될 때까지 읽어 출력한다 (스킬 개선 논의용).
pub fn ask_flow(prompt_file: &str) {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let prompt = std::fs::read_to_string(prompt_file).expect("프롬프트 파일 읽기");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        if let Err(e) = session.navigate("https://gemini.google.com/app").await {
            println!("페이지 이동 실패: {e}");
        }
        settle(&mut session).await;

        let injected = {
            let cdp = session.cdp().await.expect("cdp");
            crate::spark::inject_prompt(cdp, &prompt).await
        };
        println!("inject: {:?}", injected);
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        {
            let cdp = session.cdp().await.expect("cdp");
            let _ = cdp.press_enter().await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        {
            let cdp = session.cdp().await.expect("cdp");
            if !crate::spark::composer_empty(cdp).await.unwrap_or(false) {
                let clicked = crate::spark::click_send(cdp).await.unwrap_or(false);
                println!("전송 버튼 폴백: {clicked}");
            }
        }

        // 답변이 안정될 때까지 (최대 4분) 본문을 읽는다
        let mut last = String::new();
        let mut stable = 0;
        for i in 0..48 {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let tail = session
                .eval("(document.body?document.body.innerText:'').slice(-8000)")
                .await
                .map(|v| v.as_str().unwrap_or("").to_string())
                .unwrap_or_default();
            if i > 1 && tail == last {
                stable += 1;
                if stable >= 3 {
                    break;
                }
            } else {
                stable = 0;
            }
            last = tail;
        }
        let out = paths.data_dir.join("ask_reply.txt");
        let _ = std::fs::write(&out, &last);
        println!("reply-saved={}", out.display());
        session.shutdown().await;
    });
}

/// CLI: 구드 수신 1회 실행 (sent 작업의 SRT 조회·배치).
pub fn harvest_flow() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let db = db::Db::open(&paths.db_file()).expect("DB");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let chrome = chrome::ChromeState::default();
        let h = harvest::harvest_impl(&db, &paths, Some(&chrome), true).await;
        {
            let mut g = chrome.inner.lock().await;
            g.shutdown().await;
        }
        println!(
            "harvest: checked={} harvested={} pending={} failed={} msg={:?}",
            h.checked, h.harvested, h.pending, h.failed, h.message
        );
    });
}

/// CLI E2E: 수집 → MP3 준비 → (로그인된) 숨김 Chrome 으로 스파크 전송까지.
pub fn dispatch_flow(media: &str) {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let db = db::Db::open(&paths.db_file()).expect("DB");
    let _ = db.ensure_default_account(&paths.chrome_dir.join("default").to_string_lossy());
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let ingest =
            ingest::ingest_impl(&db, vec![media.to_string()]).await;
        println!(
            "ingest : scanned={} added={} skipped={} errors={:?}",
            ingest.scanned, ingest.added, ingest.skipped, ingest.errors
        );
        // CLI 는 바로 다음 단계(준비/전송)가 이어지므로 세부 정보를 동기로 채운다.
        ingest::fill_details(&db, &paths, &ingest.added_jobs, || {}).await;
        let prep = audio::prepare_impl(&db, &paths).await;
        println!(
            "prepare: jobs={} extracted={} reused={} blocked={} failed={}",
            prep.jobs, prep.extracted, prep.reused_parts, prep.blocked, prep.failed
        );
        let jobs = db.jobs_by_state("extracted").unwrap_or_default();
        // 🎯 방금 넣은 미디어의 작업을 우선 선택한다 (retry_wait 포함).
        //    기존에는 extracted 목록의 마지막 항목을 무조건 골라, 실패 후 retry_wait 로
        //    남은 작업은 CLI 로 재시도할 수 없었다.
        let want = ingest::normalize_path(std::path::Path::new(media));
        let retry = db.jobs_by_state("retry_wait").unwrap_or_default();
        let picked = jobs
            .iter()
            .chain(retry.iter())
            .find(|j| j.path == want)
            .or_else(|| jobs.last());
        let Some(job) = picked else {
            println!("DISPATCH SKIP: extracted 작업 없음");
            std::process::exit(1);
        };
        println!("target : job={} file={}", job.id, job.path);
        let chrome = chrome::ChromeState::default();
        let result = spark::dispatch_impl(job.id, &db, &paths, &chrome).await;
        // 🔚 정상 종료 경로: 강제 taskkill 대신 CDP Browser.close 로 닫아
        //    다음 실행에서 "페이지 복원" 대화상자가 뜨지 않게 한다. (붙은 Chrome 은 소유가 아니라 유지)
        {
            let mut g = chrome.inner.lock().await;
            g.shutdown().await;
        }
        match result {
            Ok(r) => println!(
                "DISPATCH OK: files={} sent={} message={}",
                r.files, r.sent, r.message
            ),
            Err(e) => {
                println!("DISPATCH FAILED: {e}");
                std::process::exit(1);
            }
        }
    });
}

/// CLI: Gemini 사용량(현재/주간) 1회 조회 → DB 캐시 저장 → 출력.
pub fn usage_flow() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let db = db::Db::open(&paths.db_file()).expect("DB");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let chrome = chrome::ChromeState::default();
        let authuser = db.get_setting("gdrive_account_email").ok().flatten();
        let visible = usage::chrome_visible(&db);
        let mut guard = chrome.inner.lock().await;
        match guard.ensure(&paths, visible).await {
            Ok(()) => match usage::fetch(&mut guard, authuser.as_deref()).await {
                Ok(info) => {
                    usage::save(&db, &info);
                    println!("usage: {info:?}");
                    match info.blocked() {
                        Some(w) => println!("BLOCKED: {w} → 자막 생성 일시중단 대상"),
                        None => println!("OK: 90% 미만"),
                    }
                }
                Err(e) => println!("usage check failed: {e}"),
            },
            Err(e) => println!("chrome failed: {e}"),
        }
        guard.shutdown().await;
    });
}

/// 등록된 srt 스킬 편집 화면을 열어 필드 상태를 덤프한다 (읽기 전용).
pub fn skill_show() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        let _ = session.navigate("https://gemini.google.com/app").await;
        settle(&mut session).await;
        let (a, b) = open_skills(&mut session).await;
        println!("open_skills: 맞춤설정={a} 스킬={b}");
        let opened = click_by_aria(&mut session, "srt,").await;
        println!("open_srt={opened}");
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        let body = session
            .eval("(document.body?document.body.innerText:'').slice(0,1200)")
            .await
            .unwrap_or_default();
        println!("--- body ---\n{}", body.as_str().unwrap_or(""));
        let fields = session
            .eval(
                r#"(function(){
                    const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                    return JSON.stringify(els.map((el,i)=>({i, label:(el.placeholder||el.getAttribute('aria-label')||''), len:(el.value||el.innerText||'').length, head:(el.value||el.innerText||'').slice(0,60)})));
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("fields={}", fields.as_str().unwrap_or(""));
        let focus_test = session
            .eval(
                r#"(function(){
                    const els=[...document.querySelectorAll('[contenteditable="true"], [role="textbox"], textarea')];
                    const el=els[els.length-1];
                    if(!el) return 'no-el';
                    el.focus();
                    return JSON.stringify({
                        hasFocus: document.hasFocus(),
                        tag: el.tagName,
                        role: el.getAttribute('role'),
                        tabindex: el.getAttribute('tabindex'),
                        aria: (el.getAttribute('aria-label')||'').slice(0,40),
                        active: document.activeElement ? (document.activeElement.tagName + ':' + (document.activeElement.getAttribute('aria-label')||'').slice(0,30)) : 'none',
                        same: document.activeElement === el
                    });
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("focus_test={}", focus_test.as_str().unwrap_or(""));
        let buttons = session
            .eval(
                r#"(function(){
                    return JSON.stringify([...document.querySelectorAll('button, [role="button"], a')]
                        .map(b=>({t:(b.innerText||'').trim().slice(0,30), a:(b.getAttribute('aria-label')||'').slice(0,30)}))
                        .filter(x=>x.t||x.a));
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("buttons={}", buttons.as_str().unwrap_or(""));
        session.shutdown().await;
    });
}

/// 기존 srt 스킬을 편집해 로컬 지침으로 갱신한다.
pub fn skill_update_flow() {
    use std::time::Duration;
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        if let Err(e) = session.navigate("https://gemini.google.com/app").await {
            println!("페이지 이동 실패: {e}");
        }
        settle(&mut session).await;
        let (a, b) = open_skills(&mut session).await;
        println!("open_skills: 맞춤설정={a} 스킬={b}");
        if !skill_exists(&mut session).await {
            println!("srt 스킬 없음 → 먼저 --skill-register 실행");
            session.shutdown().await;
            return;
        }
        let opened = click_by_aria(&mut session, "srt,").await;
        println!("open_srt={opened}");
        tokio::time::sleep(Duration::from_millis(2500)).await;

        let doc = skill::SkillDoc::parse(
            &std::fs::read_to_string(paths.skill_dir.join("srt.txt")).unwrap_or_default(),
        )
        .unwrap_or_default();
        let plan_raw = session
            .eval(
                r#"(function(){
                    const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                    const info=els.map((el,i)=>({i, label:(el.placeholder||el.getAttribute('aria-label')||''), area: el.getBoundingClientRect().width*el.getBoundingClientRect().height}));
                    const name=info.find(x=>/이름|name/i.test(x.label) && !/파일/.test(x.label));
                    const desc=info.find(x=>/설명|description/i.test(x.label));
                    const rest=info.filter(x=>x!==name && x!==desc).sort((a,b)=>b.area-a.area);
                    return JSON.stringify({name: name?name.i:null, desc: desc?desc.i:null, instr: rest.length?rest[0].i:null});
                })()"#,
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        let plan: serde_json::Value = plan_raw
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(serde_json::Value::Null);
        println!("field_plan={plan}");
        let idx = |k: &str| plan.get(k).and_then(|v| v.as_i64()).unwrap_or(-1);
        let instr_idx = idx("instr");
        if instr_idx < 0 {
            println!("요청사항 필드를 찾지 못함");
            session.shutdown().await;
            return;
        }
        let st = fill_control(&mut session, instr_idx as usize, &doc.instructions).await;
        println!("fill[instr]={st} ({})", doc.instructions.chars().count());
        tokio::time::sleep(Duration::from_millis(800)).await;
        let saved = session
            .eval(
                r#"(function(){
                    const btns=[...document.querySelectorAll('button, [role="button"]')].filter(b=>!b.disabled && b.getBoundingClientRect().width>0);
                    const label=b=>((b.innerText||'')+' '+(b.getAttribute('aria-label')||'')).trim();
                    const save=btns.find(b=>/^(저장|완료|업데이트|만들기)$/.test((b.innerText||'').trim()))
                          || btns.find(b=>/(저장|완료|업데이트|save|done)/i.test(label(b)) && !/취소|cancel/i.test(label(b)));
                    if(!save) return 'none';
                    const t=label(save).slice(0,40);
                    save.click();
                    return 'clicked:' + t;
                })()"#,
            )
            .await
            .map(|v| v.as_str().unwrap_or("").to_string())
            .unwrap_or_default();
        println!("save_click={saved}");
        tokio::time::sleep(Duration::from_secs(6)).await;

        // 재검증: 다시 열어 요청사항 길이/앞부분 확인
        let _ = session.navigate("https://gemini.google.com/app").await;
        settle(&mut session).await;
        let _ = open_skills(&mut session).await;
        let _ = click_by_aria(&mut session, "srt,").await;
        tokio::time::sleep(Duration::from_millis(2000)).await;
        let check = session
            .eval(
                r#"(function(){
                    const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                    return JSON.stringify(els.map((el,i)=>({i, len:(el.value||el.innerText||'').length, head:(el.value||el.innerText||'').slice(0,50)})));
                })()"#,
            )
            .await
            .unwrap_or_default();
        println!("verify_fields={}", check.as_str().unwrap_or(""));
        println!("expected_instr_len={}", doc.instructions.chars().count());
        session.shutdown().await;
    });
}

/// 현재 열린 스킬 편집 화면의 3필드(이름/설명/요청사항)를 읽어 SkillDoc 으로 만든다.
async fn read_skill_fields(session: &mut chrome::ChromeSession) -> skill::SkillDoc {
    let raw = session
        .eval(
            r#"(function(){
                const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                const info=els.map((el,i)=>({i, label:(el.placeholder||el.getAttribute('aria-label')||''), area: el.getBoundingClientRect().width*el.getBoundingClientRect().height}));
                const name=info.find(x=>/이름|name/i.test(x.label) && !/파일/.test(x.label));
                const desc=info.find(x=>/설명|description/i.test(x.label));
                const rest=info.filter(x=>x!==name && x!==desc).sort((a,b)=>b.area-a.area);
                const val=(i)=>{ if(i==null) return ''; const el=els[i]; return String(el.value !== undefined && el.value !== null ? el.value : (el.innerText||'')); };
                return JSON.stringify({name: name?val(name.i):'', desc: desc?val(desc.i):'', instr: rest.length?val(rest[0].i):''});
            })()"#,
        )
        .await
        .unwrap_or(serde_json::Value::Null);
    let v: serde_json::Value = raw
        .as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(serde_json::Value::Null);
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    skill::SkillDoc::parse(&format!(
        "이름\n{}\n\n설명\n{}\n\n요청사항\n{}",
        get("name"),
        get("desc"),
        get("instr")
    ))
    .unwrap_or_default()
}

/// 스킬 동기화 1회전: 로컬 srt.txt 와 Gemini 스킬을 해시로 대조해 최신 쪽으로 반영한다.
///  - 원격 == 로컬        : 이미 동일 → 설치 해시만 최신 기록
///  - 설치 해시 == 원격   : 구글은 그대로, 로컬이 바뀐 것 → 로컬을 구글에 반영(PUSH)
///  - 설치 해시 == 로컬   : 로컬은 그대로, 구글이 바뀐 것 → 구글을 로컬에 반영(PULL)
///  - 둘 다 다름/기록 없음 : 수정 시각 비교 (로컬 파일 mtime vs 마지막 설치 기록)
pub fn skill_sync_flow() -> String {
    use std::time::Duration;

    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let db = db::Db::open(&paths.db_file()).expect("DB");
    let account_id = db.first_account_id().unwrap_or(1);
    let (installed_hash, _status, installed_at) = db
        .get_skill_state_at(account_id)
        .unwrap_or((None, "unknown".into(), None));

    let local_path = skill::ensure_skill_file(&paths.skill_dir).expect("스킬 파일");
    let local_doc =
        skill::SkillDoc::parse(&std::fs::read_to_string(&local_path).unwrap_or_default())
            .unwrap_or_default();
    let local_hash = local_doc.hash();
    let local_mtime = std::fs::metadata(&local_path).and_then(|m| m.modified()).ok();

    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let result: Result<String, String> = rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session
            .ensure(&paths, false)
            .await
            .map_err(|e| format!("Chrome 준비 실패: {e}"))?;
        if let Err(e) = session.navigate("https://gemini.google.com/app").await {
            session.shutdown().await;
            return Err(format!("페이지 이동 실패: {e}"));
        }
        settle(&mut session).await;
        let (a, b) = open_skills(&mut session).await;
        println!("open_skills: 맞춤설정={a} 스킬={b}");
        if !skill_exists(&mut session).await {
            session.shutdown().await;
            return Err("Gemini 스킬 목록에 srt 가 없습니다. 먼저 스킬을 등록하세요.".to_string());
        }
        let opened = click_by_aria(&mut session, "srt,").await;
        println!("open_srt={opened}");
        tokio::time::sleep(Duration::from_millis(2500)).await;

        let remote_doc = read_skill_fields(&mut session).await;
        if !remote_doc.is_complete() {
            session.shutdown().await;
            return Err("구글 스킬의 3필드를 읽지 못했습니다 (편집 화면 확인 필요).".to_string());
        }
        let remote_hash = remote_doc.hash();

        // 어느 쪽이 최신인가? 기록(설치 해시)이 갈라지지 않았으면 수정 시각으로 판정.
        let local_is_newer = match (local_mtime, installed_at.as_deref()) {
            (Some(m), Some(at)) => chrono::DateTime::parse_from_rfc3339(at)
                .map(|dt| {
                    let local_utc: chrono::DateTime<chrono::Utc> = m.into();
                    local_utc > dt.with_timezone(&chrono::Utc)
                })
                .unwrap_or(true),
            (_, None) => true,
            (None, Some(_)) => false,
        };
        let action = if remote_hash == local_hash {
            "same"
        } else if installed_hash.as_deref() == Some(remote_hash.as_str()) {
            "push"
        } else if installed_hash.as_deref() == Some(local_hash.as_str()) {
            "pull"
        } else if local_is_newer {
            "push"
        } else {
            "pull"
        };
        println!(
            "skill_sync action={action} local={local_hash} remote={remote_hash} installed={installed_hash:?}"
        );
        let short = |h: &str| h.chars().take(12).collect::<String>();

        match action {
            "push" => {
                let plan_raw = session
                    .eval(
                        r#"(function(){
                            const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                            const info=els.map((el,i)=>({i, label:(el.placeholder||el.getAttribute('aria-label')||''), area: el.getBoundingClientRect().width*el.getBoundingClientRect().height}));
                            const name=info.find(x=>/이름|name/i.test(x.label) && !/파일/.test(x.label));
                            const desc=info.find(x=>/설명|description/i.test(x.label));
                            const rest=info.filter(x=>x!==name && x!==desc).sort((a,b)=>b.area-a.area);
                            return JSON.stringify({name: name?name.i:null, desc: desc?desc.i:null, instr: rest.length?rest[0].i:null});
                        })()"#,
                    )
                    .await
                    .unwrap_or(serde_json::Value::Null);
                let plan: serde_json::Value = plan_raw
                    .as_str()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(serde_json::Value::Null);
                let idx = |k: &str| plan.get(k).and_then(|v| v.as_i64()).unwrap_or(-1);
                for (key, text) in [
                    ("instr", &local_doc.instructions),
                    ("desc", &local_doc.description),
                    ("name", &local_doc.name),
                ] {
                    let i = idx(key);
                    if i < 0 {
                        continue;
                    }
                    let st = fill_control(&mut session, i as usize, text).await;
                    println!("fill[{key}]={st} ({})", text.chars().count());
                }
                tokio::time::sleep(Duration::from_millis(800)).await;
                let saved = session
                    .eval(
                        r#"(function(){
                            const btns=[...document.querySelectorAll('button, [role="button"]')].filter(b=>!b.disabled && b.getBoundingClientRect().width>0);
                            const label=b=>((b.innerText||'')+' '+(b.getAttribute('aria-label')||'')).trim();
                            const save=btns.find(b=>/^(저장|완료|업데이트|만들기)$/.test((b.innerText||'').trim()))
                                  || btns.find(b=>/(저장|완료|업데이트|save|done)/i.test(label(b)) && !/취소|cancel/i.test(label(b)));
                            if(!save) return 'none';
                            const t=label(save).slice(0,40);
                            save.click();
                            return 'clicked:' + t;
                        })()"#,
                    )
                    .await
                    .map(|v| v.as_str().unwrap_or("").to_string())
                    .unwrap_or_default();
                println!("save_click={saved}");
                if saved.starts_with("clicked") {
                    tokio::time::sleep(Duration::from_secs(6)).await;
                    let _ = db.set_skill_state(account_id, &local_hash, "installed");
                    session.shutdown().await;
                    Ok(format!(
                        "로컬이 최신 → 구글 스킬에 반영했습니다 (해시 {})",
                        short(&local_hash)
                    ))
                } else {
                    session.shutdown().await;
                    Err(format!("저장 버튼을 누르지 못했습니다: {saved}"))
                }
            }
            "pull" => {
                let text = format!(
                    "이름\n{}\n\n설명\n{}\n\n요청사항\n{}\n",
                    remote_doc.name, remote_doc.description, remote_doc.instructions
                );
                if let Err(e) = std::fs::write(&local_path, text) {
                    session.shutdown().await;
                    return Err(format!("로컬 스킬 저장 실패: {e}"));
                }
                // 다음 시작 때 내장 기본본으로 덮어쓰지 않도록 마커 제거.
                let _ = std::fs::remove_file(paths.skill_dir.join("srt.default.hash"));
                let _ = db.set_skill_state(account_id, &remote_hash, "installed");
                session.shutdown().await;
                Ok(format!(
                    "구글이 최신 → 로컬 srt.txt 에 반영했습니다 (해시 {})",
                    short(&remote_hash)
                ))
            }
            _ => {
                let _ = db.set_skill_state(account_id, &local_hash, "installed");
                session.shutdown().await;
                Ok(format!("로컬·구글이 동일합니다 (해시 {})", short(&local_hash)))
            }
        }
    });
    result.unwrap_or_else(|e| format!("스킬 동기화 실패: {e}"))
}

/// aria-label 이 needle 로 시작하는 보이는 버튼/링크를 클릭한다.
async fn click_by_aria(session: &mut chrome::ChromeSession, needle: &str) -> String {
    let needle_json = serde_json::to_string(needle).unwrap_or_default();
    let js = format!(
        r#"(function(){{
            const cands=[...document.querySelectorAll('button, [role="button"], a')].filter(b=>{{
                const a=(b.getAttribute('aria-label')||'');
                const r=b.getBoundingClientRect();
                return a.startsWith({needle_json}) && r.width>0 && r.height>0;
            }});
            if(!cands.length) return 'false';
            cands[0].click();
            return 'true';
        }})()"#
    );
    session
        .eval(&js)
        .await
        .map(|v| v.as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

/// 정확히 label 인 텍스트를 가진 가장 단순한 요소를 클릭한다.
/// 한글은 \uXXXX 이스케이프로 전달해 인코딩 문제를 피한다.
async fn click_exact_text(session: &mut chrome::ChromeSession, label: &str) -> String {
    let escaped: String = label
        .chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_string()
            } else {
                format!(r"\u{:04X}", c as u32)
            }
        })
        .collect();
    let js = format!(
        r#"(function(){{
            const want='{escaped}';
            const hasText = (document.body ? document.body.innerText : '').includes(want);
            const cands=[...document.querySelectorAll('*')].filter(el=>{{
                if (((el.innerText||'').trim())!==want) return false;
                const r=el.getBoundingClientRect();
                return r.width>0 && r.height>0;
            }});
            if(!cands.length) return 'false:hasText=' + hasText;
            cands.sort((a,b)=>a.childElementCount-b.childElementCount);
            cands[0].click();
            return 'true';
        }})()"#
    );
    session
        .eval(&js)
        .await
        .map(|v| v.as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

/// n번째 편집 컨트롤을 클릭해 포커스한 뒤 execCommand 로 (기존 내용을 지우고) 텍스트를 입력한다.
async fn fill_control(session: &mut chrome::ChromeSession, index: usize, text: &str) -> String {
    let text_json = serde_json::to_string(text).unwrap_or_default();
    // 0) 숨김 창에서도 포커스가 동작하도록 CDP 포커스 에뮬레이션
    if let Ok(cdp) = session.cdp().await {
        let _ = cdp
            .cmd(
                "Emulation.setFocusEmulationEnabled",
                serde_json::json!({ "enabled": true }),
            )
            .await;
    }
    // 1) 보이는 위치로 스크롤 + 실제 마우스 클릭으로 포커스 확보
    let rect_raw = session
        .eval(&format!(
            r#"(function(){{
                const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                const el=els[{index}];
                if(!el) return null;
                el.scrollIntoView({{block:'center'}});
                const r=el.getBoundingClientRect();
                if(r.width<=0 || r.height<=0) return null;
                return JSON.stringify({{x:r.left+Math.min(r.width/2, 300), y:r.top+r.height/2}});
            }})()"#
        ))
        .await
        .unwrap_or(serde_json::Value::Null);
    if let Some((x, y)) = rect_raw
        .as_str()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| {
            Some((
                v.get("x").and_then(|x| x.as_f64())?,
                v.get("y").and_then(|y| y.as_f64())?,
            ))
        })
    {
        if let Ok(cdp) = session.cdp().await {
            for kind in ["mousePressed", "mouseReleased"] {
                let _ = cdp
                    .cmd(
                        "Input.dispatchMouseEvent",
                        serde_json::json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1 }),
                    )
                    .await;
            }
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
    }

    // 2) 포커스된 편집기 안에서 전체 선택 → 입력 → input/change 이벤트
    let result = session
        .eval(&format!(
            r#"(function(){{
                const el=document.activeElement;
                if(!el || (el===document.body)) return 'no-focus';
                document.execCommand('selectAll', false, null);
                document.execCommand('delete', false, null);
                const ok=document.execCommand('insertText', false, {text_json});
                try {{
                    el.dispatchEvent(new InputEvent('input', {{ bubbles:true, cancelable:true, inputType:'insertText', data:{text_json} }}));
                    el.dispatchEvent(new Event('change', {{ bubbles:true }}));
                }} catch(e) {{}}
                return ok;
            }})()"#
        ))
        .await;
    format!(
        "focus={:?} inserted={:?}",
        rect_raw.as_str().is_some(),
        result.ok()
    )
}

/// 페이지 SPA 렌더링이 끝날 때까지 대기.
async fn settle(session: &mut chrome::ChromeSession) {
    for _ in 0..60 {
        let len = session
            .eval("(document.body?document.body.innerText:'').length")
            .await
            .ok()
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if len > 200 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

/// 맞춤설정 → 스킬 화면 열기.
async fn open_skills(s: &mut chrome::ChromeSession) -> (String, String) {
    let a = click_exact_text(s, "맞춤설정").await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let b = click_exact_text(s, "스킬").await;
    tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
    (a, b)
}

/// 스킬 목록에 srt 항목이 있는지.
async fn skill_exists(s: &mut chrome::ChromeSession) -> bool {
    s.eval(
        r#"(function(){
            return [...document.querySelectorAll('*')].some(el => el.childElementCount===0 && (el.innerText||'').trim()==='srt');
        })()"#,
    )
    .await
    .ok()
    .and_then(|v| v.as_bool())
    .unwrap_or(false)
}

/// 스킬 등록 1회전: 맞춤설정 → 스킬 → (없으면) 만들기 → 수동으로 만들기 → 3필드 채우기 → 저장 → 재검증.
pub fn skill_register_flow() {
    use std::time::Duration;
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        if let Err(e) = session.navigate("https://gemini.google.com/app").await {
            println!("페이지 이동 실패: {e}");
        }
        settle(&mut session).await;

        let (a, b) = open_skills(&mut session).await;
        println!("open_skills: 맞춤설정={a} 스킬={b}");

        if skill_exists(&mut session).await {
            println!("SKILL REGISTER SKIPPED: srt 스킬이 이미 등록되어 있음");
            session.shutdown().await;
            return;
        }

        let c = click_exact_text(&mut session, "만들기").await;
        println!("click[만들기]={c}");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let d = click_exact_text(&mut session, "수동으로 만들기").await;
        println!("click[수동으로 만들기]={d}");
        tokio::time::sleep(Duration::from_millis(1500)).await;

        let doc = skill::SkillDoc::parse(
            &std::fs::read_to_string(paths.skill_dir.join("srt.txt")).unwrap_or_default(),
        )
        .unwrap_or_default();

        let plan_raw = session
            .eval(
                r#"(function(){
                    const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                    const info=els.map((el,i)=>({i, label:(el.placeholder||el.getAttribute('aria-label')||''), area: el.getBoundingClientRect().width*el.getBoundingClientRect().height}));
                    const name=info.find(x=>/이름|name/i.test(x.label) && !/파일/.test(x.label));
                    const desc=info.find(x=>/설명|description/i.test(x.label));
                    const rest=info.filter(x=>x!==name && x!==desc).sort((a,b)=>b.area-a.area);
                    return JSON.stringify({name: name?name.i:null, desc: desc?desc.i:null, instr: rest.length?rest[0].i:null});
                })()"#,
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        let plan: serde_json::Value = plan_raw
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(serde_json::Value::Null);
        println!("field_plan={plan}");
        let idx = |k: &str| plan.get(k).and_then(|v| v.as_i64()).unwrap_or(-1);
        for (key, text) in [
            ("instr", &doc.instructions),
            ("desc", &doc.description),
            ("name", &doc.name),
        ] {
            let i = idx(key);
            if i < 0 {
                continue;
            }
            let st = fill_control(&mut session, i as usize, text).await;
            println!("fill[{key}]={st} ({})", text.chars().count());
        }
        tokio::time::sleep(Duration::from_millis(800)).await;

        let saved = session
            .eval(
                r#"(function(){
                    const btns=[...document.querySelectorAll('button')].filter(b=>!b.disabled && b.getBoundingClientRect().width>0);
                    const save=btns.find(b=>/^(저장|완료)$/.test((b.innerText||'').trim()))
                          || btns.filter(b=>(b.innerText||'').trim()==='만들기').pop();
                    if(!save) return 'none';
                    const t=(save.innerText||'').trim();
                    save.click();
                    return 'clicked:' + t;
                })()"#,
            )
            .await
            .map(|v| v.as_str().unwrap_or("").to_string())
            .unwrap_or_default();
        println!("save_click={saved}");
        tokio::time::sleep(Duration::from_millis(8000)).await;

        // 재검증: 스킬 목록을 다시 열어 srt 존재 확인
        let _ = session.navigate("https://gemini.google.com/app").await;
        settle(&mut session).await;
        let (a2, b2) = open_skills(&mut session).await;
        println!("reopen: 맞춤설정={a2} 스킬={b2}");
        let verified = skill_exists(&mut session).await;
        println!("verified={verified}");
        if verified {
            println!("SKILL REGISTER OK");
        } else {
            println!("SKILL REGISTER FAILED");
        }
        session.shutdown().await;
    });
}

/// 진단: 설정 → 스킬 화면을 열어 폼 구조를 덤프한다 (스킬 자동 등록 사전 조사).
pub fn skills_probe() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        session.ensure(&paths, false).await.expect("chrome");
        session
            .navigate("https://gemini.google.com/app")
            .await
            .expect("nav");
        println!("login: {}", session.login_state().await.unwrap_or_default());

        let dumped = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();

        // 0) 페이지 안정화 대기 (SPA 렌더링 완료까지)
        for _ in 0..60 {
            let len = session
                .eval("(document.body?document.body.innerText:'').length")
                .await
                .ok()
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if len > 200 {
                println!("body_len={len}");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }

        // 1) 스킬 화면 탐색: [맞춤설정, 더보기] 경로를 순서대로 열어 '스킬'(또는 '설정') 항목을 찾는다
        let mut found = false;
        'outer: for first in ["맞춤설정", "더보기"] {
            let _ = session.navigate("https://gemini.google.com/app").await;
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            let a = click_exact_text(&mut session, first).await;
            println!("click[{first}]={a}");
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            let panel = dumped(&session.eval("document.body.innerText.slice(0,1200)").await.unwrap_or_default());
            println!("--- after {first} ---\n{panel}");
            for second in ["스킬", "설정"] {
                let b = click_exact_text(&mut session, second).await;
                println!("click[{first} > {second}]={b}");
                if b == "true" {
                    found = true;
                    break 'outer;
                }
            }
        }
        println!("skills_screen_found={found}");
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

        // 2) 만들기 폼 구조 조사
        if found {
            let made = click_exact_text(&mut session, "만들기").await;
            println!("click[만들기]={made}");
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            let body2 = dumped(&session.eval("document.body.innerText.slice(0,2000)").await.unwrap_or_default());
            println!("--- after 만들기 ---\n{body2}");
            let forms2 = dumped(
                &session
                    .eval(r#"(function(){
                        const out=[];
                        document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]').forEach((el,i)=>{
                            out.push({i, tag: el.tagName, type: el.type||el.getAttribute('role')||'', label: el.placeholder||el.getAttribute('aria-label')||'', value: (el.value||el.innerText||'').slice(0,50)});
                        });
                        return JSON.stringify(out);
                    })()"#)
                    .await
                    .unwrap_or_default(),
            );
            println!("forms_after_create={forms2}");

            // 3) 수동으로 만들기 → 3필드 폼 채우기(저장 없이 검증)
            let manual = click_exact_text(&mut session, "수동으로 만들기").await;
            println!("click[수동으로 만들기]={manual}");
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

            let doc = skill::SkillDoc::parse(
                &std::fs::read_to_string(paths.skill_dir.join("srt.txt")).unwrap_or_default(),
            )
            .unwrap_or_default();

            let fields = dumped(
                &session
                    .eval(r#"(function(){
                        const out=[];
                        document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]').forEach((el,i)=>{
                            out.push({i, tag: el.tagName, label: el.placeholder||el.getAttribute('aria-label')||'', value: (el.value||el.innerText||'').slice(0,40)});
                        });
                        return JSON.stringify(out);
                    })()"#)
                    .await
                    .unwrap_or_default(),
            );
            println!("forms_manual={fields}");

            let plan = dumped(
                &session
                    .eval(r#"(function(){
                        const els=[...document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]')];
                        const info=els.map((el,i)=>({i, label:(el.placeholder||el.getAttribute('aria-label')||''), tag:el.tagName, len:(el.value||el.innerText||'').length, area: el.getBoundingClientRect().width*el.getBoundingClientRect().height}));
                        const name=info.find(x=>/이름|name/i.test(x.label) && !/파일/.test(x.label));
                        const desc=info.find(x=>/설명|description/i.test(x.label));
                        const rest=info.filter(x=>x!==name && x!==desc).sort((a,b)=>b.area-a.area);
                        return JSON.stringify({name: name?name.i:null, desc: desc?desc.i:null, instr: rest.length?rest[0].i:null});
                    })()"#)
                    .await
                    .unwrap_or_default(),
            );
            println!("field_plan={plan}");

            if let Ok(p) = serde_json::from_str::<serde_json::Value>(&plan) {
                let idx = |k: &str| p.get(k).and_then(|v| v.as_i64()).unwrap_or(-1);
                for (key, text) in [
                    ("instr", &doc.instructions),
                    ("desc", &doc.description),
                    ("name", &doc.name),
                ] {
                    let i = idx(key);
                    if i < 0 {
                        continue;
                    }
                    let ok = fill_control(&mut session, i as usize, text).await;
                    println!("fill[{key}]={ok} ({})", text.chars().count());
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            let after_fill = dumped(
                &session
                    .eval(r#"(function(){
                        const out=[];
                        document.querySelectorAll('input, textarea, [contenteditable="true"], [role="textbox"]').forEach((el,i)=>{
                            out.push({i, value: (el.value||el.innerText||'').slice(0,60), len: (el.value||el.innerText||'').length});
                        });
                        return JSON.stringify(out);
                    })()"#)
                    .await
                    .unwrap_or_default(),
            );
            println!("after_fill={after_fill}");

            // 4) 저장: 폼의 제출 버튼(저장/완료/만들기) 클릭
            let buttons = dumped(
                &session
                    .eval(r#"(function(){
                        return JSON.stringify([...document.querySelectorAll('button')]
                          .map(b=>({t:(b.innerText||'').trim(), d:b.disabled, w:Math.round(b.getBoundingClientRect().width), y:Math.round(b.getBoundingClientRect().y)}))
                          .filter(b=>b.t));
                    })()"#)
                    .await
                    .unwrap_or_default(),
            );
            println!("buttons={buttons}");
            let saved = dumped(
                &session
                    .eval(r#"(function(){
                        const btns=[...document.querySelectorAll('button')].filter(b=>!b.disabled && b.getBoundingClientRect().width>0);
                        const save=btns.find(b=>/^(저장|완료)$/.test((b.innerText||'').trim()))
                              || btns.find(b=>(b.innerText||'').trim()==='만들기');
                        if(!save) return 'none';
                        const t=(save.innerText||'').trim();
                        save.click();
                        return 'clicked:' + t;
                    })()"#)
                    .await
                    .unwrap_or_default(),
            );
            println!("save_click={saved}");
            tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
            let body3 = dumped(&session.eval("document.body.innerText.slice(0,1200)").await.unwrap_or_default());
            println!("--- after save ---\n{body3}");
        }

        tokio::time::sleep(std::time::Duration::from_millis(2000)).await;

        let body = dumped(&session.eval("document.body.innerText.slice(0, 3000)").await.unwrap_or_default());
        println!("--- body ---\n{body}");

        let forms = dumped(
            &session
                .eval(r#"(function(){
                    const out=[];
                    document.querySelectorAll('input, textarea, [contenteditable="true"]').forEach((el,i)=>{
                        out.push({i, tag: el.tagName, type: el.type||'', label: el.placeholder||el.getAttribute('aria-label')||'', value: (el.value||el.innerText||'').slice(0,60)});
                    });
                    return JSON.stringify(out);
                })()"#)
                .await
                .unwrap_or_default(),
        );
        println!("forms={forms}");

        let shot = {
            let cdp = session.cdp().await.expect("cdp");
            cdp.cmd("Page.captureScreenshot", serde_json::json!({ "format": "png" }))
                .await
        };
        if let Ok(v) = shot {
            if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
                let out = paths.data_dir.join("skills_probe.png.b64");
                if std::fs::write(&out, b64).is_ok() {
                    println!("screenshot-b64={}", out.display());
                }
            }
        }
        session.shutdown().await;
    });
}

/// 진단: Gemini 페이지 상태(href/title/컴포저/본문)와 스크린샷(base64)을 덤프한다.
pub fn probe_flow() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        if let Err(e) = session.ensure(&paths, false).await {
            println!("Chrome 기동 실패: {e}");
            std::process::exit(1);
        }
        if let Err(e) = session.navigate("https://gemini.google.com/app").await {
            println!("페이지 이동 실패: {e}");
        }
        let href = session.eval("location.href").await.unwrap_or_default();
        let title = session.eval("document.title").await.unwrap_or_default();
        let composer = session
            .eval(r#"!!document.querySelector('div[contenteditable="true"], textarea')"#)
            .await
            .unwrap_or_default();
        let text = session
            .eval("(document.body?document.body.innerText:'').slice(0,800)")
            .await
            .unwrap_or_default();
        println!("href={href}");
        println!("title={title}");
        println!("composer={composer}");
        println!("--- text ---");
        println!("{}", text.as_str().unwrap_or(""));

        let shot = {
            let cdp = session.cdp().await.expect("cdp");
            cdp.cmd("Page.captureScreenshot", serde_json::json!({ "format": "png" }))
                .await
        };
        if let Ok(v) = shot {
            if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
                let out = paths.data_dir.join("probe.png.b64");
                if std::fs::write(&out, b64).is_ok() {
                    println!("screenshot-b64={}", out.display());
                }
            }
        }
        session.close();
    });
}

/// 최초 1회 로그인 마법사: 보이는 Chrome 을 띄우고 로그인 완료(컴포저 감지)까지 대기한다.
/// 로그인 정보는 전용 프로필(%LOCALAPPDATA%\NyangSub\chrome\default)에 저장된다.
pub fn login_flow() {
    let paths = config::Paths::resolve().expect("경로");
    paths.ensure().expect("경로 준비");
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let mut session = chrome::ChromeSession::default();
        if let Err(e) = session.ensure(&paths, true).await {
            println!("Chrome 기동 실패: {e}");
            std::process::exit(1);
        }
        if let Err(e) = session.navigate("https://gemini.google.com/app").await {
            println!("페이지 이동 실패: {e}");
        }
        println!("Chrome 창에서 구글 로그인을 완료하세요. (최대 15분 대기)");
        let mut last = String::new();
        for _ in 0..300 {
            let st = session
                .login_state()
                .await
                .unwrap_or_else(|_| "unknown".into());
            if st != last {
                println!("login state: {st}");
                last = st.clone();
            }
            if st == "logged_in" {
                println!("LOGIN OK");
                session.shutdown().await;
                return;
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
        println!("LOGIN TIMEOUT");
        session.close();
        std::process::exit(1);
    });
}

/// GUI·구글 로그인 없이 수집 → MP3 추출 → 검증 → 스윕을 실제 ffmpeg 로 확인한다.
pub fn selftest() {    let dir = std::env::temp_dir().join(format!("nyangsub_selftest_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = config::Paths::at(dir.clone());
    paths.ensure().expect("temp 경로 준비");
    let db = db::Db::open(&paths.db_file()).expect("DB 열기");
    db.ensure_default_account("selftest").expect("계정");

    let media = dir.join("sample.mp3");
    let mut ff = std::process::Command::new(paths.ffmpeg());
    crate::winproc::hide_console(&mut ff);
    let status = ff
        .args([
            "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=5",
            "-c:a", "libmp3lame", "-b:a", "64k",
        ])
        .arg(&media)
        .status()
        .expect("ffmpeg 실행");
    assert!(status.success(), "테스트 음원 생성 실패");

    let rt = tokio::runtime::Runtime::new().expect("tokio");
    rt.block_on(async {
        let ingest = ingest::ingest_impl(&db, vec![media.to_string_lossy().to_string()]).await;
        println!(
            "ingest : scanned={} added={} skipped={} errors={}",
            ingest.scanned, ingest.added, ingest.skipped, ingest.errors.len()
        );
        ingest::fill_details(&db, &paths, &ingest.added_jobs, || {}).await;
        let prep = audio::prepare_impl(&db, &paths).await;
        println!(
            "prepare: jobs={} extracted={} reused={} blocked={} failed={}",
            prep.jobs, prep.extracted, prep.reused_parts, prep.blocked, prep.failed
        );
        let sweep = queue::sweep_orphans(&db, &paths, queue::SWEEP_GRACE);
        println!("sweep  : scanned={} deleted={} kept={}", sweep.scanned, sweep.deleted, sweep.kept);
    });

    let jobs = db.all_jobs_lite().unwrap_or_default();
    for job in &jobs {
        println!("job    : id={} state={} mp3={:?}", job.id, job.state, job.mp3_path);
    }
    let ok = jobs.iter().any(|j| j.state == "extracted" && j.mp3_path.is_some());
    let _ = std::fs::remove_dir_all(&dir);
    if ok {
        println!("SELFTEST OK");
    } else {
        println!("SELFTEST FAILED");
        std::process::exit(1);
    }
}

/// CLI 인자 디스패치. GUI 바이너리와 콘솔 바이너리(nyangsub-cli)가 공유한다.
pub fn cli_dispatch() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        selftest();
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--fetch-latest-srt") {
        match args.get(pos + 1) {
            Some(alias) => fetch_latest_srt(alias),
            None => println!("사용법: nyangsub-cli.exe --fetch-latest-srt <가명 stem>"),
        }
        return;
    }
    if args.iter().any(|a| a == "--drive-connect") {
        drive_connect();
        return;
    }
    if args.iter().any(|a| a == "--chat-probe") {
        chat_probe();
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--upload-probe") {
        match args.get(pos + 1) {
            Some(file) => upload_probe(file),
            None => println!("사용법: nyangsub-cli.exe --upload-probe <파일 경로>"),
        }
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--review-srt") {
        match (args.get(pos + 1), args.get(pos + 2)) {
            (Some(srt), Some(media)) => review_flow(srt, media),
            _ => println!("사용법: nyangsub-cli.exe --review-srt <자막.srt> <원본 미디어>"),
        }
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--ask-file") {
        match args.get(pos + 1) {
            Some(p) => ask_flow(p),
            None => println!("사용법: nyangsub-cli.exe --ask-file <프롬프트 파일>"),
        }
        return;
    }
    if args.iter().any(|a| a == "--usage") {
        usage_flow();
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--set-chrome-visible") {
        match args.get(pos + 1) {
            Some(v) => {
                let paths = config::Paths::resolve().expect("경로");
                paths.ensure().expect("경로 준비");
                let db = db::Db::open(&paths.db_file()).expect("DB");
                let val = if matches!(v.as_str(), "off" | "0" | "false" | "hide") { "off" } else { "on" };
                db.set_setting("chrome_visible", val).expect("저장");
                println!("chrome_visible = {val}");
            }
            None => println!("사용법: nyangsub-cli.exe --set-chrome-visible on|off"),
        }
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--set-drive-email") {
        match args.get(pos + 1) {
            Some(email) => {
                let paths = config::Paths::resolve().expect("경로");
                paths.ensure().expect("경로 준비");
                let db = db::Db::open(&paths.db_file()).expect("DB");
                db.set_setting("gdrive_account_email", email)
                    .expect("저장");
                println!("gdrive_account_email = {email}");
            }
            None => println!("사용법: nyangsub-cli.exe --set-drive-email <이메일>"),
        }
        return;
    }
    if args.iter().any(|a| a == "--harvest") {
        harvest_flow();
        return;
    }
    if args.iter().any(|a| a == "--skill-show") {
        skill_show();
        return;
    }
    if args.iter().any(|a| a == "--skill-update") {
        skill_update_flow();
        return;
    }
    if args.iter().any(|a| a == "--skill-register") {
        skill_register_flow();
        return;
    }
    if args.iter().any(|a| a == "--skills-probe") {
        skills_probe();
        return;
    }
    if args.iter().any(|a| a == "--skill-check") {
        skill_check_flow();
        return;
    }
    if args.iter().any(|a| a == "--probe") {
        probe_flow();
        return;
    }
    if args.iter().any(|a| a == "--login") {
        login_flow();
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--dispatch") {
        match args.get(pos + 1) {
            Some(media) => dispatch_flow(media),
            None => println!("사용법: nyangsub-cli.exe --dispatch <미디어 파일 경로>"),
        }
        return;
    }
    run();
}
