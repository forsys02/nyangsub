//! rclone 계정 설정 상태 조회 및 앱 내 설정 가이드.
//! rclone 은 대화형 OAuth 가 필요하므로, 앱은 (1) 현재 상태를 진단하고
//! (2) 사용자가 설정 마법사를 완료할 수 있도록 rclone config 창을 띄운다.

use std::path::Path;

use serde::Serialize;
use tauri::State;

use crate::config::Paths;
use crate::db::Db;

#[derive(Debug, Serialize)]
pub struct RcloneAccountStatus {
    /// 사용 중인 rclone 설정 파일 경로
    pub conf_path: String,
    /// 설정 파일 존재 여부
    pub conf_exists: bool,
    /// rclone 실행 파일 존재 여부
    pub binary_exists: bool,
    /// 현재 선택된 remote (예: gd_default:)
    pub remote: String,
    /// 설정된 remote 목록
    pub remotes: Vec<String>,
    /// 현재 remote 가 설정 파일에 존재하는지
    pub remote_configured: bool,
    /// 현재 remote 의 실제 소유 계정 이메일 (읽을 수 있으면)
    pub remote_email: Option<String>,
    /// 기대하는 구글 계정 (브라우저 로그인 계정)
    pub expected_email: Option<String>,
    /// 계정이 일치하는지 (None = 확인 불가)
    pub email_match: Option<bool>,
    /// 전체적으로 수신 준비가 됐는지
    pub ready: bool,
    /// 사용자에게 보여줄 안내 메시지
    pub message: String,
}

