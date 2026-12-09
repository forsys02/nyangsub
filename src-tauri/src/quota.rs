//! 한도·계정 상태 분류. 사후 감지가 최종 판정이고, 사용량 페이지는 참고용이다.

use serde::Serialize;
use tauri::State;

use crate::db::{AccountRow, Db};

#[derive(Debug, PartialEq, Eq)]
pub enum FailureKind {
    Quota,
    AccountBlocked,
    RefusedExplicit,
    RefusedSilent,
    Transient,
}

#[derive(Debug, Serialize)]
pub struct AccountsStatus {
    pub accounts: Vec<AccountRow>,
    pub strategy: String,
    pub prefer: Option<String>,
}

#[tauri::command]
pub fn accounts_status(db: State<'_, Db>) -> Result<AccountsStatus, String> {
    let account_id = db.first_account_id().map_err(|e| e.to_string())?;
    let accounts = db.accounts().map_err(|e| e.to_string())?;
    let (strategy, prefer) = db.get_model_pref(account_id).map_err(|e| e.to_string())?;
    Ok(AccountsStatus {
        accounts,
        strategy,
        prefer,
    })
}

#[tauri::command]
pub fn set_model_pref(
    db: State<'_, Db>,
    strategy: String,
    prefer: Option<String>,
) -> Result<(), String> {
    let account_id = db.first_account_id().map_err(|e| e.to_string())?;
    db.set_model_pref(account_id, &strategy, prefer.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_account_block(db: State<'_, Db>, account_id: i64) -> Result<(), String> {
    db.clear_account_block(account_id).map_err(|e| e.to_string())
}

pub fn classify(text: &str) -> FailureKind {
    let t = text.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| t.contains(k));

    if has(&["한도", "quota", "limit reached", "사용량", "too many requests"]) {
        return FailureKind::Quota;
    }
    if has(&["활동이 꺼", "activity", "차단되었", "suspended", "unusual traffic"]) {
        return FailureKind::AccountBlocked;
    }
    if has(&[
        "정책",
        "안전",
        "거부",
        "can't help",
        "cannot help",
        "refus",
        "policy",
        "guidelines",
    ]) {
        return FailureKind::RefusedExplicit;
    }
    if has(&["오류가 발생", "try again", "error", "잠시 후", "overloaded"]) {
        return FailureKind::Transient;
    }
    FailureKind::RefusedSilent
}

/// 실패 본문을 분류해 작업/계정 상태에 반영하고 전이된 상태 이름을 돌려준다.
pub fn apply(db: &Db, job_id: i64, account_id: i64, text: &str) -> &'static str {
    let snippet: String = text.chars().take(600).collect();
    match classify(text) {
        FailureKind::Quota => {
            let _ = db.mark_account_block(account_id, "quota", None, None);
            let _ = db.set_state(job_id, "held_quota", "사용 한도 초과 — 계정 보류");
            "held_quota"
        }
        FailureKind::AccountBlocked => {
            let _ = db.mark_account_block(account_id, "blocked", None, None);
            let _ = db.set_state(job_id, "held_account", "계정 사용 불가");
            "held_account"
        }
        FailureKind::RefusedExplicit => {
            if let Ok(job) = db.get_job(job_id) {
                let _ = db.add_refusal(&job.path, "explicit", &snippet, account_id, None);
            }
            let _ = db.set_state(job_id, "policy_blocked", "정책 거부");
            "policy_blocked"
        }
        FailureKind::Transient => {
            let _ = db.set_state(job_id, "retry_wait", "일시 오류");
            "retry_wait"
        }
        FailureKind::RefusedSilent => {
            if let Ok(job) = db.get_job(job_id) {
                let _ = db.add_refusal(&job.path, "silent", &snippet, account_id, None);
            }
            let _ = db.set_state(job_id, "retry_wait", "무응답 실패");
            "retry_wait"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_quota() {
        assert_eq!(classify("사용 한도에 도달했습니다"), FailureKind::Quota);
        assert_eq!(classify("Quota exceeded, try later"), FailureKind::Quota);
    }

    #[test]
    fn classifies_block_and_refusal() {
        assert_eq!(classify("계정 활동이 꺼졌습니다"), FailureKind::AccountBlocked);
        assert_eq!(classify("안전 정책에 따라 거부합니다"), FailureKind::RefusedExplicit);
    }

    #[test]
    fn classifies_transient_and_silent() {
        assert_eq!(classify("오류가 발생했습니다. 잠시 후 다시 시도"), FailureKind::Transient);
        assert_eq!(classify("..."), FailureKind::RefusedSilent);
    }
}
