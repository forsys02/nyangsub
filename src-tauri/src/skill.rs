//! 스킬 원본(3필드: 이름/설명/요청사항) 파싱과 정규화 해시.
//! CRLF/LF·줄 끝 공백 차이로 인한 오탐을 막기 위해 정규화 후 해시한다.

use sha2::{Digest, Sha256};

use serde::Serialize;
use tauri::State;

use crate::chrome::ChromeState;
use crate::config::Paths;
use crate::db::Db;

/// exe 에 내장되는 기본 스킬 (배포 시점의 google.spark.skill.srt.TXT).
pub const DEFAULT_SKILL: &str = include_str!("../../assets/skill/srt.txt");

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SkillDoc {
    pub name: String,
    pub description: String,
    pub instructions: String,
}

impl SkillDoc {
    /// 원본 TXT(이름/값, 설명/값, 요청사항/본문)를 파싱한다.
    pub fn parse(raw: &str) -> anyhow::Result<Self> {
        let text = normalize(raw);
        let lines: Vec<&str> = text.lines().collect();
        let find = |marker: &str| lines.iter().position(|l| l.trim() == marker);

        let (Some(n), Some(d), Some(r)) = (find("이름"), find("설명"), find("요청사항")) else {
            return Ok(Self::default());
        };
        if !(n < d && d < r) {
            return Ok(Self::default());
        }

        Ok(Self {
            name: lines[n + 1..d].join("\n").trim().to_string(),
            description: lines[d + 1..r].join("\n").trim().to_string(),
            instructions: lines[r + 1..].join("\n").trim().to_string(),
        })
    }

    pub fn is_complete(&self) -> bool {
        !self.name.is_empty() && !self.description.is_empty() && !self.instructions.is_empty()
    }

    pub fn hash(&self) -> String {
        let joined = format!(
            "{}\u{1f}{}\u{1f}{}",
            self.name, self.description, self.instructions
        );
        hex(&Sha256::digest(joined.as_bytes()))
    }

    #[allow(dead_code)]
    pub fn field_hashes(&self) -> (String, String, String) {
        (
            hex(&Sha256::digest(self.name.as_bytes())),
            hex(&Sha256::digest(self.description.as_bytes())),
            hex(&Sha256::digest(self.instructions.as_bytes())),
        )
    }
}

/// 정규화: CRLF→LF, 줄 끝 공백 제거, 선두/말미 빈 줄 제거.
pub fn normalize(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let body: Vec<&str> = normalized.lines().map(|l| l.trim_end()).collect();
    let start = body.iter().position(|l| !l.is_empty()).unwrap_or(0);
    let end = body.iter().rposition(|l| !l.is_empty()).map(|i| i + 1).unwrap_or(0);
    body[start..end].join("\n")
}

#[allow(dead_code)]
pub fn hash_file(path: &std::path::Path) -> anyhow::Result<String> {
    let raw = std::fs::read_to_string(path)?;
    Ok(SkillDoc::parse(&raw)?.hash())
}

/// 사용자 편집본이 없으면 내장 기본본을 복사한다. (우선순위: 편집본 > 내장본)
/// 내장본이 갱신되면, 사용자가 손대지 않은 파일(마커 해시와 일치)만 자동으로 따라간다.
pub fn ensure_skill_file(skill_dir: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    std::fs::create_dir_all(skill_dir)?;
    let path = skill_dir.join("srt.txt");
    let marker = skill_dir.join("srt.default.hash");
    let default_hash = SkillDoc::parse(DEFAULT_SKILL)?.hash();
    match std::fs::read_to_string(&path) {
        Err(_) => {
            std::fs::write(&path, DEFAULT_SKILL)?;
            std::fs::write(&marker, &default_hash)?;
        }
        Ok(raw) => {
            let marker_hash = std::fs::read_to_string(&marker)
                .ok()
                .map(|s| s.trim().to_string());
            let current = SkillDoc::parse(&raw).map(|d| d.hash()).unwrap_or_default();
            // 마커와 동일 = 마지막 내장본 그대로(사용자 편집 없음) → 새 내장본으로 교체.
            if marker_hash.as_deref() == Some(current.as_str()) && current != default_hash {
                std::fs::write(&path, DEFAULT_SKILL)?;
                std::fs::write(&marker, &default_hash)?;
            }
        }
    }
    Ok(path)
}

#[derive(Debug, Serialize)]
pub struct SkillInfo {
    pub hash: String,
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub installed_hash: Option<String>,
    pub status: String,
    pub changed: bool,
    pub local_updated_at: Option<String>,
    pub installed_at: Option<String>,
    /// "same" | "local" | "installed" | "unknown"
    pub newer_side: String,
}

#[tauri::command]
pub fn skill_preview(db: State<'_, Db>, paths: State<'_, Paths>) -> Result<SkillInfo, String> {
    let account_id = db.first_account_id().map_err(|e| e.to_string())?;
    let path = ensure_skill_file(&paths.skill_dir).map_err(|e| e.to_string())?;
    let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let doc = SkillDoc::parse(&raw).map_err(|e| e.to_string())?;
    let hash = doc.hash();
    let (installed_hash, status, installed_at_raw) =
        db.get_skill_state_at(account_id).map_err(|e| e.to_string())?;
    let changed = installed_hash.as_deref() != Some(hash.as_str());

    let local_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let local_utc: Option<chrono::DateTime<chrono::Utc>> = local_mtime.map(Into::into);
    let installed_utc: Option<chrono::DateTime<chrono::Utc>> = installed_at_raw
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc));

    let fmt_local = |dt: chrono::DateTime<chrono::Utc>| {
        dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()
    };
    let local_updated_at = local_utc.map(fmt_local);
    let installed_at = installed_utc.map(fmt_local);

    let newer_side = if !changed {
        "same".to_string()
    } else if installed_hash.is_none() {
        "local".to_string()
    } else {
        match (local_utc, installed_utc) {
            (Some(l), Some(i)) if l > i => "local".to_string(),
            (Some(l), Some(i)) if i > l => "installed".to_string(),
            (Some(_), None) => "local".to_string(),
            _ => "unknown".to_string(),
        }
    };

    Ok(SkillInfo {
        hash,
        name: doc.name,
        description: doc.description,
        instructions: doc.instructions,
        installed_hash,
        status,
        changed,
        local_updated_at,
        installed_at,
        newer_side,
    })
}

