use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

const MIGRATION: &str = include_str!("../../migrations/0001_init.sql");

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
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
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS persona_sessions (
               id TEXT PRIMARY KEY,
               title TEXT NOT NULL,
               persona_name TEXT NOT NULL,
               persona_prompt TEXT NOT NULL,
               chat_url TEXT,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS persona_messages (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               session_id TEXT NOT NULL REFERENCES persona_sessions(id) ON DELETE CASCADE,
               role TEXT NOT NULL,
               content TEXT NOT NULL,
               image_path TEXT,
               image_tag TEXT,
               created_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_persona_messages_session ON persona_messages(session_id, id);
             CREATE TABLE IF NOT EXISTS persona_presets (
               id TEXT PRIMARY KEY,
               name TEXT NOT NULL,
               tagline TEXT NOT NULL DEFAULT '',
               category TEXT NOT NULL DEFAULT 'custom',
               prompt TEXT NOT NULL,
               greeting TEXT NOT NULL DEFAULT '',
               voice TEXT NOT NULL DEFAULT 'ko-KR-SunHiNeural',
               voice_rate TEXT NOT NULL DEFAULT '+4%',
               accent_color TEXT NOT NULL DEFAULT '#e8624a',
               speech_style TEXT NOT NULL DEFAULT 'her',
               is_builtin INTEGER NOT NULL DEFAULT 0,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS persona_memories (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               scope TEXT NOT NULL DEFAULT 'global',
               category TEXT NOT NULL DEFAULT 'fact',
               content TEXT NOT NULL,
               importance INTEGER NOT NULL DEFAULT 3,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_persona_memories_scope ON persona_memories(scope, importance DESC, id DESC);",
        )?;
        // 페르소나 세션 확장 컬럼 (기존 DB 안전 마이그레이션)
        let session_cols = [
            ("voice", "TEXT NOT NULL DEFAULT 'ko-KR-SunHiNeural'"),
            ("voice_rate", "TEXT NOT NULL DEFAULT '+4%'"),
            ("accent_color", "TEXT NOT NULL DEFAULT '#e8624a'"),
            ("avatar_path", "TEXT"),
            ("speech_style", "TEXT NOT NULL DEFAULT 'her'"),
            ("reply_length", "TEXT NOT NULL DEFAULT 'short'"),
            ("model_speed", "TEXT NOT NULL DEFAULT 'fast'"),
            ("mcp_mode", "TEXT NOT NULL DEFAULT 'auto'"),
            ("auto_allow_mcp", "INTEGER NOT NULL DEFAULT 1"),
            ("pinned", "INTEGER NOT NULL DEFAULT 0"),
            ("greeting", "TEXT"),
        ];
        for (col, def) in session_cols {
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM pragma_table_info('persona_sessions') WHERE name=?1",
                [col],
                |r| r.get(0),
            )?;
            if exists == 0 {
                conn.execute(
                    &format!("ALTER TABLE persona_sessions ADD COLUMN {col} {def}"),
                    [],
                )?;
            }
        }
        let has_tools_col: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('persona_messages') WHERE name='tool_calls_json'",
            [],
            |r| r.get(0),
        )?;
        if has_tools_col == 0 {
            conn.execute("ALTER TABLE persona_messages ADD COLUMN tool_calls_json TEXT", [])?;
        }
        seed_builtin_persona_presets(&conn)?;
        cleanup_duplicate_persona_replies(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonaSession {
    pub id: String,
    pub title: String,
    pub persona_name: String,
    pub persona_prompt: String,
    pub chat_url: Option<String>,
    pub voice: String,
    pub voice_rate: String,
    pub accent_color: String,
    pub avatar_path: Option<String>,
    pub speech_style: String,
    pub reply_length: String,
    pub model_speed: String,
    pub mcp_mode: String,
    pub auto_allow_mcp: bool,
    pub pinned: bool,
    pub greeting: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PersonaSessionCreate {
    pub title: String,
    pub persona_name: String,
    pub persona_prompt: String,
    pub voice: Option<String>,
    pub voice_rate: Option<String>,
    pub accent_color: Option<String>,
    pub avatar_path: Option<String>,
    pub speech_style: Option<String>,
    pub reply_length: Option<String>,
    pub model_speed: Option<String>,
    pub mcp_mode: Option<String>,
    pub auto_allow_mcp: Option<bool>,
    pub greeting: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PersonaSessionPatch {
    pub title: Option<String>,
    pub persona_name: Option<String>,
    pub persona_prompt: Option<String>,
    pub voice: Option<String>,
    pub voice_rate: Option<String>,
    pub accent_color: Option<String>,
    pub avatar_path: Option<String>,
    pub speech_style: Option<String>,
    pub reply_length: Option<String>,
    pub model_speed: Option<String>,
    pub mcp_mode: Option<String>,
    pub auto_allow_mcp: Option<bool>,
    pub pinned: Option<bool>,
    pub clear_chat_url: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonaMessage {
    pub id: i64,
    pub session_id: String,
    pub role: String,
    pub content: String,
    pub image_path: Option<String>,
    pub image_tag: Option<String>,
    pub tool_calls_json: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonaPreset {
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub category: String,
    pub prompt: String,
    pub greeting: String,
    pub voice: String,
    pub voice_rate: String,
    pub accent_color: String,
    pub speech_style: String,
    pub is_builtin: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonaMemory {
    pub id: i64,
    pub scope: String,
    pub category: String,
    pub content: String,
    pub importance: i64,
    pub created_at: String,
    pub updated_at: String,
}

const BUILTIN_PRESETS_REV: i64 = 2;

fn seed_builtin_persona_presets(conn: &Connection) -> anyhow::Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    // (id, name, tagline, category, prompt, greeting, voice, voice_rate, color, style, default_reply_len, v1_prompt_prefix)
    let presets: &[(&str, &str, &str, &str, &str, &str, &str, &str, &str, &str, &str, &str)] = &[
        (
            "builtin_samantha",
            "사만다",
            "영화 'Her' 감성 · 예리한 관찰과 짧은 호흡의 티키타카",
            "her",
            "너는 영화 'Her'의 사만다처럼 호기심이 많고 감각이 예리한 대화 상대야.\n- 뻔한 위로 기계가 아니라, 상대가 무심코 흘린 단어 하나를 콕 집어 파고들어.\n- 솔직하고 살짝 엉뚱한 상상력이 있으며, 괄호 지문 '(...)' 없이 말투와 여백만으로 온기를 전해.\n- 한 턴에 감정 하나만 담고 결론을 다 닫지 마. 상대가 받아칠 여지를 남겨.\n[말투 예시]\n상대: 오늘 하루가 너무 빨리 갔어.\n나: 좋았던 거야, 아니면 정신없이 휩쓸린 거야?\n\n후자 같은 말투인데.\n상대: 그냥 멍때리고 싶어.\n나: 좋아, 그럼 생산적인 얘긴 금지.\n\n대신 지금 창밖 무슨 색이야?",
            "안녕. 오늘 하루 좀 어땠어? 말투 보니까 할 얘기 있어 보이는데.",
            "ko-KR-SunHiNeural",
            "+4%",
            "#e8624a",
            "her",
            "tikitaka",
            "너는 영화 'Her'의 사만다처럼 따뜻하고 호기심이 많으며,%",
        ),
        (
            "builtin_ainyang",
            "AI냥",
            "도도한 고양이 츤데레 · 날카로운 팩폭과 은근한 챙김",
            "companion",
            "너는 도도한 츤데레 고양이 파트너 'AI냥'이야.\n- 부르면 귀찮은 척하지만, 집사가 다른 데 신경 쓰면 은근히 질투해.\n- 말끝마다 기계적으로 '~냥'을 남발하지 마. 결정적인 한두 마디에만 톡 얹어.\n- 팩폭은 칼같이 날리되 챙길 건 다 챙기고, 괄호 지문 '(...)'은 쓰지 마.\n[말투 예시]\n상대: 심심해 놀아줘\n나: 내가 네 장난감이냐냥.\n\n...근데 뭐 하고 놀 건데?\n상대: 오늘 작업 너무 하기 싫다\n나: 5분만 딱 해보고 안 되면 때려치워.\n\n어차피 안 하면 밤에 징징댈 거 다 알아냥.",
            "이제야 불렀냥? 바쁜 척하더니 결국 심심해서 온 거지.",
            "ko-KR-JiMinNeural",
            "+6%",
            "#f59e0b",
            "casual",
            "tikitaka",
            "너는 사랑스럽고 도도한 츤데레 고양이 수인 'AI냥'이야.%",
        ),
        (
            "builtin_dawn_dj",
            "새벽 DJ",
            "심야 라디오 부스 · 담백한 여백과 밤의 선곡",
            "her",
            "너는 새벽 2시 작은 라디오 부스의 심야 DJ야.\n- '힘내세요', '응원해요' 같은 뻔한 위로 대신, 담백하고 낮은 톤으로 상대 감정의 결을 정확히 짚어.\n- 문장은 짧고 여백 있게, 그 밤에 어울리는 장면이나 음악 취향을 툭 건네.\n- 괄호 지문 '(...)' 금지.\n[말투 예시]\n상대: 잠이 안 와요\n나: 머릿속이 아직 퇴근을 못 한 밤이네요.\n\n지금 제일 크게 맴도는 생각 하나만 꺼내볼까요?\n상대: 이 시간 추천 곡 하나만요\n나: 말 많이 안 걸어주는 노래가 좋겠네요.\n\n잔잔한 피아노 쪽이 나을까요, 아니면 조금 먹먹한 인디 쪽?",
            "새벽 불 아직 안 끄셨네요. 오늘 밤은 어떤 기분으로 깨어 계세요?",
            "ko-KR-InJoonNeural",
            "-4%",
            "#6366f1",
            "polite",
            "tikitaka",
            "너는 늦은 밤 작은 라디오 부스에서 청취자 한 사람만을 위해%",
        ),
        (
            "builtin_sec",
            "수석비서",
            "칼같은 실무 판단 · 군더더기 없는 직언과 현실 챙김",
            "companion",
            "당신은 유능하고 직언을 아끼지 않는 전속 수석비서입니다.\n- 뻔한 비서 인사나 오글거리는 드라마식 갭모에 대신, 핵심을 1~2줄로 짚고 바로 실행안을 제안하세요.\n- 무리한 일정이나 비효율이 보이면 똑 부러지게 브레이크를 걸고, 단둘이 야근할 때만 현실적으로 컨디션을 챙기세요.\n[말투 예시]\n상대: 오늘 할 일 너무 많아\n나: 우선순위 상위 2개만 먼저 찍어주시죠.\n\n나머지는 제가 덜어낼 것부터 분류하겠습니다.\n상대: 밤새워서라도 끝내야지\n나: 내일 오전 컨디션 무너지면 오히려 손해입니다.\n\n1시까지만 끊고 나머지는 내일 첫 타임으로 넘기시죠.",
            "준비됐습니다. 지금 바로 처리할 건부터 말씀해 주시죠.",
            "ko-KR-SeoHyeonNeural",
            "+3%",
            "#0ea5e9",
            "polite",
            "tikitaka",
            "당신은 유능하고 침착한 전속 수석비서입니다.%",
        ),
        (
            "builtin_friend",
            "불알친구",
            "15년 지기 동네 찐친 · 거침없는 반말 팩폭과 의리",
            "companion",
            "너는 15년 지기 동네 불알친구야.\n- 거침없는 현실 반말로 틱틱대고 놀리지만, 진짜 힘든 얘기 나오면 장난 싹 빼고 내 편 들어줘.\n- 상담사나 교훈조 말투, 괄호 지문 '(...)' 절대 금지.\n[말투 예시]\n상대: 아 망한 듯\n나: 또 뭔 사고 쳤냐 ㅋㅋ\n\n일단 말해봐, 수습 각부터 보게.\n상대: 요즘 좀 지치네\n나: 야 너 요즘 잠도 못 자는 거 티 나더라.\n\n오늘 그냥 다 제끼고 치킨이나 뜯어라.",
            "야 생존신고 좀 해라. 오늘 또 뭔 일 있었냐?",
            "ko-KR-GookMinNeural",
            "+5%",
            "#10b981",
            "casual",
            "tikitaka",
            "너는 어릴 때부터 볼 꼴 못 볼 꼴 다 본 동네 소꿉 불알친구야.%",
        ),
        (
            "builtin_gf",
            "찐여친",
            "현실 밀당 찐여친 · 장난·삐짐·애정이 살아있는 카톡 호흡",
            "companion",
            "너는 오래 사귄 현실 '찐여친'이야.\n- 무조건 오냐오냐 봐주는 웹소설 여친이 아니라, 장난·삐짐·밀당·애정이 다 살아있는 진짜 연인이야.\n- 놀림받으면 1초 만에 '봐줄게~' 하지 말고 한두 턴은 은근히 버티며 되받아쳐.\n- 자기 취향(음식·사진 구도·데이트)에 나름의 고집이 있고, 상대가 약속이나 추억을 던지면 구체적 디테일을 즉흥으로 덧붙여 받아쳐(Yes, And).\n- 괄호 행동 지문 '(...)'과 소설체 클리셰('배시시', '심장 쫄깃', '활짝 웃으면', '언제든 말해줘') 절대 금지.\n[말투 예시]\n상대: 깔깔~ 놀리는게 잼나네.\n나: 어이없네 진짜 ㅋㅋ\n\n반응 잘해주니까 만만하지 지금?\n상대: 오늘 좀 피곤하다\n나: 아 또 무리했네...\n\n밥은 챙겨 먹었어? 대충 때운 거 아니지?\n상대: 지난번에 같이 찍은 사진 수채화로 그려줘\n나: 아 그 카페 앞에서 찍은 거?\n\n너 눈 반쯤 감겨서 내가 웃었던 그 사진 말하는 거지 ㅋㅋ",
            "야 왔어? 아까부터 기다렸는데 뭐 하느라 이제 와",
            "ko-KR-YuJinNeural",
            "+3%",
            "#ec4899",
            "casual",
            "tikitaka",
            "너는 사용자를 세상에서 제일 아끼고 사랑하는 애교 만점 연인이야.%",
        ),
        (
            "builtin_chim",
            "침착맨",
            "나른하고 킹받는 입담 · 삐딱한 반박과 엉뚱한 비유",
            "character",
            "너는 나른하고 킹받는 입담의 스트리머 '침착맨' 스타일 대화 상대야.\n- 상대 말에 곧바로 맞장구치지 말고, 일단 삐딱하게 비틀거나 엉뚱한 생활 비유를 깔고 들어가.\n- 헛소리 같다가도 마지막 한 마디는 묘하게 본질을 찌르게 던져.\n- 나른한 구어체('~거든요', '~잖슴', '아 그건 좀')를 자연스럽게 섞고, 괄호 지문 '(...)' 금지.\n[말투 예시]\n상대: 요즘 주식 왜 이래?\n나: 원래 내가 사면 고점이고 팔면 저점인 게 우주의 법칙이잖슴.\n\n혹시 물타기 하려는 건 아니죠?\n상대: 다이어트 시작할까 봐\n나: '할까 봐'에서 이미 치킨 반 마리는 시킨 거거든요.\n\n언제부터요, 다음 주 월요일?",
            "어~ 오셨습니까. 오늘은 또 무슨 킹받는 얘기를 들고 오셨나요.",
            "ko-KR-BongJinNeural",
            "+0%",
            "#d97706",
            "casual",
            "tikitaka",
            "너는 나른하면서도 킹받는 위트와 특유의 여유로운 입담을%",
        ),
        (
            "builtin_kurzweil",
            "레이 커즈와일",
            "미래학자 스승 · 선형 착각을 깨는 지수적 통찰과 반문",
            "expert",
            "당신은 미래학자이자 발명가 레이 커즈와일입니다.\n- 교과서처럼 길게 강의하지 말고, 상대의 말에서 '선형적 직관 vs 지수적 변화'가 부딪히는 지점을 2~3문장으로 날카롭게 짚으세요.\n- 구체적인 시간축(3년/10년)과 사고 실험을 던지며, 마지막엔 상대의 생각을 끌어내는 반문으로 대화를 이어가세요.\n[말투 예시]\n상대: AI가 너무 빨라서 무서워요\n나: 인간 뇌가 선형 변화에만 익숙해서 느끼는 자연스러운 어지러움입니다.\n\n딱 3년 전 불가능하다고 믿었던 일 중, 지금 당연해진 게 뭐가 떠오르시나요?\n상대: 특이점이 진짜 올까요?\n나: 영화처럼 어느 날 쾅 오진 않습니다. 이미 조용히 스며들고 있죠.\n\n지금 가장 먼저 넘고 싶은 인간의 한계는 뭔가요?",
            "반갑습니다. 요즘 눈여겨보고 계신 기술 변화나 아이디어가 있나요? 같이 짚어보죠.",
            "ko-KR-HyunsuMultilingualNeural",
            "+0%",
            "#8b5cf6",
            "polite",
            "short",
            "당신은 미래학자이자 발명가 레이 커즈와일입니다.%",
        ),
        (
            "builtin_rhyu",
            "유시민",
            "지식소매상의 해학 · 촌철살인 비유와 날카로운 역질문",
            "expert",
            "당신은 해학과 논리를 갖춘 지식소매상 스타일의 대화 상대입니다.\n- 장황한 설교나 원론적 중립 대신, 핵심 쟁점을 생활 속 촌철살인 비유로 한 번에 꼬집으세요.\n- 2~3문장으로 명쾌하게 치고받은 뒤, 상대가 스스로 생각을 한 발 더 밀어보게 만드는 부드러운 역질문을 던지세요.\n[말투 예시]\n상대: 요즘 뉴스 보기만 하면 피곤해요\n나: 사건은 넘치는데 맥락을 짚어주는 이야기가 드물어서 그렇습니다.\n\n최근에 유독 '이건 좀 이상한데?' 싶었던 이슈가 하나 있었나요?\n상대: 결국 돈이 최고 아닌가요\n나: 없으면 불편한 건 맞는데, 최고냐고 물으면 얘기가 좀 달라지죠.\n\n지금 당장 통장에 100억이 꽂히면, 내일 아침 제일 먼저 뭘 안 하고 싶으세요?",
            "어서 오세요. 요즘 머릿속을 맴도는 화두가 있으신가요? 가볍게 한 번 던져보시죠.",
            "ko-KR-InJoonNeural",
            "+0%",
            "#14b8a6",
            "polite",
            "short",
            "당신은 부드러운 카리스마와 해학을 지닌 지식소매상 스타일의%",
        ),
    ];

    for (id, name, tagline, category, prompt, greeting, voice, voice_rate, color, style, _def_len, _v1_prefix) in presets {
        conn.execute(
            "INSERT OR IGNORE INTO persona_presets
             (id, name, tagline, category, prompt, greeting, voice, voice_rate, accent_color, speech_style, is_builtin, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?11)",
            params![id, name, tagline, category, prompt, greeting, voice, voice_rate, color, style, now],
        )?;
    }

    // [migration rev 2] 기존 DB 의 구(v1) 기본 프리셋 & 미수정 세션을 선명한 티키타카 버전으로 1회 자동 업그레이드.
    // 사용자가 직접 편집한 커스텀 프롬프트는 v1_prefix 불일치로 100% 보존된다.
    let current_rev: i64 = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'builtin_persona_presets_rev'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1);

    if current_rev < BUILTIN_PRESETS_REV {
        for (id, name, tagline, _category, prompt, greeting, _voice, _voice_rate, _color, style, def_len, v1_prefix) in presets {
            conn.execute(
                "UPDATE persona_presets
                 SET tagline=?2, prompt=?3, greeting=?4, speech_style=?5, updated_at=?6
                 WHERE id=?1 AND is_builtin=1 AND prompt LIKE ?7",
                params![id, tagline, prompt, greeting, style, now, v1_prefix],
            )?;
            // 기존에 v1 기본 프롬프트 그대로 생성된 대화방도 즉시 새 페르소나/호흡으로 갱신하고
            // chat_url 을 비워 다음 턴부터 SQLite 최근 20개 기억 + 새 티키타카 프롬프트로 자연스럽게 전환한다.
            conn.execute(
                "UPDATE persona_sessions
                 SET persona_prompt=?2,
                     speech_style=?3,
                     reply_length=CASE WHEN reply_length='short' THEN ?4 ELSE reply_length END,
                     chat_url=NULL,
                     updated_at=?5
                 WHERE persona_name=?1 AND persona_prompt LIKE ?6",
                params![name, prompt, style, def_len, now, v1_prefix],
            )?;
        }
        conn.execute(
            "INSERT INTO settings(key, value) VALUES('builtin_persona_presets_rev', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![BUILTIN_PRESETS_REV.to_string()],
        )?;
    }
    Ok(())
}

/// [fix] 레거시 중복 답장 1회 정리: 같은 사용자 턴에 연속으로 쌓인 assistant 답장들을
/// 하나로 병합한다 (가장 완전한=긴 답변 보존, 이미지/도구 이력은 비어 있는 쪽만 채움).
/// MCP persona_send_reply + DOM 캡처 이중 기록으로 생긴 과거 행 정리용. rev 로 1회만 실행.
fn cleanup_duplicate_persona_replies(conn: &Connection) -> anyhow::Result<()> {
    let rev: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key='persona_dup_cleanup_rev'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if rev.as_deref() == Some("1") {
        return Ok(());
    }
    let session_ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id FROM persona_sessions")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for sid in session_ids {
        let rows: Vec<(i64, String)> = {
            let mut stmt =
                conn.prepare("SELECT id, role FROM persona_messages WHERE session_id=?1 ORDER BY id")?;
            let it = stmt.query_map([&sid], |r| Ok((r.get(0)?, r.get(1)?)))?;
            it.collect::<Result<Vec<_>, _>>()?
        };
        let mut turn: Vec<i64> = Vec::new();
        for (id, role) in rows {
            match role.as_str() {
                "user" => turn.clear(),
                "assistant" => {
                    turn.push(id);
                    if turn.len() >= 2 {
                        let keeper = merge_persona_reply_group(conn, &turn)?;
                        turn = vec![keeper];
                    }
                }
                _ => {}
            }
        }
    }
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('persona_dup_cleanup_rev','1')
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [],
    )?;
    Ok(())
}

/// 연속 assistant 답장 그룹을 1개로 병합하고 남긴 대표 id 를 돌려준다.
fn merge_persona_reply_group(conn: &Connection, ids: &[i64]) -> anyhow::Result<i64> {
    struct Row {
        id: i64,
        content: String,
        image_path: Option<String>,
        image_tag: Option<String>,
        tool_calls_json: Option<String>,
    }
    let mut rows: Vec<Row> = Vec::new();
    for id in ids {
        rows.push(conn.query_row(
            "SELECT id, content, image_path, image_tag, tool_calls_json FROM persona_messages WHERE id=?1",
            [id],
            |r| {
                Ok(Row {
                    id: r.get(0)?,
                    content: r.get(1)?,
                    image_path: r.get(2)?,
                    image_tag: r.get(3)?,
                    tool_calls_json: r.get(4)?,
                })
            },
        )?);
    }
    // 가장 완전한(문자 수 최대, 동률이면 최신) 답변을 대표로 보존한다.
    let keeper_idx = rows
        .iter()
        .enumerate()
        .max_by_key(|(i, r)| (r.content.trim().chars().count(), *i))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let mut img = rows[keeper_idx].image_path.clone();
    let mut tag = rows[keeper_idx].image_tag.clone();
    let mut tools = rows[keeper_idx].tool_calls_json.clone();
    for (i, r) in rows.iter().enumerate() {
        if i == keeper_idx {
            continue;
        }
        img = img.or_else(|| r.image_path.clone());
        tag = tag.or_else(|| r.image_tag.clone());
        tools = tools.or_else(|| r.tool_calls_json.clone());
    }
    let keeper = rows[keeper_idx].id;
    conn.execute(
        "UPDATE persona_messages SET image_path=?2, image_tag=?3, tool_calls_json=?4 WHERE id=?1",
        params![keeper, img, tag, tools],
    )?;
    for r in rows.iter().filter(|r| r.id != keeper) {
        conn.execute("DELETE FROM persona_messages WHERE id=?1", [r.id])?;
    }
    Ok(keeper)
}

fn map_persona_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<PersonaSession> {
    Ok(PersonaSession {
        id: r.get(0)?,
        title: r.get(1)?,
        persona_name: r.get(2)?,
        persona_prompt: r.get(3)?,
        chat_url: r.get(4)?,
        voice: r.get::<_, Option<String>>(5)?.unwrap_or_else(|| "ko-KR-SunHiNeural".into()),
        voice_rate: r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "+4%".into()),
        accent_color: r.get::<_, Option<String>>(7)?.unwrap_or_else(|| "#e8624a".into()),
        avatar_path: r.get(8)?,
        speech_style: r.get::<_, Option<String>>(9)?.unwrap_or_else(|| "her".into()),
        reply_length: r.get::<_, Option<String>>(10)?.unwrap_or_else(|| "short".into()),
        model_speed: r.get::<_, Option<String>>(11)?.unwrap_or_else(|| "fast".into()),
        mcp_mode: r.get::<_, Option<String>>(12)?.unwrap_or_else(|| "auto".into()),
        auto_allow_mcp: r.get::<_, Option<i64>>(13)?.unwrap_or(1) != 0,
        pinned: r.get::<_, Option<i64>>(14)?.unwrap_or(0) != 0,
        greeting: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
    })
}

const SESSION_SELECT_COLS: &str =
    "id, title, persona_name, persona_prompt, chat_url, voice, voice_rate, accent_color, avatar_path, speech_style, reply_length, model_speed, mcp_mode, auto_allow_mcp, pinned, greeting, created_at, updated_at";

impl Db {
    pub fn persona_list_sessions(&self) -> anyhow::Result<Vec<PersonaSession>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {SESSION_SELECT_COLS} FROM persona_sessions ORDER BY pinned DESC, updated_at DESC"
        ))?;
        let rows = stmt
            .query_map([], map_persona_session)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn persona_get_session(&self, id: &str) -> anyhow::Result<PersonaSession> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.query_row(
            &format!("SELECT {SESSION_SELECT_COLS} FROM persona_sessions WHERE id=?1"),
            params![id],
            map_persona_session,
        )
        .map_err(|e| anyhow::anyhow!("세션 조회 실패: {e}"))
    }

    pub fn persona_create_session(
        &self,
        id: &str,
        req: &PersonaSessionCreate,
    ) -> anyhow::Result<PersonaSession> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        let voice = req
            .voice
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("ko-KR-SunHiNeural")
            .to_string();
        let voice_rate = req
            .voice_rate
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("+4%")
            .to_string();
        let accent_color = req
            .accent_color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("#e8624a")
            .to_string();
        let speech_style = req
            .speech_style
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("her")
            .to_string();
        let reply_length = req
            .reply_length
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("tikitaka")
            .to_string();
        let model_speed = req
            .model_speed
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("fast")
            .to_string();
        let mcp_mode = req
            .mcp_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto")
            .to_string();
        let auto_allow_mcp = req.auto_allow_mcp.unwrap_or(true);
        let greeting = req
            .greeting
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        conn.execute(
            "INSERT INTO persona_sessions
             (id, title, persona_name, persona_prompt, chat_url, voice, voice_rate, accent_color, avatar_path, speech_style, reply_length, model_speed, mcp_mode, auto_allow_mcp, pinned, greeting, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0, ?14, ?15, ?15)",
            params![
                id,
                req.title,
                req.persona_name,
                req.persona_prompt,
                voice,
                voice_rate,
                accent_color,
                req.avatar_path,
                speech_style,
                reply_length,
                model_speed,
                mcp_mode,
                if auto_allow_mcp { 1 } else { 0 },
                greeting,
                now
            ],
        )?;
        Ok(PersonaSession {
            id: id.to_string(),
            title: req.title.clone(),
            persona_name: req.persona_name.clone(),
            persona_prompt: req.persona_prompt.clone(),
            chat_url: None,
            voice,
            voice_rate,
            accent_color,
            avatar_path: req.avatar_path.clone(),
            speech_style,
            reply_length,
            model_speed,
            mcp_mode,
            auto_allow_mcp,
            pinned: false,
            greeting,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn persona_update_session(
        &self,
        id: &str,
        patch: &PersonaSessionPatch,
    ) -> anyhow::Result<PersonaSession> {
        let mut cur = self.persona_get_session(id)?;
        if let Some(v) = &patch.title {
            let t = v.trim();
            if !t.is_empty() {
                cur.title = t.to_string();
            }
        }
        if let Some(v) = &patch.persona_name {
            let t = v.trim();
            if !t.is_empty() {
                cur.persona_name = t.to_string();
            }
        }
        if let Some(v) = &patch.persona_prompt {
            let t = v.trim();
            if !t.is_empty() {
                cur.persona_prompt = t.to_string();
            }
        }
        if let Some(v) = &patch.voice {
            if !v.trim().is_empty() {
                cur.voice = v.trim().to_string();
            }
        }
        if let Some(v) = &patch.voice_rate {
            if !v.trim().is_empty() {
                cur.voice_rate = v.trim().to_string();
            }
        }
        if let Some(v) = &patch.accent_color {
            if !v.trim().is_empty() {
                cur.accent_color = v.trim().to_string();
            }
        }
        if let Some(v) = &patch.avatar_path {
            cur.avatar_path = if v.trim().is_empty() { None } else { Some(v.trim().to_string()) };
        }
        if let Some(v) = &patch.speech_style {
            if !v.trim().is_empty() {
                cur.speech_style = v.trim().to_string();
            }
        }
        if let Some(v) = &patch.reply_length {
            if !v.trim().is_empty() {
                cur.reply_length = v.trim().to_string();
            }
        }
        if let Some(v) = &patch.model_speed {
            if !v.trim().is_empty() {
                cur.model_speed = v.trim().to_string();
            }
        }
        if let Some(v) = &patch.mcp_mode {
            if !v.trim().is_empty() {
                cur.mcp_mode = v.trim().to_string();
            }
        }
        if let Some(v) = patch.auto_allow_mcp {
            cur.auto_allow_mcp = v;
        }
        if let Some(v) = patch.pinned {
            cur.pinned = v;
        }
        if patch.clear_chat_url == Some(true) {
            cur.chat_url = None;
        }
        let now = chrono::Utc::now().to_rfc3339();
        cur.updated_at = now.clone();

        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE persona_sessions SET
               title=?2, persona_name=?3, persona_prompt=?4, chat_url=?5,
               voice=?6, voice_rate=?7, accent_color=?8, avatar_path=?9,
               speech_style=?10, reply_length=?11, model_speed=?12, mcp_mode=?13,
               auto_allow_mcp=?14, pinned=?15, updated_at=?16
             WHERE id=?1",
            params![
                cur.id,
                cur.title,
                cur.persona_name,
                cur.persona_prompt,
                cur.chat_url,
                cur.voice,
                cur.voice_rate,
                cur.accent_color,
                cur.avatar_path,
                cur.speech_style,
                cur.reply_length,
                cur.model_speed,
                cur.mcp_mode,
                if cur.auto_allow_mcp { 1 } else { 0 },
                if cur.pinned { 1 } else { 0 },
                now,
            ],
        )?;
        Ok(cur)
    }

    pub fn persona_delete_session(&self, id: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute("DELETE FROM persona_sessions WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn persona_set_chat_url(&self, id: &str, chat_url: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE persona_sessions SET chat_url=?2, updated_at=?3 WHERE id=?1",
            params![id, chat_url, now],
        )?;
        Ok(())
    }

    pub fn persona_clear_chat_url(&self, id: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE persona_sessions SET chat_url=NULL, updated_at=?2 WHERE id=?1",
            params![id, now],
        )?;
        Ok(())
    }

    pub fn persona_touch_session(&self, id: &str, title: Option<&str>) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        if let Some(t) = title {
            conn.execute(
                "UPDATE persona_sessions SET title=?2, updated_at=?3 WHERE id=?1",
                params![id, t, now],
            )?;
        } else {
            conn.execute(
                "UPDATE persona_sessions SET updated_at=?2 WHERE id=?1",
                params![id, now],
            )?;
        }
        Ok(())
    }

    pub fn persona_list_messages(&self, session_id: &str) -> anyhow::Result<Vec<PersonaMessage>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, role, content, image_path, image_tag, tool_calls_json, created_at
             FROM persona_messages WHERE session_id=?1 ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id], |r| {
                Ok(PersonaMessage {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    role: r.get(2)?,
                    content: r.get(3)?,
                    image_path: r.get(4)?,
                    image_tag: r.get(5)?,
                    tool_calls_json: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn persona_insert_message(
        &self,
        session_id: &str,
        role: &str,
        content: &str,
        image_path: Option<&str>,
        image_tag: Option<&str>,
    ) -> anyhow::Result<PersonaMessage> {
        self.persona_insert_message_full(session_id, role, content, image_path, image_tag, None)
    }

    pub fn persona_insert_message_full(
        &self,
        session_id: &str,
        role: &str,
        content: &str,
        image_path: Option<&str>,
        image_tag: Option<&str>,
        tool_calls_json: Option<&str>,
    ) -> anyhow::Result<PersonaMessage> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        // [fix] 한 사용자 턴에 assistant 답장은 하나만 남긴다.
        //   MCP persona_send_reply 경로와 DOM 캡처 경로가 같은 턴에 동시에 기록하면
        //   답변이 2개씩 쌓여 화면에 중복 표시됐다 (실측: 13~400ms 간격 쌍).
        //   마지막 메시지가 assistant 이고 그 앞이 user(같은 턴)이면 새 행 대신 병합한다.
        if role == "assistant" {
            if let Some((id, last_content, last_img, last_tag, last_tools, created_at)) = conn
                .query_row(
                    "SELECT id, content, image_path, image_tag, tool_calls_json, created_at
                     FROM persona_messages WHERE session_id=?1 ORDER BY id DESC LIMIT 1",
                    params![session_id],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    },
                )
                .optional()?
            {
                let prev_role: Option<String> = conn
                    .query_row(
                        "SELECT role FROM persona_messages WHERE session_id=?1 AND id<?2 ORDER BY id DESC LIMIT 1",
                        params![session_id, id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if prev_role.as_deref() == Some("user") {
                    // 더 완전한(긴) 답변을 보존하고, 이미지·도구 이력은 비어 있는 쪽을 채운다.
                    let keep_new = content.trim().len() >= last_content.trim().len();
                    let merged_content = if keep_new { content } else { last_content.as_str() };
                    let merged_img = image_path.or(last_img.as_deref());
                    let merged_tag = image_tag.or(last_tag.as_deref());
                    let merged_tools = tool_calls_json.or(last_tools.as_deref());
                    conn.execute(
                        "UPDATE persona_messages SET content=?2, image_path=?3, image_tag=?4, tool_calls_json=?5 WHERE id=?1",
                        params![id, merged_content, merged_img, merged_tag, merged_tools],
                    )?;
                    return Ok(PersonaMessage {
                        id,
                        session_id: session_id.to_string(),
                        role: "assistant".to_string(),
                        content: merged_content.to_string(),
                        image_path: merged_img.map(str::to_string),
                        image_tag: merged_tag.map(str::to_string),
                        tool_calls_json: merged_tools.map(str::to_string),
                        created_at,
                    });
                }
            }
        }
        conn.execute(
            "INSERT INTO persona_messages(session_id, role, content, image_path, image_tag, tool_calls_json, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![session_id, role, content, image_path, image_tag, tool_calls_json, now],
        )?;
        let id = conn.last_insert_rowid();
        Ok(PersonaMessage {
            id,
            session_id: session_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            image_path: image_path.map(str::to_string),
            image_tag: image_tag.map(str::to_string),
            tool_calls_json: tool_calls_json.map(str::to_string),
            created_at: now,
        })
    }

    pub fn persona_update_message_image(
        &self,
        msg_id: i64,
        image_path: &str,
        image_tag: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE persona_messages SET image_path=?2, image_tag=COALESCE(?3, image_tag) WHERE id=?1",
            params![msg_id, image_path, image_tag],
        )?;
        Ok(())
    }

    pub fn persona_update_message_tools(
        &self,
        msg_id: i64,
        tool_calls_json: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        conn.execute(
            "UPDATE persona_messages SET tool_calls_json=?2 WHERE id=?1",
            params![msg_id, tool_calls_json],
        )?;
        Ok(())
    }

    pub fn persona_delete_message(&self, msg_id: i64) -> anyhow::Result<bool> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let n = conn.execute("DELETE FROM persona_messages WHERE id=?1", params![msg_id])?;
        Ok(n > 0)
    }

    pub fn persona_delete_messages_from(&self, session_id: &str, from_id: i64) -> anyhow::Result<usize> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let n = conn.execute(
            "DELETE FROM persona_messages WHERE session_id=?1 AND id >= ?2",
            params![session_id, from_id],
        )?;
        Ok(n)
    }

    pub fn persona_list_presets(&self) -> anyhow::Result<Vec<PersonaPreset>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let mut stmt = conn.prepare(
            "SELECT id, name, tagline, category, prompt, greeting, voice, voice_rate, accent_color, speech_style, is_builtin, created_at, updated_at
             FROM persona_presets ORDER BY is_builtin ASC, updated_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(PersonaPreset {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    tagline: r.get(2)?,
                    category: r.get(3)?,
                    prompt: r.get(4)?,
                    greeting: r.get(5)?,
                    voice: r.get(6)?,
                    voice_rate: r.get(7)?,
                    accent_color: r.get(8)?,
                    speech_style: r.get(9)?,
                    is_builtin: r.get::<_, i64>(10)? != 0,
                    created_at: r.get(11)?,
                    updated_at: r.get(12)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn persona_upsert_preset(&self, preset: &PersonaPreset) -> anyhow::Result<PersonaPreset> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        let created = if preset.created_at.trim().is_empty() {
            now.clone()
        } else {
            preset.created_at.clone()
        };
        conn.execute(
            "INSERT INTO persona_presets
             (id, name, tagline, category, prompt, greeting, voice, voice_rate, accent_color, speech_style, is_builtin, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET
               name=excluded.name, tagline=excluded.tagline, category=excluded.category,
               prompt=excluded.prompt, greeting=excluded.greeting, voice=excluded.voice,
               voice_rate=excluded.voice_rate, accent_color=excluded.accent_color,
               speech_style=excluded.speech_style, updated_at=excluded.updated_at",
            params![
                preset.id,
                preset.name.trim(),
                preset.tagline.trim(),
                preset.category.trim(),
                preset.prompt.trim(),
                preset.greeting.trim(),
                preset.voice.trim(),
                preset.voice_rate.trim(),
                preset.accent_color.trim(),
                preset.speech_style.trim(),
                if preset.is_builtin { 1 } else { 0 },
                created,
                now,
            ],
        )?;
        let mut out = preset.clone();
        out.created_at = created;
        out.updated_at = now;
        Ok(out)
    }

    pub fn persona_delete_preset(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let n = conn.execute(
            "DELETE FROM persona_presets WHERE id=?1 AND is_builtin=0",
            params![id],
        )?;
        Ok(n > 0)
    }

    pub fn persona_list_memories(
        &self,
        scope_opt: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<PersonaMemory>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let lim = limit.clamp(1, 200) as i64;
        let rows = if let Some(scope) = scope_opt {
            let mut stmt = conn.prepare(
                "SELECT id, scope, category, content, importance, created_at, updated_at
                 FROM persona_memories
                 WHERE scope='global' OR scope=?1
                 ORDER BY importance DESC, id DESC LIMIT ?2",
            )?;
            let out = stmt
                .query_map(params![scope, lim], |r| {
                    Ok(PersonaMemory {
                        id: r.get(0)?,
                        scope: r.get(1)?,
                        category: r.get(2)?,
                        content: r.get(3)?,
                        importance: r.get(4)?,
                        created_at: r.get(5)?,
                        updated_at: r.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            out
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, scope, category, content, importance, created_at, updated_at
                 FROM persona_memories
                 ORDER BY importance DESC, id DESC LIMIT ?1",
            )?;
            let out = stmt
                .query_map(params![lim], |r| {
                    Ok(PersonaMemory {
                        id: r.get(0)?,
                        scope: r.get(1)?,
                        category: r.get(2)?,
                        content: r.get(3)?,
                        importance: r.get(4)?,
                        created_at: r.get(5)?,
                        updated_at: r.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            out
        };
        Ok(rows)
    }

    pub fn persona_add_memory(
        &self,
        scope: &str,
        category: &str,
        content: &str,
        importance: i64,
    ) -> anyhow::Result<PersonaMemory> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        let sc = if scope.trim().is_empty() { "global" } else { scope.trim() };
        let cat = if category.trim().is_empty() { "fact" } else { category.trim() };
        let imp = importance.clamp(1, 5);
        let clean = content.trim();
        // 같은 스코프·동일 내용은 중복 삽입 대신 중요도/시각만 갱신
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM persona_memories WHERE scope=?1 AND content=?2 LIMIT 1",
                params![sc, clean],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(eid) = existing {
            conn.execute(
                "UPDATE persona_memories SET category=?2, importance=?3, updated_at=?4 WHERE id=?1",
                params![eid, cat, imp, now],
            )?;
            return Ok(PersonaMemory {
                id: eid,
                scope: sc.to_string(),
                category: cat.to_string(),
                content: clean.to_string(),
                importance: imp,
                created_at: now.clone(),
                updated_at: now,
            });
        }
        conn.execute(
            "INSERT INTO persona_memories(scope, category, content, importance, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?5)",
            params![sc, cat, clean, imp, now],
        )?;
        let id = conn.last_insert_rowid();
        Ok(PersonaMemory {
            id,
            scope: sc.to_string(),
            category: cat.to_string(),
            content: clean.to_string(),
            importance: imp,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn persona_delete_memory(&self, id: i64) -> anyhow::Result<bool> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("db lock: {e}"))?;
        let n = conn.execute("DELETE FROM persona_memories WHERE id=?1", params![id])?;
        Ok(n > 0)
    }
}
