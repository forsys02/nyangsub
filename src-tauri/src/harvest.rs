//! 구글 드라이브 수신: rclone 으로 가명 SRT 조회 → 다운로드 → 파트 병합 → 원본 옆 배치 → MP3 즉시 삭제.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use tauri::{Manager, State};

use crate::chrome::{ChromeSession, ChromeState};
use crate::config::Paths;
use crate::db::{Db, HarvestJob};
use crate::subs;

pub const WATCH_INTERVAL_SEC: u64 = 60;
/// rclone 미등록 등 "수신 확인 버튼으로만 확인 가능한 조건"에서 브라우저 수확을
/// 자동으로 누르는 주기(5분). 작업 큐에 수신 대기(sent) 작업이 있을 때만 동작한다.
pub const AUTO_BROWSER_HARVEST_SEC: u64 = 300;

#[derive(Debug, Default, Serialize)]
pub struct HarvestSummary {
    pub checked: usize,
    pub harvested: usize,
    pub pending: usize,
    pub failed: usize,
    pub message: Option<String>,
}

#[tauri::command]
pub async fn harvest_now(
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    chrome: State<'_, ChromeState>,
) -> Result<HarvestSummary, String> {
    Ok(harvest_impl(&db, &paths, Some(&chrome), true).await)
}

