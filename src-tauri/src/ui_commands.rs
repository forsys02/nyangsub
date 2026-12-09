//! GUI에서 호출하는 추가 커맨드.
//! CLI 전용 플로우(ask/skill-update/fetch)를 UI에서도 쓸 수 있게 노출한다.
//! ※ generate_handler! 와 같은 모듈에 두면 #[tauri::command] 매크로 이름이 충돌하므로 별도 모듈로 분리.

use tauri::State;

use crate::{ask_flow, chrome, config, fetch_latest_srt, ingest, review, skill_sync_flow, skill_update_flow};

/// UI: SRT 를 VAD 음성 구간과 대조해 커버리지/판정 리포트를 돌려준다.
#[tauri::command]
pub async fn review_srt_cmd(
    srt_path: String,
    media: String,
    paths: State<'_, config::Paths>,
) -> Result<review::ReviewReport, String> {
    let text = std::fs::read_to_string(&srt_path).map_err(|e| e.to_string())?;
    let media_path = std::path::Path::new(&media);
    let duration = ingest::probe_duration(&paths.ffprobe(), media_path)
        .await
        .unwrap_or(0.0);
    let speech = review::detect_speech(&paths.ffmpeg(), media_path, duration).await;
    Ok(review::review(&text, &speech, duration))
}

/// UI: 프롬프트 파일을 Gemini 에 보내고 답변을 data_dir/ask_reply.txt 에 저장한다.
/// CLI 플로우를 별도 스레드에서 재사용하므로 앱의 Chrome 을 먼저 닫아 프로필 충돌을 막는다.
#[tauri::command]
pub async fn ask_file_cmd(
    prompt_file: String,
    chrome: State<'_, chrome::ChromeState>,
) -> Result<String, String> {
    {
        let mut guard = chrome.inner.lock().await;
        guard.close();
    }
    let path = prompt_file.clone();
    tokio::task::spawn_blocking(move || ask_flow(&path))
        .await
        .map_err(|e| e.to_string())?;
    Ok(config::Paths::resolve()
        .map(|p| p.data_dir.join("ask_reply.txt").to_string_lossy().to_string())
        .unwrap_or_else(|_| "ask_reply.txt".into()))
}

/// UI: 로컬 srt 스킬 TXT 의 요청사항을 Gemini 스킬에 원격 반영한다.
#[tauri::command]
pub async fn skill_update_cmd(chrome: State<'_, chrome::ChromeState>) -> Result<String, String> {
    {
        let mut guard = chrome.inner.lock().await;
        guard.close();
    }
    tokio::task::spawn_blocking(skill_update_flow)
        .await
        .map_err(|e| e.to_string())?;
    Ok("스킬 요청사항 갱신 완료".into())
}

/// UI: 로컬 srt 스킬 TXT 와 Gemini 스킬을 대조해 최신 쪽으로 동기화한다.
#[tauri::command]
pub async fn skill_sync_cmd(chrome: State<'_, chrome::ChromeState>) -> Result<String, String> {
    {
        let mut guard = chrome.inner.lock().await;
        guard.close();
    }
    tokio::task::spawn_blocking(skill_sync_flow)
        .await
        .map_err(|e| e.to_string())
}

/// UI: 최근 대화의 Drive 링크에서 SRT 를 직접 받아 원본 옆에 배치한다.
#[tauri::command]
pub async fn fetch_latest_cmd(
    alias: String,
    chrome: State<'_, chrome::ChromeState>,
) -> Result<String, String> {
    {
        let mut guard = chrome.inner.lock().await;
        guard.close();
    }
    let a = alias.clone();
    tokio::task::spawn_blocking(move || fetch_latest_srt(&a))
        .await
        .map_err(|e| e.to_string())?;
    Ok(format!("수신 완료: {alias}"))
}