/// rclone 실행 파일이 실제로 동작하는지 확인한다 (`rclone version`).
fn rclone_works(binary: &Path) -> bool {
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt as _;
        let mut c = std::process::Command::new(binary);
        c.creation_flags(0x08000000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(not(windows))]
    let mut cmd = std::process::Command::new(binary);

    cmd.arg("version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 설정 파일에서 remote 이름 목록을 읽는다 (rclone listremotes).
fn list_remotes(binary: &Path, conf: &Path) -> Vec<String> {
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt as _;
        let mut c = std::process::Command::new(binary);
        c.creation_flags(0x08000000);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = std::process::Command::new(binary);

    let out = cmd
        .arg("--config")
        .arg(conf)
        .arg("listremotes")
        .output()
        .ok();
    match out {
        Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|s| s.trim().trim_end_matches(':').to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// rclone.conf 에서 특정 remote 의 token JSON 문자열을 추출한다.
fn get_remote_token(conf: &Path, remote: &str) -> Option<String> {
    let text = std::fs::read_to_string(conf).ok()?;
    let target = format!("[{}]", remote.trim_end_matches(':'));
    let mut in_section = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed.eq_ignore_ascii_case(&target);
            continue;
        }
        if in_section && trimmed.starts_with("token") {
            if let Some((_, val)) = trimmed.split_once('=') {
                return Some(val.trim().to_string());
            }
        }
    }
    None
}

/// Google Drive v3 about API 로 access_token 의 실제 사용자 이메일을 0.2초 만에 직접 확인한다.
fn email_from_token(token_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(token_json).ok()?;
    let access_token = v.get("access_token")?.as_str()?;
    let resp: serde_json::Value = ureq::get("https://www.googleapis.com/drive/v3/about?fields=user(emailAddress)")
        .set("Authorization", &format!("Bearer {access_token}"))
        .timeout(std::time::Duration::from_secs(4))
        .call()
        .ok()?
        .into_json()
        .ok()?;
    resp.get("user")
        .and_then(|u| u.get("emailAddress"))
        .and_then(|e| e.as_str())
        .map(|s| s.to_string())
}

/// remote 루트 항목의 owner 메타데이터에서 실제 계정 이메일을 읽는다.
/// 1순위: rclone.conf 에 저장된 token 으로 Drive API 직접 조회 (0.2초)
/// 2순위: lsjson 메타데이터 조회 폴백
async fn remote_email(binary: &Path, conf: &Path, remote: &str) -> Option<String> {
    if let Some(token) = get_remote_token(conf, remote) {
        if let Some(email) = email_from_token(&token) {
            return Some(email);
        }
    }

    let mut cmd = tokio::process::Command::new(binary);
    crate::winproc::hide_console_tokio(&mut cmd);
    // cold start(디스크 캐시 없음)에서 lsjson 이 19초까지 걸리는 실측이 있어 30초로 둔다.
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        cmd.arg("--config")
            .arg(conf)
            .args(["lsjson", remote, "--max-depth", "1", "--metadata"])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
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

/// UI: 현재 rclone 계정 설정 상태를 진단한다.
#[tauri::command]
pub async fn rclone_status(db: State<'_, Db>, paths: State<'_, Paths>) -> Result<RcloneAccountStatus, String> {
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());
    let binary = paths.rclone();
    let binary_exists = binary.is_file() && rclone_works(&binary);
    let conf_exists = conf.is_file();
    let remote = db
        .get_setting("gdrive_remote")
        .ok()
        .flatten()
        .unwrap_or_else(|| "gd_forsys02:".to_string());
    let remote_name = remote.trim_end_matches(':');

    let remotes = if binary_exists && conf_exists {
        list_remotes(&binary, &conf)
    } else {
        Vec::new()
    };
    let remote_configured = remotes.iter().any(|r| r == remote_name);

    let expected_email = db.get_setting("gdrive_account_email").ok().flatten();
    let remote_email = if remote_configured {
        remote_email(&binary, &conf, &remote).await
    } else {
        None
    };
    let email_match = match (&remote_email, &expected_email) {
        (Some(r), Some(e)) => Some(r.eq_ignore_ascii_case(e)),
        _ => None,
    };

    let ready = binary_exists && conf_exists && remote_configured && email_match.unwrap_or(false);
    let message = if !binary_exists {
        "rclone 실행 파일을 찾지 못했습니다. 앱 bin 폴더에 rclone.exe를 넣어 주세요.".to_string()
    } else if !conf_exists {
        "rclone 설정 파일이 없습니다. 아래 [계정 설정]을 눌러 구글 드라이브 계정을 연결하세요.".to_string()
    } else if !remote_configured {
        format!("remote '{remote_name}'가 설정 파일에 없습니다. [계정 설정]에서 해당 이름으로 추가하세요.")
    } else if email_match == Some(false) {
        format!(
            "계정 불일치: rclone={} / 기대={} → [계정 설정]에서 기대 계정으로 다시 연결하세요.",
            remote_email.as_deref().unwrap_or("?"),
            expected_email.as_deref().unwrap_or("-")
        )
    } else if email_match.is_none() {
        "remote 계정을 확인하지 못했습니다. 네트워크/권한을 확인하세요.".to_string()
    } else {
        format!("사용 준비 완료: {remote} → {}", expected_email.as_deref().unwrap_or("?"))
    };

    Ok(RcloneAccountStatus {
        conf_path: conf.to_string_lossy().to_string(),
        conf_exists,
        binary_exists,
        remote,
        remotes,
        remote_configured,
        remote_email,
        expected_email,
        email_match,
        ready,
        message,
    })
}

/// 앱 시작 즉시 표시용 저장값 (rclone 실행 없이 DB 변수만 읽는다).
#[derive(Debug, Serialize)]
pub struct SavedRcloneAccount {
    pub email: Option<String>,
    pub remote: Option<String>,
}

/// UI: "현재 등록된 구글 계정"을 앱 켜지자마자 바로 보여주기 위한 초고속 조회.
/// rclone 상태 진단(rclone_status)은 수 초 걸릴 수 있으므로, 저장된 변수값을 먼저 표시한다.
#[tauri::command]
pub fn rclone_saved_account(db: State<'_, Db>) -> SavedRcloneAccount {
    SavedRcloneAccount {
        email: db.get_setting("gdrive_account_email").ok().flatten(),
        remote: db.get_setting("gdrive_remote").ok().flatten(),
    }
}

/// rclone authorize 출력에서 OAuth 토큰 JSON 을 추출한다.
fn extract_token_json(raw: &str) -> Option<String> {
    let body = match (raw.find("--->"), raw.rfind("<---")) {
        (Some(a), Some(b)) if b > a => &raw[a + 4..b],
        _ => raw,
    };
    let start = body.find('{')?;
    let end = body.rfind('}')?;
    let v: serde_json::Value = serde_json::from_str(body[start..=end].trim()).ok()?;
    if v.get("access_token").is_some() {
        Some(v.to_string())
    } else {
        None
    }
}

/// 이메일 주소에서 remote 이름을 생성한다.
/// 예: user@example.com -> gd_user
/// 예: other@example.com -> gd_other
fn remote_name_from_email(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    let clean: String = local
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let clean = clean.trim_matches('_').to_ascii_lowercase();
    let base = if clean.is_empty() {
        "account".to_string()
    } else {
        clean
    };
    format!("gd_{base}")
}

/// 이메일 주소를 바탕으로 중복되지 않는 최적의 remote 이름을 결정한다.
/// 예: user@example.com -> gd_user (동일 계정 갱신이면 그대로 사용, 다른 계정과 중복 시 gd_user_2)
fn resolve_remote_name(email_opt: Option<&str>, existing: &[String], conf: &Path) -> String {
    if let Some(email) = email_opt {
        let base = remote_name_from_email(email);
        // 만약 기존 목록에 없으면 바로 사용
        if !existing.iter().any(|r| r == &base) {
            return base;
        }
        // 기존 목록에 있다면, 기존 remote 의 계정과 일치하는지 확인 (일치하면 같은 계정 갱신이므로 base 그대로 사용)
        if let Some(existing_email) = get_remote_token(conf, &base).and_then(|t| email_from_token(&t)) {
            if existing_email.eq_ignore_ascii_case(email) {
                return base;
            }
        }
        // 다른 계정인데 이름이 겹친다면 _2, _3 넘버링
        return (2..)
            .map(|n| format!("{base}_{n}"))
            .find(|c| !existing.iter().any(|r| r == c))
            .unwrap();
    }

    // 이메일 확인 불가 시 fallback: gd_account1, 2...
    (1..)
        .map(|n| format!("gd_account{n}"))
        .find(|c| !existing.iter().any(|r| r == c))
        .unwrap()
}

/// UI: 새 구글 계정을 브라우저 인증만으로 간단히 등록한다.
/// `rclone authorize`가 구글 로그인 웹페이지를 열고, 받은 토큰으로 새 remote 를 만든 뒤
/// 확인된 이메일을 수신 계정으로 지정한다. 콘솔 마법사 불필요.
#[tauri::command]
pub async fn rclone_add_account(
    app: tauri::AppHandle,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
) -> Result<String, String> {
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());
    if let Some(parent) = conf.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bin = paths.rclone();
    if !bin.is_file() {
        return Err(format!("rclone 실행 파일이 없습니다: {}", bin.display()));
    }

    // 1) 브라우저 OAuth (콘솔 창 없이 브라우저 페이지만 열린다)
    let mut cmd = tokio::process::Command::new(&bin);
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(["authorize", "drive"]);
    let out = tokio::time::timeout(std::time::Duration::from_secs(300), cmd.output())
        .await
        .map_err(|_| "브라우저 인증 시간 초과(5분). 다시 시도해 주세요.".to_string())?
        .map_err(|e| format!("rclone authorize 실행 실패: {e}"))?;
    let raw = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let token = extract_token_json(&raw).ok_or_else(|| {
        let tail: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
        format!("인증 토큰을 읽지 못했습니다. rclone 출력: {}", tail.join(" / "))
    })?;

    // 브라우저 인증 성공 알림 (프론트엔드 진행 문구 전환)
    use tauri::Emitter;
    let _ = app.emit("rclone-step", "계정 정보 확인 및 동기화 중…");

    // 2) 토큰에서 계정 이메일 즉시 추출 (0.2초)
    let email = email_from_token(&token);

    // 3) 계정 이메일 기반 remote 이름 결정: user@example.com -> gd_user
    let existing = list_remotes(&bin, &conf);
    let name = resolve_remote_name(email.as_deref(), &existing, &conf);

    // 4) remote 생성 (비대화형)
    let mut cmd = tokio::process::Command::new(&bin);
    crate::winproc::hide_console_tokio(&mut cmd);
    let out = cmd
        .arg("--config")
        .arg(&conf)
        .args(["config", "create", &name, "drive", "scope", "drive", "token", &token])
        .output()
        .await
        .map_err(|e| format!("rclone config create 실행 실패: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "remote 생성 실패: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    // 5) 계정 이메일 최종 확인 (토큰에서 못 구했으면 remote_email 폴백)
    let remote = format!("{name}:");
    let email = match email {
        Some(e) => Some(e),
        None => remote_email(&bin, &conf, &remote).await,
    };
    db.set_setting("gdrive_remote", &remote).map_err(|e| e.to_string())?;
    if let Some(e) = &email {
        db.set_setting("gdrive_account_email", e).map_err(|e| e.to_string())?;
    }
    Ok(format!(
        "새 계정 등록 완료: {remote} ({}) → 수신 계정으로 지정했습니다.",
        email.unwrap_or_else(|| "이메일 확인 불가".into())
    ))
}

/// UI: rclone 대화형 설정 마법사를 별도 콘솔 창에서 연다.
/// rclone config 는 OAuth 브라우저 리다이렉트가 필요하므로 앱이 직접 입력할 수 없다.
#[tauri::command]
pub fn rclone_setup(db: State<'_, Db>, paths: State<'_, Paths>) -> Result<String, String> {
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());
    if let Some(parent) = conf.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let remote = db
        .get_setting("gdrive_remote")
        .ok()
        .flatten()
        .unwrap_or_else(|| "gd_forsys02".to_string());
    let remote_name = remote.trim_end_matches(':');
    let bin = paths.rclone();
    if !bin.is_file() {
        return Err(format!("rclone 실행 파일이 없습니다: {}", bin.display()));
    }

    // 새 콘솔 창에서 대화형 설정을 띄운다 (사용자가 브라우저 OAuth를 완료).
    // rclone config 는 remote 이름을 직접 입력받으므로 이름은 안내문으로만 제공한다.
    #[cfg(windows)]
    {
        // 배치 파일: mode con 으로 크기/폰트를 지정해 읽기 편한 창을 만든다.
        //   cols/lines 는 모니터에 따라 잘릴 수 있어 중간 값(100x30)을 쓰고,
        //   시작 위치를 화면 중앙쯤으로 옮긴다.
        let script = format!(
            "@echo off\r\nchcp 65001 >nul\r\nmode con cols=100 lines=30\r\ntitle rclone account setup\r\necho.\r\necho === NyangSub rclone account setup ===\r\necho remote name to enter: {remote_name}\r\necho config file: {}\r\necho.\r\n\"{}\" --config \"{}\" config\r\npause\r\n",
            conf.display(), bin.display(), conf.display()
        );
        let bat = paths.data_dir.join("rclone_setup.bat");
        std::fs::write(&bat, script).map_err(|e| e.to_string())?;
        let bat_str = bat.to_string_lossy().to_string();
        // Windows Terminal(wt.exe)이 있으면 크기·폰트가 지정된 탭으로 연다.
        // 없으면 기존 cmd start 방식(배치 파일의 mode con)으로 폴백.
        let launched_wt = std::process::Command::new("wt")
            .args([
                "--window",
                "0",
                "--size",
                "110,36",
                "--title",
                "rclone account setup",
                "cmd",
                "/c",
                &bat_str,
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| true)
            .unwrap_or(false);
        if !launched_wt {
            std::process::Command::new("cmd")
                .args([
                    "/c",
                    "start",
                    "rclone account setup",
                    "/D",
                    &paths.data_dir.to_string_lossy(),
                    "cmd",
                    "/c",
                    &bat_str,
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(format!(
        "계정 설정 창을 열었습니다. remote 이름 '{}'으로 google drive를 추가하고, 이메일은 기대값({})과 같게 해 주세요.",
        remote_name,
        db.get_setting("gdrive_account_email").ok().flatten().unwrap_or_else(|| "미설정".into())
    ))
}

#[derive(Debug, Serialize)]
pub struct RcloneRemoteEntry {
    pub name: String,
    pub kind: String,
    pub is_active: bool,
}

#[derive(Debug, Serialize)]
pub struct RcloneConfigDetails {
    pub conf_path: String,
    pub active_remote: String,
    pub expected_email: String,
    pub entries: Vec<RcloneRemoteEntry>,
    pub raw_conf: String,
}

/// rclone.conf 원문에서 [section] 과 type = ... 을 파싱한다 (rclone 프로세스 호출 없이 즉시).
fn parse_rclone_conf_entries(text: &str, active_name: &str) -> Vec<RcloneRemoteEntry> {
    let mut out: Vec<RcloneRemoteEntry> = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_type = String::new();

    let flush = |out: &mut Vec<RcloneRemoteEntry>, name: Option<String>, kind: &mut String| {
        if let Some(n) = name {
            if !n.is_empty() {
                out.push(RcloneRemoteEntry {
                    is_active: n.eq_ignore_ascii_case(active_name),
                    name: n,
                    kind: if kind.is_empty() { "unknown".into() } else { kind.clone() },
                });
            }
        }
        kind.clear();
    };

    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
            flush(&mut out, cur_name.take(), &mut cur_type);
            cur_name = Some(t[1..t.len() - 1].trim().to_string());
        } else if cur_name.is_some() {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case("type") {
                    cur_type = v.trim().to_string();
                }
            }
        }
    }
    flush(&mut out, cur_name.take(), &mut cur_type);
    out
}

/// UI 웹 설정 모달용: 현재 rclone.conf 원문 + remote 목록 + 활성 계정 정보 조회 (콘솔 없음)
#[tauri::command]
pub fn rclone_list_details(db: State<'_, Db>, paths: State<'_, Paths>) -> Result<RcloneConfigDetails, String> {
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());
    let active_remote = db
        .get_setting("gdrive_remote")
        .ok()
        .flatten()
        .unwrap_or_else(|| "gd_forsys02:".to_string());
    let active_name = active_remote.trim_end_matches(':');
    let expected_email = db
        .get_setting("gdrive_account_email")
        .ok()
        .flatten()
        .unwrap_or_default();
    let raw_conf = std::fs::read_to_string(&conf).unwrap_or_default();
    let entries = parse_rclone_conf_entries(&raw_conf, active_name);
    Ok(RcloneConfigDetails {
        conf_path: conf.to_string_lossy().to_string(),
        active_remote,
        expected_email,
        entries,
        raw_conf,
    })
}

/// UI 웹 설정: 선택한 remote 를 활성 수신 계정으로 즉시 지정하고 이메일을 동기화한다.
#[tauri::command]
pub async fn rclone_select_remote(
    remote_name: String,
    expected_email: Option<String>,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
) -> Result<String, String> {
    let clean = remote_name.trim().trim_end_matches(':');
    if clean.is_empty() {
        return Err("remote 이름이 비어 있습니다.".into());
    }
    let remote = format!("{clean}:");
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());

    db.set_setting("gdrive_remote", &remote).map_err(|e| e.to_string())?;

    let explicit_email = expected_email
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let resolved_email = match explicit_email {
        Some(e) => Some(e),
        None => {
            if let Some(tok) = get_remote_token(&conf, clean) {
                email_from_token(&tok)
            } else {
                None
            }
        }
    };

    if let Some(ref em) = resolved_email {
        db.set_setting("gdrive_account_email", em).map_err(|e| e.to_string())?;
    }

    Ok(match resolved_email {
        Some(em) => format!("수신 계정 전환 완료: {remote} ({em})"),
        None => format!("수신 remote 전환 완료: {remote}"),
    })
}

/// UI 웹 설정: rclone.conf 에서 선택한 remote 를 콘솔 없이 즉시 삭제한다.
#[tauri::command]
pub async fn rclone_delete_remote(
    remote_name: String,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
) -> Result<String, String> {
    let clean = remote_name.trim().trim_end_matches(':');
    if clean.is_empty() {
        return Err("삭제할 remote 이름이 비어 있습니다.".into());
    }
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());
    let bin = paths.rclone();
    if !bin.is_file() {
        return Err(format!("rclone 실행 파일이 없습니다: {}", bin.display()));
    }
    let mut cmd = tokio::process::Command::new(&bin);
    crate::winproc::hide_console_tokio(&mut cmd);
    let out = cmd
        .arg("--config")
        .arg(&conf)
        .args(["config", "delete", clean])
        .output()
        .await
        .map_err(|e| format!("rclone config delete 실행 실패: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "remote 삭제 실패: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!("remote '{clean}' 삭제 완료"))
}

/// UI 웹 설정: rclone.conf 원문과 선택적 활성 remote/기대 이메일을 즉시 저장한다.
#[tauri::command]
pub fn rclone_save_conf(
    content: String,
    active_remote: Option<String>,
    expected_email: Option<String>,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
) -> Result<String, String> {
    let conf = db
        .get_setting("rclone_conf")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths.rclone_conf());
    if let Some(parent) = conf.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // 기존 파일 백업 후 즉시 저장
    if conf.is_file() {
        let bak = conf.with_extension("conf.bak");
        let _ = std::fs::copy(&conf, &bak);
    }
    let normalized = content.replace("\r\n", "\n");
    std::fs::write(&conf, normalized.as_bytes()).map_err(|e| format!("rclone.conf 저장 실패: {e}"))?;

    if let Some(r) = active_remote {
        let clean = r.trim().trim_end_matches(':');
        if !clean.is_empty() {
            db.set_setting("gdrive_remote", &format!("{clean}:")).map_err(|e| e.to_string())?;
        }
    }
    if let Some(em) = expected_email {
        let trimmed = em.trim();
        if !trimmed.is_empty() {
            db.set_setting("gdrive_account_email", trimmed).map_err(|e| e.to_string())?;
        }
    }
    Ok(format!("환경파일 저장 완료: {}", conf.display()))
}