pub async fn harvest_impl(
    db: &Db,
    paths: &Paths,
    chrome: Option<&ChromeState>,
    allow_browser: bool,
) -> HarvestSummary {
    let mut summary = HarvestSummary::default();
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());
    let use_rclone = conf.is_file();
    if !use_rclone && chrome.is_none() {
        summary.message = Some("rclone.conf 없음 · Chrome 세션도 없음".to_string());
        return summary;
    }
    let remote = db
        .get_setting("gdrive_remote")
        .ok()
        .flatten()
        .unwrap_or_else(|| "gd_forsys02:".to_string());
    let expected_email = db.get_setting("gdrive_account_email").ok().flatten();

    let jobs = db.jobs_by_state("sent").unwrap_or_default();
    summary.checked = jobs.len();
    if jobs.is_empty() {
        return summary;
    }

    // 🛡️ 계정 일치 확인: rclone 원격 소유자 vs 브라우저 로그인 계정 vs 설정된 기대값.
    //    불일치면 rclone 을 건너뛰고 브라우저(웹구드/채팅창) 수확으로 간다.
    let mut use_rclone = use_rclone;
    if use_rclone && allow_browser {
        if let Some(ch) = chrome {
            let remote_email = remote_account_email(&paths.rclone(), &conf, &remote).await;
            let browser_email = {
                let mut guard = ch.inner.lock().await;
                match guard.ensure(paths, chrome_visible(db)).await {
                    Ok(()) => browser_account_email(&mut guard, expected_email.as_deref()).await,
                    Err(_) => None,
                }
            };
            let mismatch = match (&remote_email, &browser_email) {
                (Some(r), Some(b)) => !r.eq_ignore_ascii_case(b),
                _ => false,
            };
            let expected_mismatch = match (expected_email.as_deref(), &browser_email) {
                (Some(e), Some(b)) => !e.eq_ignore_ascii_case(b),
                _ => false,
            };
            let r = remote_email.as_deref().unwrap_or("?");
            let b = browser_email.as_deref().unwrap_or("?");
            let e = expected_email.as_deref().unwrap_or("-");
            if mismatch || expected_mismatch {
                summary.message = Some(format!(
                    "계정 불일치 (rclone {r} ≠ 브라우저 {b}, 기대값 {e}) → 브라우저 수확으로 전환"
                ));
                use_rclone = false;
            } else if remote_email.is_some() || browser_email.is_some() {
                summary.message = Some(format!("계정 확인: rclone {r} · 브라우저 {b} · 기대값 {e}"));
            }
        }
    }

    let names = if use_rclone {
        match rclone_list(&paths.rclone(), &conf, &remote).await {
            Ok(n) => n,
            Err(e) => {
                // rclone 실패라도 로그인된 Chrome 세션이 있으면 브라우저 수확으로 폴백한다.
                if chrome.is_none() {
                    summary.failed = jobs.len();
                    summary.message = Some(e.to_string());
                    return summary;
                }
                summary.message = Some(format!("rclone 실패 → 브라우저 폴백: {e}"));
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    let mut done_chats: Vec<String> = Vec::new();
    for job in jobs {
        let mut result = if use_rclone {
            harvest_job(db, paths, &conf, &remote, &names, &job).await
        } else {
            Ok(false)
        };
        // rclone 로 못 찾았으면 로그인된 Chrome 세션으로 대화의 Drive 링크를 시도한다.
        // (자동 워처는 사용자 화면을 건드리지 않도록 브라우저 경로를 쓰지 않는다)
        if matches!(result, Ok(false)) && allow_browser {
            if let Some(ch) = chrome {
                result = browser_harvest(db, paths, ch, &job).await;
            }
        }
        match result {
            Ok(true) => {
                summary.harvested += 1;
                if let Some(u) = job.chat_url.as_deref() {
                    if !u.trim().is_empty() {
                        done_chats.push(u.to_string());
                    }
                }
            }
            Ok(false) => summary.pending += 1,
            Err(e) => {
                summary.failed += 1;
                summary.message = Some(e.to_string());
            }
        }
    }

    // 🗑 자동삭제 토글이 켜져 있고 Chrome 세션이 살아 있으면 완료된 대화를 정리한다.
    if !done_chats.is_empty() && auto_delete_chat(db) {
        if let Some(ch) = chrome {
            let mut guard = ch.inner.lock().await;
            if guard.cdp().await.is_ok() {
                for url in done_chats {
                    let _ = delete_chat(&mut guard, &url).await;
                }
            }
        }
    }
    summary
}

/// rclone 원격의 실제 소유 계정(이메일)을 루트 항목 메타데이터에서 읽는다.
/// (Google Drive 는 `rclone config userinfo` 를 지원하지 않아 owner 메타데이터를 쓴다)
async fn remote_account_email(rclone: &Path, conf: &Path, remote: &str) -> Option<String> {
    let mut cmd = tokio::process::Command::new(rclone);
    crate::winproc::hide_console_tokio(&mut cmd);
    let out = cmd
        .arg("--config")
        .arg(conf)
        .args(["lsjson", remote, "--max-depth", "1", "--metadata"])
        .output()
        .await
        .ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for item in v.as_array()? {
        if let Some(owner) = item
            .get("Metadata")
            .and_then(|m| m.get("owner"))
            .and_then(|o| o.as_str())
        {
            if owner.contains('@') {
                *counts.entry(owner.to_string()).or_default() += 1;
            }
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(e, _)| e)
}

const JS_ACCOUNT_EMAIL: &str = r#"(function(){
    const attr=[...document.querySelectorAll('[aria-label], [data-email]')]
        .map(e=>(e.getAttribute('aria-label')||'')+' '+(e.getAttribute('data-email')||'')).join(' ');
    const re=/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/;
    const m=attr.match(re); if(m) return m[0];
    const t=(document.body?document.body.innerText:'').match(re); return t?t[0]:'';
})()"#;

/// 브라우저(Chrome 프로필)에 로그인된 구글 계정 이메일을 읽는다.
/// authuser 를 주면 `?authuser=<이메일>` 로 그 계정 컨텍스트를 직접 지정해 연다.
async fn browser_account_email(session: &mut ChromeSession, authuser: Option<&str>) -> Option<String> {
    let url = match authuser {
        Some(e) => format!("https://drive.google.com/drive/my-drive?authuser={e}"),
        None => "https://drive.google.com/drive/my-drive".to_string(),
    };
    session.navigate(&url).await.ok()?;
    for _ in 0..10 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if let Ok(v) = session.eval(JS_ACCOUNT_EMAIL).await {
            if let Some(s) = v.as_str() {
                if s.contains('@') {
                    return Some(s.trim().to_string());
                }
            }
        }
    }
    None
}

/// 🖥️ 작업용 크롬창 노출 여부 (설정 chrome_visible, 기본 on = 노출).
/// "sub"(잠수함 모드)도 화면에 보이지 않는 상태이므로 false 로 해석한다.
fn chrome_visible(db: &Db) -> bool {
    db.get_setting("chrome_visible")
        .ok()
        .flatten()
        .map(|v| !matches!(v.as_str(), "off" | "0" | "false" | "sub" | "submarine" | "hidden"))
        .unwrap_or(true)
}