#[derive(Debug, Serialize)]
pub struct SkillVerify {
    pub found: bool,
    pub items: Vec<String>,
}

/// 컴포저에 `/srt` 를 입력해 스킬 자동완성 존재를 확인한다. (확인 후 페이지 재로딩으로 입력 초기화)
#[tauri::command]
pub async fn verify_skill(chrome: State<'_, ChromeState>) -> Result<SkillVerify, String> {
    let mut guard = chrome.inner.lock().await;
    let (items, found) = {
        let cdp = guard.cdp().await.map_err(|e| e.to_string())?;
        let focused = cdp
            .eval(
                r#"(function(){
                    const el=document.querySelector('div[contenteditable="true"]')||document.querySelector('textarea');
                    if(!el) return false; el.focus(); return true;
                })()"#,
            )
            .await
            .map_err(|e| e.to_string())?;
        if focused.as_bool() != Some(true) {
            return Err("입력창을 찾지 못했습니다 (로그인/페이지 확인)".into());
        }
        cdp.insert_text("/srt").await.map_err(|e| e.to_string())?;
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let raw = cdp
            .eval(
                r#"(function(){
                    const nodes=[...document.querySelectorAll('[role="option"], [role="menuitem"], li')];
                    return JSON.stringify(nodes.map(n=>(n.innerText||'').trim()).filter(Boolean).slice(0,20));
                })()"#,
            )
            .await
            .map_err(|e| e.to_string())?;
        let items: Vec<String> = serde_json::from_str(raw.as_str().unwrap_or("[]")).unwrap_or_default();
        let found = items.iter().any(|i| i.to_lowercase().contains("srt"));
        let _ = cdp.press_escape().await;
        (items, found)
    };
    let _ = guard.navigate("https://gemini.google.com/app").await;
    Ok(SkillVerify { found, items })
}

#[tauri::command]
pub fn mark_skill_installed(db: State<'_, Db>, hash: String) -> Result<(), String> {
    let account_id = db.first_account_id().map_err(|e| e.to_string())?;
    db.set_skill_state(account_id, &hash, "installed")
        .map_err(|e| e.to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "이름\nsrt\n\n설명\n자막 번역 스킬\n\n요청사항\n1. 자막을 만든다.\r\n2. 구드에 올린다.\r\n";

    #[test]
    fn parses_three_fields() {
        let doc = SkillDoc::parse(SAMPLE).unwrap();
        assert_eq!(doc.name, "srt");
        assert_eq!(doc.description, "자막 번역 스킬");
        assert!(doc.instructions.starts_with("1. 자막을 만든다."));
        assert!(doc.is_complete());
    }

    #[test]
    fn crlf_and_lf_hash_equal() {
        let lf = SAMPLE.replace("\r\n", "\n");
        assert_eq!(SkillDoc::parse(SAMPLE).unwrap().hash(), SkillDoc::parse(&lf).unwrap().hash());
    }

    #[test]
    fn trailing_spaces_ignored() {
        let a = SkillDoc::parse(SAMPLE).unwrap();
        let b = SkillDoc::parse(&SAMPLE.replace("만든다.", "만든다.   ")).unwrap();
        assert_eq!(a.hash(), b.hash());
    }

    #[test]
    fn change_detected() {
        let a = SkillDoc::parse(SAMPLE).unwrap();
        let b = SkillDoc::parse(&SAMPLE.replace("구드에 올린다", "드라이브에 올린다")).unwrap();
        assert_ne!(a.hash(), b.hash());
        assert_ne!(a.field_hashes().2, b.field_hashes().2);
    }

    #[test]
    fn embedded_default_is_complete() {
        let doc = SkillDoc::parse(DEFAULT_SKILL).unwrap();
        assert_eq!(doc.name, "srt");
        assert!(doc.is_complete(), "내장 스킬 3필드 파싱 실패");
    }

    #[test]
    fn stale_default_is_upgraded_but_user_edit_is_kept() {
        let dir = std::env::temp_dir().join(format!("nyangsub_skill_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("srt.txt");
        let marker = dir.join("srt.default.hash");

        // ① 예전 내장본 그대로(마커 일치) → 새 내장본으로 교체
        let stale = SAMPLE;
        std::fs::write(&path, stale).unwrap();
        std::fs::write(&marker, SkillDoc::parse(stale).unwrap().hash()).unwrap();
        ensure_skill_file(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_SKILL);

        // ② 사용자가 편집(마커 불일치) → 보존
        let edited = SAMPLE.replace("구드에 올린다", "드라이브에 올린다");
        std::fs::write(&path, &edited).unwrap();
        ensure_skill_file(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);

        std::fs::remove_dir_all(&dir).ok();
    }
}