/// UI: 기본 플레이어로 미디어를 즉시 재생한다.
#[tauri::command]
pub fn play_media(path: String) -> Result<(), String> {
    let p = std::path::Path::new(&path);
    if !p.exists() {
        return Err(format!("파일이 없습니다: {path}"));
    }
    #[cfg(target_os = "windows")]
    {
        // [BUGFIX] 이전 구현은 따옴표를 문자열 안에 직접 넣어("\"%VAR%\"") 넘겼고,
        //   Rust 가 그 인자를 직렬화할 때 내부 따옴표를 \" 로 이스케이프해서
        //   cmd 가 경로 앞뒤에 백슬래시를 붙여버렸다 (\G:\...\ → 파일 없음).
        //   → 경로를 그대로 인자로 넘기면 Rust 가 올바르게 인용해 준다.
        //   단 cmd 는 따옴표 안에서도 %VAR% 를 확장하므로, '%' 가 있는 경로는
        //     cmd 를 거치지 않고 explorer 로 연다.
        if path.contains('%') {
            std::process::Command::new("explorer")
                .arg(&path)
                .spawn()
                .map_err(|e| e.to_string())?;
        } else {
            let mut cmd = std::process::Command::new("cmd");
            crate::winproc::hide_console(&mut cmd);
            cmd.args(["/C", "start", "", &path])
                .spawn()
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// UI: 기본 브라우저로 URL(예: Gemini 대화)을 연다.
/// 구글 서비스 URL 은 저장된 구드 계정을 authuser 로 붙여 '다른 계정'으로 열리는 것을 막는다.
#[tauri::command]
pub fn open_url(url: String, db: State<'_, crate::db::Db>) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("URL 이 아닙니다: {url}"));
    }
    let email = db.get_setting("gdrive_account_email").ok().flatten();
    open_external(&with_authuser(&url, email.as_deref()))
}

/// UI: 오버레이 HTML 을 임시 로컬 웹서버(후보 포트 5개)로 잠깐 띄우고 브라우저에서 연다.
/// YouTube IFrame 이 file:// 오리진을 거부(에러 153)하므로 http 서빙이 필요하다.
/// 경로가 srt 면 옆의 `.overlay.html` / `.html` 을 찾아서 연다.
#[tauri::command]
pub fn open_overlay_preview(path: String) -> Result<String, String> {
    let p = std::path::Path::new(path.trim());
    let is_html = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("html"))
        .unwrap_or(false);
    let html = if is_html {
        Some(p.to_path_buf())
    } else {
        [p.with_extension("overlay.html"), p.with_extension("html")]
            .into_iter()
            .find(|c| c.is_file())
    };
    let html = html
        .filter(|h| h.is_file())
        .ok_or_else(|| format!("오버레이 HTML 이 없습니다: {}", p.display()))?;
    let url = crate::preview::serve_preview(&html, &crate::preview::PREVIEW_PORTS, crate::preview::PREVIEW_TTL)?;
    open_external(&url)?;
    Ok(url)
}

/// 기본 브라우저로 URL 을 연다 (콘솔 창 숨김).
fn open_external(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(0x08000000)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 구글 서비스 URL 에 authuser=<이메일> 을 붙인다 (이미 authuser 가 있으면 그대로 둔다).
fn with_authuser(url: &str, email: Option<&str>) -> String {
    let Some(email) = email.map(str::trim).filter(|e| !e.is_empty()) else {
        return url.to_string();
    };
    let google = [
        "gemini.google.com",
        "drive.google.com",
        "accounts.google.com",
        "docs.google.com",
    ]
    .iter()
    .any(|h| url.contains(h));
    if !google || url.contains("authuser=") {
        return url.to_string();
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}authuser={email}")
}

#[cfg(test)]
mod tests {
    use super::with_authuser;

    #[test]
    fn appends_authuser_for_google_urls() {
        let e = Some("user@example.com");
        assert_eq!(
            with_authuser("https://gemini.google.com/app/abc", e),
            "https://gemini.google.com/app/abc?authuser=user@example.com"
        );
        // 기존 쿼리 유지 + 중복 부착 금지 + 비구글 URL 불변
        assert_eq!(
            with_authuser("https://drive.google.com/open?id=1", e),
            "https://drive.google.com/open?id=1&authuser=user@example.com"
        );
        assert_eq!(
            with_authuser("https://gemini.google.com/app/abc?authuser=0", e),
            "https://gemini.google.com/app/abc?authuser=0"
        );
        assert_eq!(with_authuser("https://example.com/x", e), "https://example.com/x");
        assert_eq!(with_authuser("https://gemini.google.com/app/abc", None), "https://gemini.google.com/app/abc");
    }
}

/// UI: 탐색기에서 해당 파일(또는 폴더)을 선택 상태로 연다.
#[tauri::command]
pub fn open_in_explorer(path: String) -> Result<(), String> {
    let p = std::path::Path::new(path.trim());
    if !p.exists() {
        if let Some(parent) = p.parent() {
            if parent.exists() {
                #[cfg(target_os = "windows")]
                {
                    std::process::Command::new("explorer")
                        .arg(parent)
                        .spawn()
                        .map_err(|e| e.to_string())?;
                    return Ok(());
                }
            }
        }
        return Err(format!("경로를 찾을 수 없습니다: {path}"));
    }
    #[cfg(target_os = "windows")]
    {
        // ⚠️ `explorer /select,"경로"` 를 한 인자 문자열로 넘기면 explorer 가 인자를
        //    잘못 파싱해 조용히 아무것도 열지 않는다. `/select,` 와 경로를 별도 인자로 준다.
        let mut cmd = std::process::Command::new("explorer");
        if p.is_file() {
            cmd.arg("/select,").arg(p);
        } else {
            cmd.arg(p);
        }
        cmd.spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}