/// Chrome(로그인된 구드 세션)으로 대화의 Drive 링크에서 SRT 를 내려받아 배치한다.
async fn browser_harvest(
    db: &Db,
    paths: &Paths,
    chrome: &ChromeState,
    job: &HarvestJob,
) -> anyhow::Result<bool> {
    let url = job
        .chat_url
        .clone()
        .unwrap_or_else(|| "https://gemini.google.com/app".to_string());
    let mut guard = chrome.inner.lock().await;
    guard.ensure(paths, chrome_visible(db)).await?;
    guard.navigate(&url).await?;

    // 대화 메시지가 렌더링되어 Drive 링크가 나타날 때까지 대기 (최대 30초)
    // 앵커 href 뿐 아니라 화면 텍스트/데이터 속성에 흩어진 Drive URL 도 수집한다.
    let collect_js = r#"(function(){
        const out = new Set();
        const add = (s) => {
            if (!s) return;
            const m = String(s).match(/https?:\/\/drive\.google\.com\/[^\s"'<>)]+|https?:\/\/[^\s"'<>)]*export=download[^\s"'<>)]*/g);
            if (m) m.forEach(u => out.add(u));
        };
        document.querySelectorAll('a').forEach(a => { add(a.getAttribute('href')); add(a.innerText); });
        document.querySelectorAll('[data-href], [data-url], [data-drive-id]').forEach(el => {
            add(el.getAttribute('data-href')); add(el.getAttribute('data-url'));
            const id = el.getAttribute('data-drive-id');
            if (id) out.add('https://drive.google.com/file/d/' + id + '/view');
        });
        add(document.body ? document.body.innerText : '');
        return JSON.stringify([...out]);
    })()"#;
    let mut hrefs: Vec<String> = Vec::new();
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let raw = guard.eval(collect_js).await?;
        hrefs = serde_json::from_str(raw.as_str().unwrap_or("[]")).unwrap_or_default();
        if !hrefs.is_empty() {
            break;
        }
    }
    let mut ids: Vec<String> = Vec::new();
    for h in &hrefs {
        if let Some(id) = drive_id(h) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    let parts = db.parts_for_job(job.id)?;
    let needed = parts.len().max(1);
    if ids.len() < needed {
        // 🔇 명료한 음성/대사가 없으면 Gemini 가 SRT 를 만들지 않는다.
        //    이 경우 빈 자막을 만들어 '작업했음'을 남기고 완료 처리한다.
        let body = guard
            .eval("(document.body?document.body.innerText:'').slice(0,30000)")
            .await
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        let no_speech = ["자막 규칙을 생성하지 않았", "음성이나 대사가 포함되어 있지 않", "알아들을 수 있는 음성이나 대사"]
            .iter()
            .any(|k| body.contains(k));
        if no_speech {
            if finish_empty_srt(db, job.id, &job.path, job.mp3_path.as_deref(), "음성/대사 없음")?.is_some() {
                return Ok(true);
            }
        }
        // 🚫 정책 거부(성적 콘텐츠 등): 자막대기에 두지 않고 '보류(정책 거부)'로 표시한다.
        let refused = [
            "부적절한 내용으로 인해 자막 생성을 거부",
            "성적으로 노골적인 내용",
            "자막(SRT) 생성 및 텍스트 변환을 지원할 수 없",
        ];
        if refused.iter().any(|k| body.contains(k)) {
            let _ = db.set_state(job.id, "policy_blocked", "정책 거부 (Gemini 응답)");
            return Ok(true);
        }
        println!("browser_harvest: 대기 중 (files {}/{needed})", ids.len());
        return Ok(false);
    }

    let mut contents: Vec<(f64, String)> = Vec::new();
    let authuser = db.get_setting("gdrive_account_email").ok().flatten();
    for (i, id) in ids.iter().take(needed).enumerate() {
        let offset = parts.get(i).map(|(_, s, _)| *s).unwrap_or(0.0);
        let file = download_drive_id(&mut guard, paths, id, authuser.as_deref()).await?;
        let content = std::fs::read_to_string(&file);
        let _ = std::fs::remove_file(&file);
        if let Some(parent) = file.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
        let content = content
            .map_err(|e| anyhow::anyhow!("SRT 읽기 실패 {}: {e}", file.display()))?;
        contents.push((offset, content));
    }

    let merged = subs::merge_parts(&contents);
    if merged.trim().is_empty() {
        anyhow::bail!("병합 결과가 비었습니다");
    }
    let out = if let Some(vid) = crate::youtube::extract_video_id(&job.path) {
        let yt_dir = paths.data_dir.join("youtube");
        let _ = std::fs::create_dir_all(&yt_dir);
        let srt_out = unique_output(&yt_dir, &vid);
        std::fs::write(&srt_out, &merged)?;
        let _ = crate::youtube::write_overlay_next_to_srt(&vid, &srt_out, &merged, None);
        srt_out
    } else {
        let source = Path::new(&job.path);
        let dir = source.parent().unwrap_or(Path::new("."));
        let stem = source
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "subtitle".to_string());
        let srt_out = unique_output(dir, &stem);
        std::fs::write(&srt_out, &merged)?;
        srt_out
    };
    db.mark_harvested(job.id, &out.to_string_lossy())?;

    let mut mp3_files: Vec<String> = job
        .mp3_path
        .as_deref()
        .unwrap_or("")
        .split('|')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    mp3_files.extend(db.part_mp3_paths(job.id).unwrap_or_default());
    for mp3 in mp3_files {
        let _ = std::fs::remove_file(mp3);
    }
    Ok(true)
}

