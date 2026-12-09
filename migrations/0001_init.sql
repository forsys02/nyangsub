-- 냥자막 P0 스키마 (0001)
-- 모든 전이는 트랜잭션 + events 기록. 계정은 P0 UI 1개지만 다중 계정 스키마.

CREATE TABLE IF NOT EXISTS schema_version (
  version INTEGER NOT NULL
);
INSERT INTO schema_version(version) SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM schema_version);

CREATE TABLE IF NOT EXISTS accounts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  email TEXT,
  profile_dir TEXT,
  enabled INTEGER NOT NULL DEFAULT 1,
  plan TEXT,
  quota_until TEXT,
  reset_text TEXT,
  block_kind TEXT,
  block_until TEXT,
  last_checked_at TEXT,
  last_used_at TEXT
);

CREATE TABLE IF NOT EXISTS jobs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  path TEXT NOT NULL UNIQUE,
  size INTEGER NOT NULL DEFAULT 0,
  mtime TEXT,
  added_at TEXT NOT NULL,
  duration REAL,
  parts INTEGER NOT NULL DEFAULT 1,
  state TEXT NOT NULL DEFAULT 'ingested',
  reason TEXT,
  message TEXT,
  account_id INTEGER REFERENCES accounts(id),
  model_used TEXT,
  attempts INTEGER NOT NULL DEFAULT 0,
  alias_stem TEXT,
  mp3_path TEXT,
  srt_path TEXT,
  refusal_kind TEXT,
  refusal_at TEXT,
  refusal_account_id INTEGER,
  refusal_model TEXT,
  retry_budget INTEGER NOT NULL DEFAULT 2,
  skill_hash TEXT,
  existing_srt TEXT,
  chat_url TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS job_parts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
  part_no INTEGER NOT NULL,
  start_sec REAL NOT NULL,
  end_sec REAL NOT NULL,
  mp3_path TEXT,
  srt_path TEXT,
  state TEXT NOT NULL DEFAULT 'planned',
  UNIQUE(job_id, part_no)
);

CREATE INDEX IF NOT EXISTS idx_jobs_state ON jobs(state);
CREATE INDEX IF NOT EXISTS idx_jobs_path ON jobs(path);

CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  job_id INTEGER REFERENCES jobs(id),
  at TEXT NOT NULL,
  state TEXT,
  message TEXT
);
CREATE INDEX IF NOT EXISTS idx_events_job ON events(job_id, at);

CREATE TABLE IF NOT EXISTS model_scans (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER REFERENCES accounts(id),
  scanned_at TEXT NOT NULL,
  raw_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS model_prefs (
  account_id INTEGER PRIMARY KEY REFERENCES accounts(id),
  strategy TEXT NOT NULL DEFAULT 'auto_second',
  prefer_label TEXT,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS refusals (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  path TEXT NOT NULL,
  kind TEXT NOT NULL,
  snippet TEXT,
  at TEXT NOT NULL,
  account_id INTEGER,
  model TEXT,
  cleared_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_refusals_path ON refusals(path, cleared_at);

CREATE TABLE IF NOT EXISTS skill_versions (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  hash TEXT NOT NULL,
  name TEXT NOT NULL,
  description TEXT NOT NULL,
  instructions TEXT NOT NULL,
  source TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_skill_versions_hash ON skill_versions(hash);

CREATE TABLE IF NOT EXISTS skill_state (
  account_id INTEGER PRIMARY KEY REFERENCES accounts(id),
  installed_hash TEXT,
  status TEXT NOT NULL DEFAULT 'unknown',
  last_checked_at TEXT,
  last_updated_at TEXT,
  note TEXT
);

CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
