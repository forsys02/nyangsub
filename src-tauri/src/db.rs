use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

const MIGRATION: &str = include_str!("../../migrations/0001_init.sql");

pub struct Db {
    conn: Mutex<Connection>,
}

#[derive(Debug, Serialize)]
pub struct JobRow {
    pub id: i64,
    pub path: String,
    pub file_name: String,
    pub state: String,
    pub duration: Option<f64>,
    pub existing_srt: Option<String>,
    pub account: Option<String>,
    pub progress: String,
    pub message: Option<String>,
    pub chat_url: Option<String>,
}

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.execute_batch(MIGRATION)?;
        // 기존 DB 대비 소규모 마이그레이션 (컬럼 추가)
        let has_chat: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('jobs') WHERE name='chat_url'",
            [],
            |r| r.get(0),
        )?;
        if has_chat == 0 {
            conn.execute("ALTER TABLE jobs ADD COLUMN chat_url TEXT", [])?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// 경로 멱등 등록. 이미 있으면 None, 새로 등록했으면 작업 id 를 돌려준다.
    /// (상태는 건드리지 않는다)
    pub fn insert_ingested(
        &self,
        path: &str,
        size: u64,
        mtime: Option<&str>,
        duration: Option<f64>,
        existing_srt: Option<&str>,
    ) -> anyhow::Result<Option<i64>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        let changed = conn.execute(
            "INSERT INTO jobs(path, size, mtime, added_at, state, duration, existing_srt, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, 'ingested', ?5, ?6, ?4, ?4)
             ON CONFLICT(path) DO NOTHING",
            params![path, size as i64, mtime, now, duration, existing_srt],
        )?;
        Ok((changed > 0).then(|| conn.last_insert_rowid()))
    }

    /// 수집 직후 백그라운드에서 채우는 세부 정보(길이·원본 옆 기존 자막).
    /// 상태·이름 등 다른 컬럼은 절대 건드리지 않는다.
    pub fn update_job_details(
        &self,
        job_id: i64,
        duration: Option<f64>,
        existing_srt: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE jobs SET duration=COALESCE(?2, duration), existing_srt=COALESCE(?3, existing_srt), updated_at=?4 WHERE id=?1",
            params![job_id, duration, existing_srt, chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// 유튜브 링크 작업 멱등 등록 (MP3 추출 없이 즉시 extracted 상태로 등록).
    pub fn insert_youtube_job(
        &self,
        url: &str,
        alias_stem: &str,
        title: &str,
    ) -> anyhow::Result<bool> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        let changed = conn.execute(
            "INSERT INTO jobs(path, size, added_at, state, alias_stem, message, created_at, updated_at)
             VALUES(?1, 0, ?2, 'extracted', ?3, ?4, ?2, ?2)
             ON CONFLICT(path) DO NOTHING",
            params![url, now, alias_stem, title],
        )?;
        Ok(changed > 0)
    }

    pub fn jobs_to_prepare(&self) -> anyhow::Result<Vec<PrepareJob>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt = conn.prepare(
            "SELECT id, path, duration FROM jobs WHERE state IN ('ingested', 'retry_wait') ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(PrepareJob {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    duration: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// 특정 작업 1건을 준비 대상으로 읽는다 (state 무관).
    pub fn job_for_prepare(&self, job_id: i64) -> anyhow::Result<Option<PrepareJob>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let row = conn
            .query_row(
                "SELECT id, path, duration FROM jobs WHERE id = ?1",
                [job_id],
                |r| {
                    Ok(PrepareJob {
                        id: r.get(0)?,
                        path: r.get(1)?,
                        duration: r.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn get_setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt = conn.prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = stmt.query([key])?;
        Ok(rows.next()?.map(|r| r.get::<_, String>(0)).transpose()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn mark_planned(&self, job_id: i64, parts: i64) -> anyhow::Result<()> {
        self.transition(job_id, "planned", parts, None, None, None)
    }

    pub fn mark_extracted(&self, job_id: i64, alias_stem: &str, mp3_paths: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE jobs SET state='extracted', alias_stem=?2, mp3_path=?3, reason=NULL, updated_at=?4 WHERE id=?1",
            params![job_id, alias_stem, mp3_paths, chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn mark_blocked(&self, job_id: i64, reason: &str) -> anyhow::Result<()> {
        self.transition(job_id, "policy_blocked", 0, Some(reason), None, None)
    }

    pub fn mark_retry(&self, job_id: i64, reason: &str) -> anyhow::Result<()> {
        self.transition(job_id, "retry_wait", 0, Some(reason), None, None)
    }

    pub fn replace_parts(&self, job_id: i64, parts: &[(i64, f64, f64)]) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute("DELETE FROM job_parts WHERE job_id = ?1", [job_id])?;
        for (no, start, end) in parts {
            conn.execute(
                "INSERT INTO job_parts(job_id, part_no, start_sec, end_sec) VALUES(?1, ?2, ?3, ?4)",
                params![job_id, no, start, end],
            )?;
        }
        Ok(())
    }

    pub fn mark_part_extracted(&self, job_id: i64, part_no: i64, mp3_path: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE job_parts SET mp3_path = ?3, state = 'extracted' WHERE job_id = ?1 AND part_no = ?2",
            params![job_id, part_no, mp3_path],
        )?;
        Ok(())
    }

    pub fn set_state(&self, job_id: i64, state: &str, reason: &str) -> anyhow::Result<()> {
        self.transition(job_id, state, 0, Some(reason), None, None)
    }

    /// WAL 을 본 DB 파일로 반영(체크포인트)한다. 앱 종료 직전에 호출해
    /// 재시작 시 큐가 유실되지 않도록 커밋 내용을 굳힌다.
    pub fn checkpoint(&self) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    pub fn ensure_default_account(&self, profile_dir: &str) -> anyhow::Result<i64> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let existing: Option<i64> = conn
            .query_row("SELECT id FROM accounts ORDER BY id LIMIT 1", [], |r| r.get(0))
            .optional()?;
        if let Some(id) = existing {
            return Ok(id);
        }
        conn.execute(
            "INSERT INTO accounts(name, profile_dir, enabled) VALUES('기본 계정', ?1, 1)",
            [profile_dir],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn get_job(&self, job_id: i64) -> anyhow::Result<JobDetail> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let job = conn.query_row(
            "SELECT id, path, mp3_path, state, account_id FROM jobs WHERE id = ?1",
            [job_id],
            |r| {
                Ok(JobDetail {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    mp3_path: r.get(2)?,
                    state: r.get(3)?,
                    account_id: r.get(4)?,
                })
            },
        )?;
        Ok(job)
    }

    pub fn mark_dispatching(&self, job_id: i64, account_id: i64) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE jobs SET state='dispatching', account_id=?2, attempts=attempts+1, reason=NULL, updated_at=?3 WHERE id=?1",
            params![job_id, account_id, now],
        )?;
        conn.execute(
            "INSERT INTO events(job_id, at, state, message) VALUES(?1, ?2, 'dispatching', ?3)",
            params![job_id, now, format!("계정 {account_id} 전송 시작")],
        )?;
        Ok(())
    }

    pub fn mark_sent(&self, job_id: i64) -> anyhow::Result<()> {
        self.transition(job_id, "sent", 0, None, None, None)
    }

    pub fn first_account_id(&self) -> anyhow::Result<i64> {        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let id = conn.query_row("SELECT id FROM accounts ORDER BY id LIMIT 1", [], |r| r.get(0))?;
        Ok(id)
    }

    pub fn save_model_scan(&self, account_id: i64, raw_json: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "INSERT INTO model_scans(account_id, scanned_at, raw_json) VALUES(?1, ?2, ?3)",
            params![account_id, chrono::Utc::now().to_rfc3339(), raw_json],
        )?;
        Ok(())
    }

    pub fn get_model_pref(&self, account_id: i64) -> anyhow::Result<(String, Option<String>)> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT strategy, prefer_label FROM model_prefs WHERE account_id = ?1",
                [account_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.unwrap_or_else(|| ("auto_second".into(), None)))
    }

    pub fn set_model_pref(
        &self,
        account_id: i64,
        strategy: &str,
        prefer: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "INSERT INTO model_prefs(account_id, strategy, prefer_label, updated_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(account_id) DO UPDATE SET
               strategy = excluded.strategy,
               prefer_label = excluded.prefer_label,
               updated_at = excluded.updated_at",
            params![account_id, strategy, prefer, chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn accounts(&self) -> anyhow::Result<Vec<AccountRow>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt = conn.prepare(
            "SELECT id, name, enabled, plan, quota_until, reset_text, block_kind
             FROM accounts ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AccountRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    enabled: r.get::<_, i64>(2)? != 0,
                    plan: r.get(3)?,
                    quota_until: r.get(4)?,
                    reset_text: r.get(5)?,
                    block_kind: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mark_account_block(
        &self,
        account_id: i64,
        kind: &str,
        until: Option<&str>,
        reset_text: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE accounts SET block_kind=?2, quota_until=?3, reset_text=?4, last_checked_at=?5 WHERE id=?1",
            params![account_id, kind, until, reset_text, chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn clear_account_block(&self, account_id: i64) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE accounts SET block_kind=NULL, quota_until=NULL, reset_text=NULL, last_checked_at=?2 WHERE id=?1",
            params![account_id, chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn add_refusal(
        &self,
        path: &str,
        kind: &str,
        snippet: &str,
        account_id: i64,
        model: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "INSERT INTO refusals(path, kind, snippet, at, account_id, model) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![path, kind, snippet, chrono::Utc::now().to_rfc3339(), account_id, model],
        )?;
        Ok(())
    }

    pub fn jobs_by_state(&self, state: &str) -> anyhow::Result<Vec<HarvestJob>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt = conn.prepare(
            "SELECT id, path, alias_stem, mp3_path, chat_url, message FROM jobs
             WHERE state = ?1 AND alias_stem IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt
            .query_map([state], |r| {
                Ok(HarvestJob {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    alias_stem: r.get(2)?,
                    mp3_path: r.get(3)?,
                    chat_url: r.get(4)?,
                    message: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn set_chat_url(&self, job_id: i64, url: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute("UPDATE jobs SET chat_url = ?2 WHERE id = ?1", params![job_id, url])?;
        Ok(())
    }

    /// 작업의 대화 URL (없으면 None).
    pub fn chat_url_of(&self, job_id: i64) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let url: Option<String> = conn
            .query_row("SELECT chat_url FROM jobs WHERE id = ?1", [job_id], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(url)
    }

    pub fn has_jobs_in_state(&self, state: &str) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM jobs WHERE state = ?1", [state], |r| r.get(0))
            .unwrap_or(0);
        n > 0
    }

    pub fn mark_harvested(&self, job_id: i64, srt_path: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE jobs SET state='harvested', srt_path=?2, mp3_path=NULL, reason=NULL, updated_at=?3 WHERE id=?1",
            params![job_id, srt_path, now],
        )?;
        conn.execute(
            "INSERT INTO events(job_id, at, state, message) VALUES(?1, ?2, 'harvested', ?3)",
            params![job_id, now, format!("자막 배치: {srt_path}")],
        )?;
        Ok(())
    }

    /// 음성/대사가 없어 자막이 나오지 않은 작업을 빈 SRT 로 완료 처리한다.
    /// (작업을 했다는 사실은 남기고, 큐에서는 완료로 빠지게)
    pub fn mark_harvested_empty(&self, job_id: i64, srt_path: &str, note: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE jobs SET state='harvested', srt_path=?2, mp3_path=NULL, reason=?3, updated_at=?4 WHERE id=?1",
            params![job_id, srt_path, note, now],
        )?;
        conn.execute(
            "INSERT INTO events(job_id, at, state, message) VALUES(?1, ?2, 'harvested', ?3)",
            params![job_id, now, format!("빈 자막 완료: {srt_path} ({note})")],
        )?;
        Ok(())
    }

    pub fn mark_part_srt(&self, job_id: i64, part_no: i64, srt_path: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE job_parts SET srt_path = ?3, state = 'harvested' WHERE job_id = ?1 AND part_no = ?2",
            params![job_id, part_no, srt_path],
        )?;
        Ok(())
    }

    pub fn part_mp3_paths(&self, job_id: i64) -> anyhow::Result<Vec<String>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt =
            conn.prepare("SELECT mp3_path FROM job_parts WHERE job_id = ?1 AND mp3_path IS NOT NULL")?;
        let rows = stmt
            .query_map([job_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// 가명 stem 으로 원본 파일 경로 조회.
    pub fn job_source_by_alias(&self, alias: &str) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let path = conn
            .query_row(
                "SELECT path FROM jobs WHERE alias_stem = ?1 ORDER BY id DESC LIMIT 1",
                [alias],
                |r| r.get(0),
            )
            .optional()?;
        Ok(path)
    }

    pub fn get_skill_state(&self, account_id: i64) -> anyhow::Result<(Option<String>, String)> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let row: Option<(Option<String>, String)> = conn
            .query_row(
                "SELECT installed_hash, status FROM skill_state WHERE account_id = ?1",
                [account_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.unwrap_or((None, "unknown".into())))
    }

    /// 설치 해시 + 상태 + 마지막 갱신 시각 (스킬 로컬↔구글 최신 판정용).
    pub fn get_skill_state_at(
        &self,
        account_id: i64,
    ) -> anyhow::Result<(Option<String>, String, Option<String>)> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let row: Option<(Option<String>, String, Option<String>)> = conn
            .query_row(
                "SELECT installed_hash, status, last_updated_at FROM skill_state WHERE account_id = ?1",
                [account_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row.unwrap_or((None, "unknown".into(), None)))
    }

    pub fn set_skill_state(&self, account_id: i64, hash: &str, status: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO skill_state(account_id, installed_hash, status, last_checked_at, last_updated_at)
             VALUES(?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(account_id) DO UPDATE SET
               installed_hash = excluded.installed_hash,
               status = excluded.status,
               last_checked_at = excluded.last_checked_at,
               last_updated_at = excluded.last_updated_at",
            params![account_id, hash, status, now],
        )?;
        Ok(())
    }

    pub fn all_jobs_lite(&self) -> anyhow::Result<Vec<JobLite>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt =
            conn.prepare("SELECT id, state, mp3_path, updated_at, chat_url FROM jobs ORDER BY id")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(JobLite {
                    id: r.get(0)?,
                    state: r.get(1)?,
                    mp3_path: r.get(2)?,
                    updated_at: r.get(3)?,
                    chat_url: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn parts_for_job(&self, job_id: i64) -> anyhow::Result<Vec<(i64, f64, f64)>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt =
            conn.prepare("SELECT part_no, start_sec, end_sec FROM job_parts WHERE job_id = ?1 ORDER BY part_no")?;
        let rows = stmt
            .query_map([job_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// 활성 상태 작업이 참조하는 MP3 경로 목록 (path, state).
    pub fn referenced_mp3(&self) -> anyhow::Result<Vec<(String, String)>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut out = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT mp3_path, state FROM jobs
             WHERE mp3_path IS NOT NULL AND state NOT IN ('harvested', 'canceled', 'skipped')",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let paths: String = r.get(0)?;
            let state: String = r.get(1)?;
            for p in paths.split('|').filter(|p| !p.is_empty()) {
                out.push((p.to_string(), state.clone()));
            }
        }
        let mut stmt2 = conn.prepare(
            "SELECT p.mp3_path, j.state FROM job_parts p
             JOIN jobs j ON j.id = p.job_id
             WHERE p.mp3_path IS NOT NULL AND j.state NOT IN ('harvested', 'canceled', 'skipped')",
        )?;
        let mut rows2 = stmt2.query([])?;
        while let Some(r) = rows2.next()? {
            out.push((r.get(0)?, r.get(1)?));
        }
        Ok(out)
    }

    fn transition(
        &self,
        job_id: i64,
        state: &str,
        parts: i64,
        reason: Option<&str>,
        alias_stem: Option<&str>,
        mp3_path: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE jobs SET state=?2, reason=?3,
                parts = CASE WHEN ?4 > 0 THEN ?4 ELSE parts END,
                alias_stem = COALESCE(?5, alias_stem),
                mp3_path = COALESCE(?6, mp3_path),
                updated_at=?7
             WHERE id=?1",
            params![job_id, state, reason, parts, alias_stem, mp3_path, now],
        )?;
        conn.execute(
            "INSERT INTO events(job_id, at, state, message) VALUES(?1, ?2, ?3, ?4)",
            params![job_id, now, state, reason],
        )?;
        Ok(())
    }
}

#[derive(Debug)]
pub struct PrepareJob {
    pub id: i64,
    pub path: String,
    pub duration: Option<f64>,
}

#[derive(Debug)]
pub struct JobLite {
    pub id: i64,
    pub state: String,
    pub mp3_path: Option<String>,
    pub updated_at: String,
    pub chat_url: Option<String>,
}

#[derive(Debug)]
pub struct JobDetail {
    pub id: i64,
    pub path: String,
    pub mp3_path: Option<String>,
    pub state: String,
    pub account_id: Option<i64>,
}

#[derive(Debug)]
pub struct HarvestJob {
    pub id: i64,
    pub path: String,
    pub alias_stem: String,
    pub mp3_path: Option<String>,
    pub chat_url: Option<String>,
    /// 작업 제목 (유튜브는 영상 제목). 제목 기반 SRT 매칭 폴백에 쓴다.
    pub message: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AccountRow {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub plan: Option<String>,
    pub quota_until: Option<String>,
    pub reset_text: Option<String>,
    pub block_kind: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct EventRow {
    pub id: i64,
    pub job_id: Option<i64>,
    pub at: String,
    pub state: Option<String>,
    pub message: Option<String>,
}

#[tauri::command]
pub fn list_events(db: tauri::State<'_, Db>) -> Result<Vec<EventRow>, String> {
    let conn = db.conn.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, job_id, at, state, message FROM events ORDER BY id DESC LIMIT 300")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(EventRow {
                id: r.get(0)?,
                job_id: r.get(1)?,
                at: r.get(2)?,
                state: r.get(3)?,
                message: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

#[tauri::command]
pub fn clear_completed_jobs(db: tauri::State<'_, Db>) -> Result<usize, String> {
    let mut conn = db.conn.lock().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE events SET job_id = NULL
         WHERE job_id IN (SELECT id FROM jobs WHERE state IN ('harvested', 'canceled', 'skipped'))",
        [],
    )
    .map_err(|e| e.to_string())?;
    let deleted = tx
        .execute(
            "DELETE FROM jobs WHERE state IN ('harvested', 'canceled', 'skipped')",
            [],
        )
        .map_err(|e| e.to_string())?;
    if deleted > 0 {
        let now = chrono::Utc::now().to_rfc3339();
        let _ = tx.execute(
            "INSERT INTO events(job_id, at, state, message) VALUES(NULL, ?1, 'cleanup', ?2)",
            params![now, format!("완료큐 정리: {deleted}건 제거")],
        );
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(deleted)
}

#[tauri::command]
pub fn delete_job(job_id: i64, db: tauri::State<'_, Db>) -> Result<bool, String> {
    let mut conn = db.conn.lock().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("UPDATE events SET job_id = NULL WHERE job_id = ?1", [job_id])
        .map_err(|e| e.to_string())?;
    let deleted = tx
        .execute("DELETE FROM jobs WHERE id = ?1", [job_id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(deleted > 0)
}

/// 활동 로그(events) 초기화. 삭제한 건수를 돌려준다.
#[tauri::command]
pub fn clear_events(db: tauri::State<'_, Db>) -> Result<usize, String> {
    let conn = db.conn.lock().map_err(|e| e.to_string())?;
    let deleted = conn
        .execute("DELETE FROM events", [])
        .map_err(|e| e.to_string())?;
    Ok(deleted)
}

/// 자막 만들기 시작: 대기 중인 작업을 즉시 '작업중(planned)'으로 올린다.
#[tauri::command]
pub fn mark_running(job_ids: Vec<i64>, db: tauri::State<'_, Db>) -> Result<usize, String> {
    let conn = db.conn.lock().map_err(|e| e.to_string())?;
    let now = chrono::Utc::now().to_rfc3339();
    let mut n = 0;
    for id in job_ids {
        n += conn
            .execute(
                "UPDATE jobs SET state='planned', reason='작업 시작', updated_at=?2 WHERE id=?1 AND state IN ('ingested','retry_wait')",
                params![id, now],
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(n)
}

#[tauri::command]
pub fn list_jobs(db: tauri::State<'_, Db>) -> Result<Vec<JobRow>, String> {
    let conn = db.conn.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT j.id, j.path, j.state, j.duration, COALESCE(j.srt_path, j.existing_srt), a.name, j.parts, COALESCE(j.message, j.reason), j.chat_url
             FROM jobs j LEFT JOIN accounts a ON a.id = j.account_id
             ORDER BY j.id DESC LIMIT 500",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let path: String = r.get(1)?;
            let parts: Option<i64> = r.get(6)?;
            let msg: Option<String> = r.get(7)?;
            let file_name = if crate::youtube::is_youtube_job_path(&path) {
                msg.as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|t| format!("[YouTube] {t}"))
                    .unwrap_or_else(|| path.clone())
            } else {
                Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone())
            };
            Ok(JobRow {
                id: r.get(0)?,
                file_name,
                path,
                state: r.get(2)?,
                duration: r.get(3)?,
                existing_srt: r.get(4)?,
                account: r.get(5)?,
                progress: parts.map(|p| format!("{p} part")).unwrap_or_default(),
                message: msg,
                chat_url: r.get(8)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}