/// 자막이 없을 때(음성/대사 없음 등) 원본 옆에 빈 .srt 를 만들어 완료 처리한다.
/// 작업을 했다는 사실은 남기고, 큐에서는 '완료'로 빠지게 한다.
fn finish_empty_srt(db: &Db, job_id: i64, source_path: &str, mp3_path: Option<&str>, note: &str) -> anyhow::Result<Option<String>> {
    let source = Path::new(source_path);
    if !source.exists() {
        return Ok(None);
    }
    let dir = source.parent().unwrap_or(Path::new("."));
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "subtitle".to_string());
    let out = unique_output(dir, &stem);
    std::fs::write(&out, "")?;
    db.mark_harvested_empty(job_id, &out.to_string_lossy(), note)?;

    let mut mp3_files: Vec<String> = mp3_path
        .unwrap_or("")
        .split('|')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    mp3_files.extend(db.part_mp3_paths(job_id).unwrap_or_default());
    for mp3 in mp3_files {
        let _ = std::fs::remove_file(mp3);
    }
    Ok(Some(out.to_string_lossy().to_string()))
}

/// UI: 선택한 작업을 빈 자막으로 완료 처리 (음성/대사가 없어 Gemini 가 SRT 를 안 만든 경우).
#[tauri::command]
pub fn finish_empty(job_id: i64, db: tauri::State<'_, Db>) -> Result<String, String> {
    let job = db.get_job(job_id).map_err(|e| e.to_string())?;
    finish_empty_srt(&db, job_id, &job.path, job.mp3_path.as_deref(), "음성/대사 없음")
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("원본 파일이 없습니다: {}", job.path))
}

/// 자막 수신 후 해당 Gemini 대화를 삭제할지 (설정 auto_delete_chat, 기본 켜짐).
pub fn auto_delete_chat(db: &Db) -> bool {
    db.get_setting("auto_delete_chat")
        .ok()
        .flatten()
        .map(|v| !matches!(v.as_str(), "off" | "0" | "false"))
        .unwrap_or(true)
}

#[tauri::command]
pub fn auto_delete_chat_get(db: tauri::State<'_, Db>) -> bool {
    auto_delete_chat(&db)
}

#[tauri::command]
pub fn auto_delete_chat_set(on: bool, db: tauri::State<'_, Db>) -> Result<bool, String> {
    db.set_setting("auto_delete_chat", if on { "on" } else { "off" })
        .map_err(|e| e.to_string())?;
    Ok(on)
}

const JS_OPEN_CHAT_MENU: &str = r#"(()=>{
    const b=document.querySelector('[aria-label="대화 작업 메뉴 열기"]');
    if(!b) return false; b.click(); return true;
})()"#;

const JS_CLICK_DELETE_MENU: &str = r#"(()=>{
    const items=[...document.querySelectorAll('gem-menu-item[role="menuitem"], [role="menuitem"]')];
    const del=items.find(e=>(e.innerText||'').trim()==='삭제');
    if(!del) return false; del.click(); return true;
})()"#;

const JS_CONFIRM_DELETE: &str = r#"(()=>{
    const btns=[...document.querySelectorAll('[role="dialog"] button, mat-dialog-container button, .cdk-overlay-pane button')];
    const ok=btns.find(b=>/^\s*삭제\s*$/.test(b.innerText||''));
    if(!ok) return false; ok.click(); return true;
})()"#;

/// 열려 있는 Gemini 대화를 삭제한다 (메뉴 → 삭제 → 확인).
pub async fn delete_chat(session: &mut crate::chrome::ChromeSession, chat_url: &str) -> anyhow::Result<bool> {
    session.navigate(chat_url).await?;
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    if session.eval(JS_OPEN_CHAT_MENU).await?.as_bool() != Some(true) {
        anyhow::bail!("대화 메뉴 버튼을 찾지 못했습니다");
    }
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    if session.eval(JS_CLICK_DELETE_MENU).await?.as_bool() != Some(true) {
        anyhow::bail!("'삭제' 메뉴를 찾지 못했습니다");
    }
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let ok = session.eval(JS_CONFIRM_DELETE).await?.as_bool() == Some(true);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    Ok(ok)
}

/// 사이드바에서 '키워드에 맞는 다음 대화'의 옵션 메뉴를 연다. 반환: 열린 대화 제목.
fn js_open_next_chat(keyword_json: &str) -> String {
    format!(
        r#"(()=>{{
    const kws = {keyword_json}.map(k => k.toLowerCase()).filter(Boolean);
    const btns = [...document.querySelectorAll('button[aria-label$="옵션 더보기"]')];
    for (const b of btns) {{
        const t = (b.getAttribute('aria-label') || '').replace(/\s*옵션 더보기$/, '');
        const low = t.toLowerCase();
        if (kws.length === 0 || kws.some(k => low.includes(k))) {{
            b.scrollIntoView({{ block: 'center' }});
            b.click();
            return t;
        }}
    }}
    return '';
}})()"#
    )
}

/// UI: '자막' 관련 Gemini 대화를 사이드바에서 찾아 일괄 삭제한다. (되돌릴 수 없음)
#[tauri::command]
pub async fn purge_chats_cmd(
    keywords: Option<Vec<String>>,
    limit: Option<usize>,
    paths: tauri::State<'_, Paths>,
    chrome: tauri::State<'_, ChromeState>,
) -> Result<usize, String> {
    let kws = keywords.unwrap_or_else(|| vec!["자막".to_string(), "srt".to_string()]);
    let keyword_json = serde_json::to_string(&kws).map_err(|e| e.to_string())?;
    let max = limit.unwrap_or(300);
    let mut guard = chrome.inner.lock().await;
    guard.ensure(&paths, true).await.map_err(|e| e.to_string())?;
    guard
        .navigate("https://gemini.google.com/app")
        .await
        .map_err(|e| e.to_string())?;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

    let script = js_open_next_chat(&keyword_json);
    let mut deleted = 0usize;
    for _ in 0..max {
        let title = guard
            .eval(&script)
            .await
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        if title.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        if guard.eval(JS_CLICK_DELETE_MENU).await.ok().and_then(|v| v.as_bool()) != Some(true) {
            // 메뉴가 안 열렸으면 ESC 로 닫고 다음 항목 시도
            let _ = guard.eval("document.body.click()").await;
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            continue;
        }
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        if guard.eval(JS_CONFIRM_DELETE).await.ok().and_then(|v| v.as_bool()) == Some(true) {
            deleted += 1;
        }
        tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    }
    Ok(deleted)
}

/// UI: 선택한 작업의 Gemini 대화를 지금 삭제한다.
#[tauri::command]
pub async fn delete_chat_cmd(
    job_id: i64,
    db: tauri::State<'_, Db>,
    paths: tauri::State<'_, Paths>,
    chrome: tauri::State<'_, ChromeState>,
) -> Result<bool, String> {
    let url = db
        .chat_url_of(job_id)
        .map_err(|e| e.to_string())?
        .ok_or("이 작업에는 대화 URL 이 없습니다")?;
    let mut g = chrome.inner.lock().await;
    g.ensure(&paths, true).await.map_err(|e| e.to_string())?;
    delete_chat(&mut g, &url).await.map_err(|e| e.to_string())
}

fn drive_id(href: &str) -> Option<String> {
    for pat in ["/d/", "id="] {
        if let Some(i) = href.find(pat) {
            let rest = &href[i + pat.len()..];
            let id: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if id.len() > 10 {
                return Some(id);
            }
        }
    }
    None
}

fn list_srt(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("srt"))
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Drive 파일 id 를 Chrome 다운로드로 받아 로컬 경로를 돌려준다.
/// authuser 를 주면 그 구글 계정 컨텍스트로 다운로드한다 (계정 혼동 방지).
async fn download_drive_id(
    session: &mut ChromeSession,
    paths: &Paths,
    id: &str,
    authuser: Option<&str>,
) -> anyhow::Result<PathBuf> {
    let start = std::time::SystemTime::now();
    // 다운로드 전용 하위 폴더: cache 의 다른 .srt(rclone 파트·동시 다운로드)와 섞이지 않게 격리한다.
    let dl_dir = paths.cache_dir.join(format!("dl_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&dl_dir);
    std::fs::create_dir_all(&dl_dir)?;

    let result = download_into(session, &dl_dir, id, authuser, start).await;
    if result.is_err() {
        // 실패·중단 시 격리 폴더를 남기지 않는다 (다음 시도의 SRT 오인 방지)
        let _ = std::fs::remove_dir_all(&dl_dir);
    }
    result
}

async fn download_into(
    session: &mut ChromeSession,
    dl_dir: &Path,
    id: &str,
    authuser: Option<&str>,
    start: std::time::SystemTime,
) -> anyhow::Result<PathBuf> {
    let mut url = format!("https://drive.google.com/uc?export=download&id={id}");
    if let Some(e) = authuser {
        url.push_str(&format!("&authuser={e}"));
    }
    {
        let cdp = session.cdp().await?;
        cdp.cmd(
            "Page.setDownloadBehavior",
            serde_json::json!({ "behavior": "allow", "downloadPath": dl_dir.to_string_lossy() }),
        )
        .await?;
        cdp.cmd(
            "Page.navigate",
            serde_json::json!({ "url": url }),
        )
        .await?;
    }
    // 다운로드는 현재 탭을 바꾸지 않고 파일만 생성된다 → 수정시각 기준으로 새 파일을 찾는다
    for _ in 0..60 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let fresh = list_srt(dl_dir).into_iter().find(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .map(|m| m >= start)
                .unwrap_or(false)
        });
        if let Some(p) = fresh {
            return Ok(p);
        }
    }
    anyhow::bail!("드라이브 다운로드 타임아웃 ({id})")
}

async fn harvest_job(
    db: &Db,
    paths: &Paths,
    conf: &Path,
    remote: &str,
    names: &[String],
    job: &HarvestJob,
) -> anyhow::Result<bool> {
    let parts = db.parts_for_job(job.id)?;
    let Some(wanted) = wanted_srts(&parts, names, &job.alias_stem, job.message.as_deref()) else {
        return Ok(false);
    };

    let mut local_parts: Vec<(f64, String)> = Vec::new();
    for (no, offset, name) in &wanted {
        let local = paths.cache_dir.join(name);
        rclone_copyto(&paths.rclone(), conf, remote, name, &local).await?;
        let content = std::fs::read_to_string(&local)
            .map_err(|e| anyhow::anyhow!("SRT 읽기 실패 {}: {e}", local.display()))?;
        db.mark_part_srt(job.id, *no, &local.to_string_lossy())?;
        local_parts.push((*offset, content));
    }

    let merged = subs::merge_parts(&local_parts);
    if merged.trim().is_empty() {
        anyhow::bail!("병합 결과가 비었습니다 (파트 {}개)", local_parts.len());
    }

    let out = if let Some(vid) = crate::youtube::extract_video_id(&job.path) {
        // 유튜브 링크 작업: 로컬 원본 파일이 없으므로 데이터 폴더에 저장하고 오버레이 HTML 도 만든다.
        let yt_dir = paths.data_dir.join("youtube");
        let _ = std::fs::create_dir_all(&yt_dir);
        let srt_out = unique_output(&yt_dir, &vid);
        std::fs::write(&srt_out, &merged)?;
        let _ = crate::youtube::write_overlay_next_to_srt(&vid, &srt_out, &merged, job.message.as_deref());
        srt_out
    } else {
        let source = Path::new(&job.path);
        let dir = source.parent().unwrap_or(Path::new("."));
        let stem = source
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "subtitle".to_string());
        let out = unique_output(dir, &stem);
        std::fs::write(&out, merged)?;
        out
    };
    db.mark_harvested(job.id, &out.to_string_lossy())?;

    // 수신 완료 → MP3 즉시 삭제 (재시도 대기만 TTL 보존)
    let mut mp3_files: Vec<String> = job
        .mp3_path
        .as_deref()
        .unwrap_or("")
        .split('|')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    mp3_files.extend(db.part_mp3_paths(job.id).unwrap_or_default());
    for mp3 in mp3_files {
        let _ = std::fs::remove_file(mp3);
    }
    Ok(true)
}

/// 수신할 SRT 파일명을 고른다 (part_no, 시작 오프셋, 파일명).
/// ⚠️ 1파트(분할 없음)는 MP3/SRT 이름에 `__p1` 접미사가 없으므로 plain alias 로 매칭한다.
/// parts 행은 1파트도 기록되므로, parts 가 비었을 때만 plain 을 쓰면 영원히 못 받는다.
fn wanted_srts(
    parts: &[(i64, f64, f64)],
    names: &[String],
    alias: &str,
    title: Option<&str>,
) -> Option<Vec<(i64, f64, String)>> {
    if parts.len() <= 1 {
        let name = pick_srt(names, alias, title, None)?;
        return Some(vec![(1, 0.0, name)]);
    }
    let mut wanted = Vec::new();
    for (no, start, _end) in parts {
        let name = pick_srt(names, alias, title, Some(*no))?;
        wanted.push((*no, *start, name));
    }
    Some(wanted)
}

/// 파일명/제목 매칭용 정규화: 소문자 + 영숫자만 유지.
fn norm_key(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn pick_srt(names: &[String], alias: &str, title: Option<&str>, part: Option<i64>) -> Option<String> {
    let prefix = match part {
        Some(no) => format!("{alias}__p{no}"),
        None => alias.to_string(),
    };
    let by_alias = names
        .iter()
        .filter(|n| n.to_ascii_lowercase().ends_with(".srt") && n.starts_with(&prefix))
        .min()
        .cloned();
    if by_alias.is_some() {
        return by_alias;
    }
    // 별칭이 아니라 '영상 제목'으로 저장된 SRT 도 회수한다
    // (실측: [a16z]_OpenAI_CEO_on_Why_..._Predict.srt 처럼 제목 파일명으로 저장됨).
    let title_key = title.map(norm_key).filter(|t| t.chars().count() >= 8)?;
    names
        .iter()
        .filter(|n| n.to_ascii_lowercase().ends_with(".srt"))
        .filter(|n| match part {
            Some(no) => n.contains(&format!("__p{no}")),
            None => !n.contains("__p"),
        })
        .filter(|n| norm_key(n).contains(&title_key))
        .min()
        .cloned()
}

fn unique_output(dir: &Path, stem: &str) -> PathBuf {
    let base = dir.join(format!("{stem}.srt"));
    if !base.exists() {
        return base;
    }
    for i in 2..1000 {
        let p = dir.join(format!("{stem}.{i}.srt"));
        if !p.exists() {
            return p;
        }
    }
    base
}

async fn rclone_list(rclone: &Path, conf: &Path, remote: &str) -> anyhow::Result<Vec<String>> {
    let mut cmd = tokio::process::Command::new(rclone);
    crate::winproc::hide_console_tokio(&mut cmd);
    let out = cmd
        .arg("--config")
        .arg(conf)
        .args(["lsjson", remote, "--files-only"])
        .output()
        .await?;
    if !out.status.success() {
        anyhow::bail!("rclone lsjson 실패: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let list: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    Ok(list
        .iter()
        .filter_map(|v| v.get("Name").and_then(|n| n.as_str()).map(str::to_string))
        .collect())
}

async fn rclone_copyto(
    rclone: &Path,
    conf: &Path,
    remote: &str,
    name: &str,
    local: &Path,
) -> anyhow::Result<()> {
    let mut cmd = tokio::process::Command::new(rclone);
    crate::winproc::hide_console_tokio(&mut cmd);
    let out = cmd
        .arg("--config")
        .arg(conf)
        .arg("copyto")
        .arg(format!("{remote}{name}"))
        .arg(local)
        .output()
        .await?;
    if !out.status.success() {
        anyhow::bail!("rclone copyto 실패 {name}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// 구드 워처: 시작 직후 1회 + 60초 주기. sent 작업이 있을 때만 조회한다 (rclone 우선, 조용히).
/// rclone 이 등록되지 않아 "수신 확인 버튼"으로만 확인 가능한 조건이면,
/// sent 작업이 있는 동안 5분에 1회 버튼과 동일한 브라우저 수확을 자동 실행한다.
pub fn spawn_watcher(handle: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut first = true;
        let mut last_browser: Option<std::time::Instant> = None;
        loop {
            if first {
                // 재시작 직후엔 '자막대기(sent)' 작업이 곧바로 수신 점검을 받도록 짧게만 기다린다.
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                first = false;
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(WATCH_INTERVAL_SEC)).await;
            }
            let (Some(db), Some(paths)) = (handle.try_state::<Db>(), handle.try_state::<Paths>()) else {
                continue;
            };
            let chrome = handle.try_state::<ChromeState>();
            // DB 의 rclone_conf 설정을 우선한다 (기본 경로만 보면 설정된 conf 를 놓친다).
            let conf_ok = db
                .get_setting("rclone_conf")
                .ok()
                .flatten()
                .map(|p| std::path::Path::new(&p).is_file())
                .unwrap_or_else(|| paths.rclone_conf().is_file());
            // 작업 중이면서 수신 대기(sent) 큐가 있는 경우에만 자동 수신을 돌린다.
            if !db.has_jobs_in_state("sent") {
                continue;
            }
            if conf_ok {
                // ⚡ 자동 체크는 rclone 목록만(조용·빠름). 브라우저 수확은 '수신 확인' 버튼에서만.
                let summary = harvest_impl(&db, &paths, chrome.as_deref(), false).await;
                if summary.harvested > 0 {
                    use tauri::Emitter;
                    let _ = handle.emit("queue-changed", ());
                }
            } else {
                // 🆘 rclone 미등록 → 자동 조용 체크가 불가능한 조건.
                //    5분에 1회, '수신 확인' 버튼과 동일하게(브라우저 수확 허용) 실행한다.
                let due = last_browser
                    .map(|t| t.elapsed().as_secs() >= AUTO_BROWSER_HARVEST_SEC)
                    .unwrap_or(true);
                if due {
                    last_browser = Some(std::time::Instant::now());
                    let summary = harvest_impl(&db, &paths, chrome.as_deref(), true).await;
                    if summary.harvested > 0 {
                        use tauri::Emitter;
                        let _ = handle.emit("queue-changed", ());
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_matching_part() {
        let names = vec![
            "ns_abc__p1.srt".to_string(),
            "ns_abc__p2.srt".to_string(),
            "other.srt".to_string(),
        ];
        assert_eq!(pick_srt(&names, "ns_abc", None, Some(2)).unwrap(), "ns_abc__p2.srt");
        assert!(pick_srt(&names, "ns_zzz", None, None).is_none());
    }

    #[test]
    fn picks_title_named_srt_when_alias_missing() {
        // 실측: 구드에 [a16z]_OpenAI_CEO_... 처럼 제목 파일명으로 저장된 SRT 회수.
        let names = vec![
            "[a16z]_OpenAI_CEO_on_Why_The_Future_is_Getting_Harder_to_Predict.srt".to_string(),
            "other.srt".to_string(),
        ];
        let title = "OpenAI CEO on Why The Future is Getting Harder to Predict";
        assert_eq!(
            pick_srt(&names, "yt_oXqDllZfe5g", Some(title), None).unwrap(),
            "[a16z]_OpenAI_CEO_on_Why_The_Future_is_Getting_Harder_to_Predict.srt"
        );
        // 별칭 파일이 있으면 별칭이 우선이다.
        let names2 = vec![
            "yt_oXqDllZfe5g.srt".to_string(),
            "[a16z]_OpenAI_CEO_on_Why_The_Future_is_Getting_Harder_to_Predict.srt".to_string(),
        ];
        assert_eq!(
            pick_srt(&names2, "yt_oXqDllZfe5g", Some(title), None).unwrap(),
            "yt_oXqDllZfe5g.srt"
        );
    }

    #[test]
    fn single_part_uses_plain_alias_name() {
        // 1파트: parts 행이 있어도 `__p1` 없이 보내므로 plain 이름을 잡아야 한다.
        let parts = vec![(1, 0.0, 300.0)];
        let names = vec!["ns_abc.srt".to_string(), "ns_abc__p1.srt".to_string()];
        let w = wanted_srts(&parts, &names, "ns_abc", None).unwrap();
        assert_eq!(w, vec![(1, 0.0, "ns_abc.srt".to_string())]);

        // 2파트: `__p{n}` 이름을 각각 쓴다.
        let parts2 = vec![(1, 0.0, 100.0), (2, 100.0, 200.0)];
        let names2 = vec!["ns_abc__p1.srt".to_string(), "ns_abc__p2.srt".to_string()];
        let w2 = wanted_srts(&parts2, &names2, "ns_abc", None).unwrap();
        assert_eq!(w2.len(), 2);
        assert_eq!(w2[1].2, "ns_abc__p2.srt");

        // 1파트인데 `__p1` 만 있어도 prefix 매칭으로 잡힌다 (하위 호환).
        let names3 = vec!["ns_abc__p1.srt".to_string()];
        assert_eq!(wanted_srts(&parts, &names3, "ns_abc", None).unwrap()[0].2, "ns_abc__p1.srt");
    }

    #[test]
    fn unique_output_avoids_overwrite() {
        let dir = std::env::temp_dir().join(format!("nyangsub_out_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.srt"), b"x").unwrap();
        assert_eq!(unique_output(&dir, "a"), dir.join("a.2.srt"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn empty_srt_marks_harvested() {
        let dir = std::env::temp_dir().join(format!("nyangsub_empty_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("clip.mp4");
        std::fs::write(&media, b"x").unwrap();
        let db = Db::open(&dir.join("app.db")).unwrap();
        db.insert_ingested(&media.to_string_lossy(), 1, None, Some(1.0), None)
            .unwrap();
        let job_id = db.jobs_to_prepare().unwrap()[0].id;
        let out = finish_empty_srt(&db, job_id, &media.to_string_lossy(), None, "음성/대사 없음")
            .unwrap()
            .expect("빈 자막 생성");
        assert!(Path::new(&out).is_file());
        assert_eq!(std::fs::metadata(&out).unwrap().len(), 0);
        assert!(!db.has_jobs_in_state("ingested"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
