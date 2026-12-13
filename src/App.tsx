import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import pkg from "../package.json";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalSize, PhysicalSize } from "@tauri-apps/api/dpi";
import { open } from "@tauri-apps/plugin-dialog";
import {
  createColumnHelper,
  flexRender,
  getCoreRowModel,
  getSortedRowModel,
  useReactTable,
  type SortingState,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  IconAudio,
  IconBook,
  IconBroom,
  IconCat,
  IconCheckCircle,
  IconClose,
  IconCode,
  IconCopy,
  IconDownload,
  IconEye,
  IconEyeOff,
  IconFilePlus,
  IconFolderOpen,
  IconFolderPlus,
  IconGlobe,
  IconHome,
  IconInbox,
  IconLink,
  IconLogs,
  IconMaximize,
  IconMinimize,
  IconPersonaChat,
  IconPlay,
  IconQueue,
  IconRefresh,
  IconRestore,
  IconSearch,
  IconServer,
  IconSpark,
  IconTools,
  IconUsers,
} from "./Icons";
import McpSettingsView, { type McpStatus } from "./McpSettingsView";
import { PersonaChatView } from "./PersonaChatView";
import { Room3DView } from "./Room3DView";

export type JobState =
  | "ingested"
  | "planned"
  | "extracted"
  | "dispatching"
  | "sent"
  | "harvested"
  | "retry_wait"
  | "held_quota"
  | "held_account"
  | "policy_blocked"
  | "blocked"
  | "needs_reconcile"
  | "canceled"
  | "skipped"
  | (string & {});

export interface JobRow {
  id: number;
  path: string;
  file_name: string;
  state: JobState;
  duration: number | null;
  existing_srt: string | null;
  account: string | null;
  progress: string;
  message: string | null;
  chat_url: string | null;
}

interface IngestSummary {
  scanned: number;
  added: number;
  skipped: number;
  errors: string[];
}

interface PrepareSummary {
  jobs: number;
  extracted: number;
  reused_parts: number;
  blocked: number;
  failed: number;
}

interface SweepSummary {
  scanned: number;
  deleted: number;
  kept: number;
}

interface EventRow {
  id: number;
  job_id: number | null;
  at: string;
  state: string | null;
  message: string | null;
}

interface ChromeStatus {
  running: boolean;
  visible: boolean;
  mode?: string;
  port: number | null;
  login: string;
}

type ChromeMode = "shown" | "hidden" | "submarine";
const CHROME_MODE_LABEL: Record<ChromeMode, string> = {
  shown: "표시",
  hidden: "숨김",
  submarine: "잠수함",
};

interface UsageInfo {
  current_pct: number | null;
  weekly_pct: number | null;
  current_reset: string | null;
  weekly_reset: string | null;
  checked_at: string | null;
}

interface DispatchResult {
  job_id: number;
  files: number;
  sent: boolean;
  message: string;
}

interface AccountRow {
  id: number;
  name: string;
  enabled: boolean;
  plan: string | null;
  quota_until: string | null;
  reset_text: string | null;
  block_kind: string | null;
}

interface AccountsStatus {
  accounts: AccountRow[];
  strategy: string;
  prefer: string | null;
}

interface ModelScanResult {
  items: { index: number; label: string; selected: boolean }[];
  chosen: { index: number; label: string; selected: boolean } | null;
  strategy: string;
  verified: boolean;
}

interface HarvestSummary {
  checked: number;
  harvested: number;
  pending: number;
  failed: number;
  message: string | null;
}

interface SkillInfo {
  hash: string;
  name: string;
  description: string;
  instructions: string;
  installed_hash: string | null;
  status: string;
  changed: boolean;
  local_updated_at: string | null;
  installed_at: string | null;
  newer_side: "same" | "local" | "installed" | "unknown";
}

interface SkillVerify {
  found: boolean;
  items: string[];
}

interface RcloneAccountStatus {
  conf_path: string;
  conf_exists: boolean;
  binary_exists: boolean;
  remote: string;
  remotes: string[];
  remote_configured: boolean;
  remote_email: string | null;
  expected_email: string | null;
  email_match: boolean | null;
  ready: boolean;
  message: string;
}

interface SavedRcloneAccount {
  email: string | null;
  remote: string | null;
}

interface RcloneRemoteEntry {
  name: string;
  kind: string;
  is_active: boolean;
}

interface RcloneConfigDetails {
  conf_path: string;
  active_remote: string;
  expected_email: string;
  entries: RcloneRemoteEntry[];
  raw_conf: string;
}

interface YoutubeJobAdded {
  video_id: string;
  url: string;
  title: string;
  added: boolean;
}

interface YoutubeHtmlResult {
  video_id: string;
  title: string;
  cue_count: number;
  html_path: string;
  html_source: string;
}

interface ReviewReport {
  cues: number;
  media_secs: number;
  first_cue: number;
  last_cue: number;
  speech_secs: number;
  covered_secs: number;
  coverage_pct: number;
  cues_without_speech: number;
  speech_gaps: [number, number][];
  verdict: string;
}

type ToastKind = "info" | "success" | "error";
type QueueFilter = "all" | "active" | "running" | "done" | "issue";
type NavTab = "queue" | "inbox" | "persona" | "room" | "accounts" | "tools" | "mcp" | "logs" | "guide";

const APP_VERSION = pkg.version;
// 🎨 스킨 저장 키 (밝은 = 기본, 어두운 = 선택)
const THEME_KEY = "nyangsub.theme";
const FONT_KEY = "nyangsub.chatFontSize";

type ChatTheme = "light" | "muse" | "issuemeter" | "dark";
type ChatFontSize = "small" | "medium" | "large";
// 🪟 창 크기·최대화 저장 키 (다음 실행 때 같은 크기로 열림)
const WINDOW_KEY = "nyangsub.window";

const STATE_LABEL: Record<string, string> = {
  ingested: "등록",
  planned: "계획",
  extracted: "추출완료",
  dispatching: "전송중",
  sent: "자막대기",
  harvested: "완료",
  retry_wait: "재시도",
  held_quota: "한도보류",
  held_account: "계정보류",
  policy_blocked: "차단",
  blocked: "차단",
  needs_reconcile: "조정필요",
  canceled: "취소",
  skipped: "건너뜀",
};

const COMPLETED_STATES: ReadonlySet<string> = new Set(["harvested", "canceled", "skipped"]);
// 실제로 처리 중인 상태 (대기만 하는 등록(ingested)은 제외)
const IN_PROGRESS_STATES: ReadonlySet<string> = new Set([
  "planned",
  "extracted",
  "dispatching",
  "sent",
]);
const ISSUE_STATES: ReadonlySet<string> = new Set([
  "retry_wait",
  "held_quota",
  "held_account",
  "policy_blocked",
  "blocked",
  "needs_reconcile",
]);

const MEDIA_EXTENSIONS = [
  "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "ts", "m4v", "mpg", "mpeg",
  "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma",
];

function fmtDuration(sec: number | null): string {
  if (sec == null || !Number.isFinite(sec)) return "—";
  const total = Math.round(sec);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  return h > 0
    ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`
    : `${m}:${String(s).padStart(2, "0")}`;
}

// 활동 로그 시각: DB 는 UTC(ISO)로 저장하므로 한국시간으로 변환해 `HH:MM:SS` 로 보여준다.
// (toLocaleTimeString 은 ko-KR 에서 "2시 46분 46초" 처럼 한글이 섞여 나와 직접 포맷한다)
function fmtLogTime(at: string | null): string {
  if (!at) return "-";
  const d = new Date(at);
  if (Number.isNaN(d.getTime())) return at.slice(11, 19);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

const columnHelper = createColumnHelper<JobRow>();

export default function App() {
  const [tab, setTab] = useState<NavTab>("queue");
  // [fix] 페르소나 탭은 한 번 열면 계속 마운트 유지(숨김)한다. MCP 도구 실행 중 다른 탭을
  // 다녀와도 진행 상태·완료 답장이 유실되지 않도록.
  const [personaMounted, setPersonaMounted] = useState(false);
  useEffect(() => {
    if (tab === "persona" && !personaMounted) setPersonaMounted(true);
  }, [tab, personaMounted]);
  const [roomMounted, setRoomMounted] = useState(false);
  useEffect(() => {
    if (tab === "room" && !roomMounted) setRoomMounted(true);
  }, [tab, roomMounted]);
  const [filter, setFilter] = useState<QueueFilter>("all");
  const [search, setSearch] = useState("");
  const [sorting, setSorting] = useState<SortingState>([]);
  const [rows, setRows] = useState<JobRow[]>([]);
  const [selectedIds, setSelectedIds] = useState<number[]>([]);
  const [toasts, setToasts] = useState<{ id: number; text: string; kind: ToastKind }[]>([]);
  const [busy, setBusy] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [maximized, setMaximized] = useState(false);
  const [cmdOpen, setCmdOpen] = useState(false);
  const [cmdQuery, setCmdQuery] = useState("");
  const [cmdIdx, setCmdIdx] = useState(0);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [chromeOptsOpen, setChromeOptsOpen] = useState(false);
  const [navTooltip, setNavTooltip] = useState<{
    label: string;
    kbd?: string;
    badge?: string;
    top: number;
    left: number;
  } | null>(null);

  useEffect(() => {
    setNavTooltip(null);
  }, [tab]);

  const showNavTooltip = (
    e: React.MouseEvent<HTMLElement> | React.FocusEvent<HTMLElement>,
    label: string,
    kbd?: string,
    badge?: string
  ) => {
    if (tab !== "persona") return;
    const rect = e.currentTarget.getBoundingClientRect();
    setNavTooltip({
      label,
      kbd,
      badge,
      top: rect.top + rect.height / 2,
      left: rect.right + 12,
    });
  };
  const hideNavTooltip = () => setNavTooltip(null);

  // 🎨 스킨(밝은 기본 / 이슈미터 / 어두운): html[data-theme] 로 CSS 토큰을 바꾸고 localStorage 에 유지
  const [theme, setTheme] = useState<ChatTheme>(() => {
    try {
      const saved = localStorage.getItem(THEME_KEY);
      return saved === "dark" || saved === "issuemeter" || saved === "light" || saved === "muse"
        ? (saved as ChatTheme)
        : "muse";
    } catch {
      return "muse";
    }
  });
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem(THEME_KEY, theme);
    } catch {
      /* localStorage 불가 환경 무시 */
    }
  }, [theme]);

  // 글자 크기(작게 14 / 기본 15.5 / 크게 17px): html[data-font] 로 --fs-base 를 바꾸고 localStorage 에 유지
  const [fontSize, setFontSize] = useState<ChatFontSize>(() => {
    try {
      const saved = localStorage.getItem(FONT_KEY);
      return saved === "small" || saved === "large" ? (saved as ChatFontSize) : "medium";
    } catch {
      return "medium";
    }
  });
  useEffect(() => {
    document.documentElement.dataset.font = fontSize;
    try {
      localStorage.setItem(FONT_KEY, fontSize);
    } catch {
      /* localStorage 불가 환경 무시 */
    }
  }, [fontSize]);

  const [events, setEvents] = useState<EventRow[]>([]);
  const [chrome, setChrome] = useState<ChromeStatus | null>(null);
  const [mcpStatus, setMcpStatus] = useState<McpStatus | null>(null);
  const [mcpBusy, setMcpBusy] = useState(false);
  const [usage, setUsage] = useState<UsageInfo | null>(null);
  const [accounts, setAccounts] = useState<AccountsStatus | null>(null);
  const [skill, setSkill] = useState<SkillInfo | null>(null);
  const [rcloneStatus, setRcloneStatus] = useState<RcloneAccountStatus | null>(null);
  // 저장된 구글 계정 변수값 (rclone 상태 진단 전에 즉시 표시)
  const [savedRclone, setSavedRclone] = useState<SavedRcloneAccount | null>(null);
  const [rcloneBusyMsg, setRcloneBusyMsg] = useState<string | null>(null);
  const [rcloneModalOpen, setRcloneModalOpen] = useState(false);
  const [rcloneModalTab, setRcloneModalTab] = useState<"list" | "conf">("list");
  const [rcloneDetails, setRcloneDetails] = useState<RcloneConfigDetails | null>(null);
  const [rcloneEditConf, setRcloneEditConf] = useState("");
  const [rcloneEditEmail, setRcloneEditEmail] = useState("");
  const [rcloneSaving, setRcloneSaving] = useState(false);
  const [armedRcloneDel, setArmedRcloneDel] = useState<string | null>(null);
  const [review, setReview] = useState<ReviewReport | null>(null);
  const [alias, setAlias] = useState("");
  const [promptFile, setPromptFile] = useState("");

  // 유튜브 링크 추가 + 한글 자막 오버레이 HTML 생성 모달
  const [linkModalOpen, setLinkModalOpen] = useState(false);
  const [ytUrl, setYtUrl] = useState("");
  const [ytSrtPath, setYtSrtPath] = useState("");
  const [ytSrtText, setYtSrtText] = useState("");
  const [ytHtmlResult, setYtHtmlResult] = useState<YoutubeHtmlResult | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; row: JobRow } | null>(null);
  // 선택 후 목록을 그 위치까지 스크롤하기 위한 대기 id (팟플 추적 등)
  const [scrollToId, setScrollToId] = useState<number | null>(null);

  const toastSeqRef = useRef(0);
  const searchInputRef = useRef<HTMLInputElement>(null);
  // 자동 팟플 추적 중복 방지 + 진행 중(busy) 가드 (포커스 콜백은 최초 렌더 클로저를 쓰므로 ref 로)
  const lastAutoTrackRef = useRef<string | null>(null);
  const busyRef = useRef(false);
  useEffect(() => {
    busyRef.current = busy;
  }, [busy]);
  const dismissToast = useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);
  const showToast = useCallback((text: string, kind: ToastKind = "info", durationMs = 5500) => {
    const id = ++toastSeqRef.current;
    setToasts((prev) => [...prev.slice(-2), { id, text, kind }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, durationMs);
    return id;
  }, []);

  // 다중 선택: O(1) 조회용 Set + 마지막 항목을 대표(selectedId)로 사용
  const selectedIdSet = useMemo(() => new Set(selectedIds), [selectedIds]);
  const selectedId = selectedIds.length > 0 ? selectedIds[selectedIds.length - 1] : null;
  const selected = useMemo(
    () => rows.find((r) => r.id === selectedId) ?? null,
    [rows, selectedId]
  );
  const selectedRows = useMemo(
    () => rows.filter((r) => selectedIdSet.has(r.id)),
    [rows, selectedIdSet]
  );
  // 목록에서 사라진(삭제·재수집) 항목은 선택 집합에서 자동 제거
  useEffect(() => {
    setSelectedIds((prev) => prev.filter((id) => rows.some((r) => r.id === id)));
  }, [rows]);

  // 창 크기·최대화 상태 복원 + 저장 (다음 실행 때 같은 크기/최대화로 열림)
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    try {
      const win = getCurrentWindow();
      let saved: { w?: number; h?: number; maximized?: boolean } = {};
      try {
        saved = JSON.parse(localStorage.getItem(WINDOW_KEY) ?? "{}");
      } catch {
        saved = {};
      }
      const MIN_LOGICAL_W = 980;
      const MIN_LOGICAL_H = 620;
      const getMinPhysical = async () => {
        const scale = await win.scaleFactor().catch(() => 1);
        return {
          scale,
          minW: Math.round(MIN_LOGICAL_W * scale),
          minH: Math.round(MIN_LOGICAL_H * scale),
        };
      };
      const persist = async () => {
        try {
          if (await win.isMinimized()) return;
          const max = await win.isMaximized();
          setMaximized(max);
          if (max) {
            localStorage.setItem(WINDOW_KEY, JSON.stringify({ ...saved, maximized: true }));
          } else {
            const sz = await win.innerSize();
            const { minW, minH } = await getMinPhysical();
            if (sz.width < minW - 8 || sz.height < minH - 8) return;
            saved = { w: sz.width, h: sz.height, maximized: false };
            localStorage.setItem(WINDOW_KEY, JSON.stringify(saved));
          }
        } catch {
          /* 브라우저 미리보기 환경 */
        }
      };
      void (async () => {
        try {
          await win.setMinSize(new LogicalSize(MIN_LOGICAL_W, MIN_LOGICAL_H)).catch(() => {});
          if (saved.maximized) {
            await win.maximize();
          } else if (saved.w && saved.h) {
            const { scale, minW, minH } = await getMinPhysical();
            const isCorrupted = saved.w < 400 || saved.h < 300;
            const targetW = isCorrupted ? Math.round(1320 * scale) : Math.max(saved.w, minW);
            const targetH = isCorrupted ? Math.round(840 * scale) : Math.max(saved.h, minH);
            await win.setSize(new PhysicalSize(targetW, targetH));
          }
        } catch {
          /* 복원 실패 시 기본 크기 유지 */
        }
        if (disposed) return;
        await persist();
        win
          .onResized(() => void persist())
          .then((u) => {
            unlisten = u;
          })
          .catch(() => {});
      })();
    } catch {
      // 브라우저 미리보기 환경
    }
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const load = useCallback(async () => {
    try {
      setRows(await invoke<JobRow[]>("list_jobs"));
    } catch {
      // 브라우저 단독 실행(vite)에서는 Tauri IPC 가 없으므로 빈 목록 유지.
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // Gemini 사용량(현재/주간) 60초 주기 갱신
  useEffect(() => {
    const poll = async () => {
      try {
        setUsage(await invoke<UsageInfo>("usage_status"));
      } catch {
        // 무시
      }
    };
    void poll();
    const t = window.setInterval(() => void poll(), 60_000);
    return () => window.clearInterval(t);
  }, []);

  // 앱 시작 시 이미 떠 있는 전용 Chrome 에 조용히 붙어 상태를 복원한다 (새로 띄우지 않음).
  useEffect(() => {
    invoke<ChromeStatus>("chrome_status")
      .then(setChrome)
      .catch(() => {});
  }, []);

  // 저장된 구글 계정 변수값을 즉시 표시한다 (rclone 상태 진단을 기다리지 않음).
  useEffect(() => {
    invoke<SavedRcloneAccount>("rclone_saved_account")
      .then(setSavedRclone)
      .catch(() => {});
  }, []);

  // 내장 MCP 서버 상태 조회 + 백그라운드/트레이 변경 이벤트 구독
  const refreshMcpStatus = useCallback(async () => {
    try {
      setMcpStatus(await invoke<McpStatus>("mcp_status"));
    } catch {
      /* 브라우저 미리보기 환경 무시 */
    }
  }, []);

  useEffect(() => {
    void refreshMcpStatus();
    let unlisten: (() => void) | undefined;
    listen<McpStatus>("mcp-status", (e) => setMcpStatus(e.payload))
      .then((u) => {
        unlisten = u;
      })
      .catch(() => {});
    return () => unlisten?.();
  }, [refreshMcpStatus]);

  const toggleMcpServer = useCallback(async () => {
    if (mcpBusy) return;
    if (mcpStatus?.external_owner) {
      showToast(
        `포트 ${mcpStatus.port}에 외부 MCP 서버가 실행 중입니다. [MCP 서버] 설정에서 포트를 변경하세요.`,
        "info"
      );
      setTab("mcp");
      return;
    }
    setMcpBusy(true);
    try {
      const st = await invoke<McpStatus>("mcp_toggle");
      setMcpStatus(st);
      if (st.running) {
        showToast(
          `MCP 서버 켜짐 (${
            st.tailscale_funnel_running
              ? "Tailscale Funnel"
              : st.tunnel_running
                ? "Cloudflare 터널"
                : st.scheme.toUpperCase()
          } :${st.port})`,
          "success"
        );
      } else {
        showToast("MCP 서버가 꺼졌습니다.", "info");
      }
    } catch (e) {
      showToast(`MCP 전환 실패: ${String(e)}`, "error");
      await refreshMcpStatus();
    } finally {
      setMcpBusy(false);
    }
  }, [mcpBusy, mcpStatus?.external_owner, mcpStatus?.port, refreshMcpStatus, showToast]);

  // 링크 모달 / rclone 모달 / 우클릭 메뉴 / 커맨드 팔레트: Esc 로 닫기
  useEffect(() => {
    if (!linkModalOpen && !rcloneModalOpen && !ctxMenu && !cmdOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (ctxMenu) setCtxMenu(null);
      if (linkModalOpen) setLinkModalOpen(false);
      if (rcloneModalOpen) setRcloneModalOpen(false);
      if (cmdOpen) setCmdOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [linkModalOpen, rcloneModalOpen, ctxMenu, cmdOpen]);

  const loadEvents = useCallback(async () => {
    try {
      setEvents(await invoke<EventRow[]>("list_events"));
    } catch {
      // 무시
    }
  }, []);

  // 활동 로그 초기화 (events 테이블 비우기)
  const clearEvents = useCallback(async () => {
    try {
      const n = await invoke<number>("clear_events");
      showToast(n > 0 ? `활동 로그 ${n}건을 초기화했습니다.` : "초기화할 로그가 없습니다.", n > 0 ? "success" : "info");
      await loadEvents();
    } catch (e) {
      showToast(`로그 초기화 실패: ${String(e)}`, "error");
    }
  }, [loadEvents, showToast]);

  useEffect(() => {
    if (tab === "logs") void loadEvents();
  }, [tab, loadEvents]);

  // 백그라운드 수신(구드 워처)이 자막을 가져오면 목록·로그를 새로 고친다.
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    listen("queue-changed", () => {
      void load();
      void loadEvents();
    })
      .then((u) => {
        if (cancelled) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [load, loadEvents]);

  // 필수 외부 도구(rclone·ffmpeg) 자동 다운로드 진행 상황.
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    listen<{ phase: string; message?: string }>("deps-status", (e) => {
      const { phase, message } = e.payload;
      if (!message) return;
      showToast(
        message,
        phase === "failed" ? "error" : phase === "done" ? "success" : "info",
        phase === "start" ? 10000 : 5500
      );
    })
      .then((u) => {
        if (cancelled) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [showToast]);

  const loadAccounts = useCallback(async () => {
    try {
      setAccounts(await invoke<AccountsStatus>("accounts_status"));
    } catch {
      // 무시
    }
  }, []);

  const loadSkill = useCallback(async () => {
    try {
      setSkill(await invoke<SkillInfo>("skill_preview"));
    } catch {
      // 무시
    }
  }, []);

  const loadRcloneStatus = useCallback(async () => {
    try {
      setRcloneStatus(await invoke<RcloneAccountStatus>("rclone_status"));
    } catch (e) {
      showToast(`rclone 상태 확인 실패: ${String(e)}`, "error");
    }
  }, [showToast]);

  const loadRcloneDetails = useCallback(async () => {
    const d = await invoke<RcloneConfigDetails>("rclone_list_details");
    setRcloneDetails(d);
    setRcloneEditConf(d.raw_conf);
    setRcloneEditEmail(d.expected_email);
    setArmedRcloneDel(null);
    return d;
  }, []);

  const setupRclone = useCallback(async () => {
    try {
      await loadRcloneDetails();
      setRcloneModalTab("list");
      setRcloneModalOpen(true);
    } catch (e) {
      showToast(`계정 설정 불러오기 실패: ${String(e)}`, "error");
    }
  }, [loadRcloneDetails, showToast]);

  const selectRcloneRemote = useCallback(
    async (remoteName: string) => {
      setRcloneSaving(true);
      try {
        const msg = await invoke<string>("rclone_select_remote", {
          remoteName,
          expectedEmail: null,
        });
        showToast(msg, "success");
        await loadRcloneDetails();
        await loadRcloneStatus();
      } catch (e) {
        showToast(`계정 전환 실패: ${String(e)}`, "error");
      } finally {
        setRcloneSaving(false);
      }
    },
    [loadRcloneDetails, loadRcloneStatus, showToast]
  );

  const deleteRcloneRemote = useCallback(
    async (remoteName: string) => {
      setRcloneSaving(true);
      try {
        const msg = await invoke<string>("rclone_delete_remote", { remoteName });
        showToast(msg, "info");
        await loadRcloneDetails();
        await loadRcloneStatus();
      } catch (e) {
        showToast(`삭제 실패: ${String(e)}`, "error");
      } finally {
        setRcloneSaving(false);
      }
    },
    [loadRcloneDetails, loadRcloneStatus, showToast]
  );

  const saveRcloneConf = useCallback(async () => {
    setRcloneSaving(true);
    try {
      const msg = await invoke<string>("rclone_save_conf", {
        content: rcloneEditConf,
        activeRemote: null,
        expectedEmail: rcloneEditEmail,
      });
      showToast(msg, "success");
      await loadRcloneDetails();
      await loadRcloneStatus();
    } catch (e) {
      showToast(`환경파일 저장 실패: ${String(e)}`, "error");
    } finally {
      setRcloneSaving(false);
    }
  }, [loadRcloneDetails, loadRcloneStatus, rcloneEditConf, rcloneEditEmail, showToast]);

  // rclone 진행 단계 백엔드 이벤트 수신 (브라우저 승인 후 동기화 단계 안내)
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen<string>("rclone-step", (event) => {
      setRcloneBusyMsg(event.payload);
    })
      .then((u) => {
        unlisten = u;
      })
      .catch(() => {});
    return () => unlisten?.();
  }, []);

  // 새 구글 계정 간편 등록: 브라우저 인증 페이지만 뜨고, 토큰은 앱이 자동으로 받아 remote 생성 + 수신 계정 지정
  const addRcloneAccount = useCallback(async () => {
    setRcloneBusyMsg("브라우저 인증 대기 중…");
    showToast("브라우저가 열리면 새 구글 계정으로 로그인하세요…", "info");
    try {
      const msg = await invoke<string>("rclone_add_account");
      showToast(msg, "success");
    } catch (e) {
      showToast(`새 계정 등록 실패: ${String(e)}`, "error");
    } finally {
      setRcloneBusyMsg(null);
      await loadRcloneStatus();
      if (rcloneModalOpen) {
        await loadRcloneDetails().catch(() => {});
      }
    }
  }, [loadRcloneDetails, loadRcloneStatus, rcloneModalOpen, showToast]);

  useEffect(() => {
    if (tab === "accounts") {
      void loadAccounts();
      void loadSkill();
      void loadRcloneStatus();
    }
  }, [tab, loadAccounts, loadSkill, loadRcloneStatus]);

  const sweep = useCallback(async () => {
    try {
      const s = await invoke<SweepSummary>("sweep_cache");
      showToast(`캐시 정리 완료 — 검사 ${s.scanned} · 삭제 ${s.deleted} · 유지 ${s.kept}`, "success");
    } catch (e) {
      showToast(`캐시 정리 실패: ${String(e)}`, "error");
    }
  }, [showToast]);

  const clearCompleted = useCallback(async () => {
    try {
      const removed = await invoke<number>("clear_completed_jobs");
      if (removed === 0) {
        showToast("정리할 완료/취소/건너뜀 작업이 없습니다.", "info");
      } else {
        showToast(`완료큐 정리 완료 — ${removed}개 항목을 목록에서 제거했습니다.`, "success");
      }
      await load();
      if (tab === "logs") await loadEvents();
    } catch (e) {
      showToast(`완료큐 정리 실패: ${String(e)}`, "error");
    }
  }, [load, loadEvents, showToast, tab]);

  // 음성/대사 없음 등으로 자막이 안 나온 작업을 빈 .srt 로 완료 처리
  const finishEmpty = useCallback(
    async (jobIds?: number[]) => {
      const ids = jobIds && jobIds.length > 0 ? jobIds : selectedIds;
      if (ids.length === 0) return;
      let done = 0;
      for (const id of ids) {
        try {
          await invoke<string>("finish_empty", { jobId: id });
          done += 1;
        } catch (e) {
          showToast(`#${id} 빈 자막 처리 실패: ${String(e)}`, "error");
        }
      }
      if (done > 0) showToast(`빈 자막으로 완료 처리했습니다 (${done}건).`, "success");
      await load();
    },
    [selectedIds, load, showToast]
  );

  // Gemini 대화 내역 즉시 삭제 (수동)
  const deleteChat = useCallback(
    async (jobId: number) => {
      try {
        await invoke("delete_chat_cmd", { jobId });
        showToast("Gemini 대화 내역을 삭제했습니다.", "success");
        await load();
      } catch (e) {
        showToast(`대화 삭제 실패: ${String(e)}`, "error");
      }
    },
    [load, showToast]
  );

  // Gemini 대화 일괄 정리 (사이드바 제목 키워드 매칭 · 되돌릴 수 없음 → 2단계 확인)
  const [purgeKeyword, setPurgeKeyword] = useState("자막, SRT");
  const [purgeArmed, setPurgeArmed] = useState(false);
  useEffect(() => {
    if (!purgeArmed) return;
    const t = window.setTimeout(() => setPurgeArmed(false), 4000);
    return () => window.clearTimeout(t);
  }, [purgeArmed]);
  const purgeChats = useCallback(async () => {
    const kws = purgeKeyword.split(",").map((k) => k.trim()).filter(Boolean);
    setBusy(true);
    try {
      const n = await invoke<number>("purge_chats_cmd", { keywords: kws });
      showToast(`Gemini 대화 ${n}건을 삭제했습니다.`, "success");
    } catch (e) {
      showToast(`대화 일괄 삭제 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [purgeKeyword, showToast]);

  // CUA Driver (cua-driver.exe) 설치 상태 및 자동 설치
  const [cuaInfo, setCuaInfo] = useState<{ installed: boolean; path: string } | null>(null);
  const [cuaInstalling, setCuaInstalling] = useState(false);
  const refreshCuaStatus = useCallback(async () => {
    try {
      const info = await invoke<{ installed: boolean; path: string }>("mcp_cua_status");
      setCuaInfo(info);
    } catch {
      /* 무시 */
    }
  }, []);
  useEffect(() => {
    if (tab === "tools") {
      void refreshCuaStatus();
    }
  }, [tab, refreshCuaStatus]);
  const installCuaDriver = useCallback(async () => {
    setCuaInstalling(true);
    showToast("CUA 드라이버 자동 설치를 시작합니다… (최대 1~2분 소요)", "info", 10000);
    try {
      const info = await invoke<{ installed: boolean; path: string }>("mcp_install_cua_driver");
      setCuaInfo(info);
      await refreshMcpStatus();
      showToast(`CUA 드라이버 설치 완료: ${info.path}`, "success", 6000);
    } catch (e) {
      showToast(`CUA 드라이버 설치 실패: ${String(e)}`, "error", 8000);
    } finally {
      setCuaInstalling(false);
    }
  }, [refreshMcpStatus, showToast]);

  const deleteSelected = useCallback(
    async (jobIds?: number[]) => {
      const ids = jobIds && jobIds.length > 0 ? jobIds : selectedIds;
      if (ids.length === 0) return;
      let removed = 0;
      for (const id of ids) {
        try {
          const ok = await invoke<boolean>("delete_job", { jobId: id });
          if (ok) removed += 1;
        } catch (e) {
          showToast(`작업 #${id} 제거 실패: ${String(e)}`, "error");
        }
      }
      setSelectedIds((prev) => prev.filter((i) => !ids.includes(i)));
      if (removed > 0) {
        showToast(
          removed === 1 ? `작업 #${ids[0]}을(를) 큐에서 제거했습니다.` : `${removed}개 작업을 큐에서 제거했습니다.`,
          "info"
        );
      }
      await load();
    },
    [selectedIds, load, showToast]
  );

  const openInExplorer = useCallback(
    async (path: string) => {
      try {
        await invoke("open_in_explorer", { path });
      } catch (e) {
        showToast(`탐색기 열기 실패: ${String(e)}`, "error");
      }
    },
    [showToast]
  );

  const playMedia = useCallback(
    async (path: string) => {
      try {
        await invoke("play_media", { path });
      } catch (e) {
        showToast(`재생 실패: ${String(e)}`, "error");
      }
    },
    [showToast]
  );

  // 선택된 항목(다중 선택 포함) 중 로컬 미디어를 전부 기본 플레이어로 재생한다.
  const playSelected = useCallback(() => {
    const targets = selectedRows.filter((r) => !r.path.startsWith("http"));
    if (targets.length === 0) {
      showToast("재생할 로컬 파일이 없습니다.", "info");
      return;
    }
    showToast(`▶ ${targets.length}개 파일 재생`, "info");
    for (const t of targets) void playMedia(t.path);
  }, [selectedRows, playMedia, showToast]);

  // 🎬 팟플레이어에서 지금 재생 중인 파일을 찾아 작업 큐에 추가하고 선택한다.
  //   manual=true: 버튼 클릭(실패 사유까지 토스트) / false: 창 포커스 복귀 시 자동(조용히, 같은 파일 반복 무시)
  const trackPotplayer = useCallback(
    async (manual = true) => {
      if (!manual && busyRef.current) return;
      if (manual) setBusy(true);
      try {
        const path = await invoke<string>("potplayer_current");
        const key = path.toLowerCase();
        if (!manual && lastAutoTrackRef.current === key) return;
        await invoke("ingest_paths", { input: [path] });
        const all = await invoke<JobRow[]>("list_jobs");
        setRows(all);
        const hit = all.find((r) => r.path.toLowerCase() === key);
        const name = path.split(/[\\/]/).pop() || path;
        if (manual || hit) {
          setTab("queue");
          setFilter("all");
          setSearch("");
        }
        lastAutoTrackRef.current = key;
        if (hit) {
          setSelectedIds([hit.id]);
          setScrollToId(hit.id); // 클릭한 것처럼 목록에서 하이라이트 + 스크롤
          showToast(`🎬 팟플 재생 파일: ${name}${manual ? " — [자막 만들기] 를 누르세요" : ""}`, "success");
        } else if (manual) {
          showToast(`🎬 팟플 재생 파일을 큐에 추가했습니다: ${name}`, "success");
        }
      } catch (e) {
        if (manual) showToast(`팟플 추적 실패: ${String(e)}`, "error");
      } finally {
        if (manual) setBusy(false);
      }
    },
    [showToast]
  );

  // 팟플 추적 토글 (켜면 포커스 복귀 때마다 자동 추적)
  const [potTrack, setPotTrack] = useState<boolean>(() => {
    try {
      return localStorage.getItem("nyangsub.potTrack") !== "off";
    } catch {
      return true;
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem("nyangsub.potTrack", potTrack ? "on" : "off");
    } catch {
      /* localStorage 불가 환경 무시 */
    }
  }, [potTrack]);

  const togglePotTrack = useCallback(() => {
    const next = !potTrack;
    setPotTrack(next);
    showToast(next ? "🎬 팟플 추적 켜짐 — 팟플에서 돌아오면 자동으로 하이라이트" : "팟플 추적 꺼짐", "info");
    if (next) void trackPotplayer(true);
  }, [potTrack, trackPotplayer, showToast]);

  // 팟플에서 재생하다 냥자막으로 돌아오면(창 포커스) 재생 중인 파일을 자동으로 하이라이트한다.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    try {
      getCurrentWindow()
        .onFocusChanged(({ payload: focused }) => {
          if (focused && potTrack) void trackPotplayer(false);
        })
        .then((u) => {
          unlisten = u;
        })
        .catch(() => {});
    } catch {
      // 브라우저 미리보기 환경
    }
    return () => unlisten?.();
  }, [trackPotplayer, potTrack]);

  const copyText = useCallback(
    async (text: string, label: string) => {
      try {
        await navigator.clipboard.writeText(text);
        showToast(`${label} 복사됨`, "success");
      } catch (e) {
        showToast(`복사 실패: ${String(e)}`, "error");
      }
    },
    [showToast]
  );

  const ingest = useCallback(
    async (paths: string[]) => {
      if (paths.length === 0) return;
      const label = paths.length === 1 ? paths[0].split(/[\\/]/).pop() || paths[0] : `${paths.length}개 경로`;
      setBusy(true);
      const progressId = showToast(`📥 파일 추가 중… (${label})`, "info", 600000);
      try {
        const summary = await invoke<IngestSummary>("ingest_paths", { input: paths });
        if (summary.scanned === 0) {
          showToast("미디어 파일을 찾지 못했습니다. mp4·mkv·mp3 등 미디어 파일이나 폴더를 놓아주세요.", "info");
          return;
        }
        showToast(
          `수집 완료 — 추가 ${summary.added} · 중복 ${summary.skipped} · 오류 ${summary.errors.length}`,
          summary.errors.length > 0 ? "info" : "success"
        );
        if (summary.errors.length > 0) console.warn("수집 오류", summary.errors);
        await load();
      } catch (e) {
        showToast(`수집 실패: ${String(e)}`, "error");
      } finally {
        // 수집(등록)이 끝나면 진행 토스트는 즉시 걷는다 (옛 TTL 만료까지 남지 않게).
        dismissToast(progressId);
        setBusy(false);
      }
    },
    [load, showToast, dismissToast]
  );

  const [personaDroppedFiles, setPersonaDroppedFiles] = useState<string[]>([]);
  const tabRef = useRef<NavTab>(tab);
  useEffect(() => {
    tabRef.current = tab;
  }, [tab]);

  // 탐색기 드래그&드롭 (페르소나 탭이면 이미지 첨부로, 그 외엔 자막 작업 큐로 라우팅)
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === "enter" || event.payload.type === "over") {
          setDragging(true);
        } else if (event.payload.type === "leave") {
          setDragging(false);
        } else if (event.payload.type === "drop") {
          setDragging(false);
          if (tabRef.current === "persona") {
            setPersonaDroppedFiles(event.payload.paths);
          } else {
            void ingest(event.payload.paths);
          }
        }
      })
      .then((u) => {
        unlisten = u;
      })
      .catch(() => {});
    return () => unlisten?.();
  }, [ingest]);

  // 예약 리마인더(pc_notify) 전역 수신 → 어느 탭에 있어도 알림 토스트 표시
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen<{ title?: string; message?: string }>("persona-reminder", (ev) => {
      const t = ev.payload.title || "페르소나 알림";
      const m = ev.payload.message || "";
      if (m) showToast(`🔔 ${t}: ${m}`, "success", 9000);
    })
      .then((u) => {
        unlisten = u;
      })
      .catch(() => {});
    return () => unlisten?.();
  }, [showToast]);

  // 전역 키보드 단축키 (Ctrl+K 팔레트, F5 새로고침, Delete 선택 항목 제거, Ctrl+A 전체선택, Esc 전체해제)
  const tableRowsRef = useRef<{ original: JobRow }[]>([]);
  const onGlobalKey = useCallback(
    (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCmdQuery("");
        setCmdIdx(0);
        setCmdOpen((v) => !v);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "w") {
        e.preventDefault();
        try {
          void getCurrentWindow().close();
        } catch {}
        return;
      }
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.key === "F5") {
        e.preventDefault();
        void load();
        if (tab === "logs") void loadEvents();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a" && tab === "queue") {
        e.preventDefault();
        setSelectedIds(tableRowsRef.current.map((r) => r.original.id));
      } else if (e.key === "Escape" && tab === "queue" && !cmdOpen && !linkModalOpen && !ctxMenu) {
        setSelectedIds([]);
      } else if (e.key === "Delete" && tab === "queue" && selectedIds.length > 0) {
        e.preventDefault();
        void deleteSelected();
      }
    },
    [cmdOpen, ctxMenu, deleteSelected, linkModalOpen, load, loadEvents, selectedIds, tab]
  );
  useEffect(() => {
    window.addEventListener("keydown", onGlobalKey);
    return () => window.removeEventListener("keydown", onGlobalKey);
  }, [onGlobalKey]);

  const prepare = useCallback(async () => {
    setBusy(true);
    try {
      const s = await invoke<PrepareSummary>("prepare_jobs");
      showToast(
        `음원추출 완료 — 추출 ${s.extracted} · 재사용 ${s.reused_parts} · 차단 ${s.blocked} · 실패 ${s.failed}`,
        s.failed > 0 ? "error" : "success"
      );
      await load();
    } catch (e) {
      showToast(`음원추출 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [load, showToast]);

  const verifySkill = useCallback(async () => {
    try {
      const r = await invoke<SkillVerify>("verify_skill");
      showToast(
        `스킬 확인: ${r.found ? "/srt 발견" : "/srt 없음"} · 자동완성 ${r.items.length}개`,
        r.found ? "success" : "error"
      );
    } catch (e) {
      showToast(`스킬 확인 실패: ${String(e)}`, "error");
    }
  }, [showToast]);

  // 로컬 srt.txt 와 Gemini 스킬을 대조해 최신 쪽으로 동기화 (해시/수정시각으로 방향 판정)
  const syncSkill = useCallback(async () => {
    setBusy(true);
    try {
      const msg = await invoke<string>("skill_sync_cmd");
      showToast(msg, msg.startsWith("스킬 동기화 실패") ? "error" : "success");
      await loadSkill();
      await load();
    } catch (e) {
      showToast(`스킬 동기화 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [load, loadSkill, showToast]);

  const markInstalled = useCallback(async () => {
    if (!skill) return;
    try {
      await invoke("mark_skill_installed", { hash: skill.hash });
      await loadSkill();
      showToast("스킬 설치본 해시를 기록했습니다.", "success");
    } catch (e) {
      showToast(`설치 표시 실패: ${String(e)}`, "error");
    }
  }, [skill, loadSkill, showToast]);

  const copySkill = useCallback(async () => {
    if (!skill) return;
    const text = `이름\n${skill.name}\n\n설명\n${skill.description}\n\n요청사항\n${skill.instructions}`;
    await copyText(text, "스킬 3필드");
  }, [skill, copyText]);

  const scanModels = useCallback(async () => {
    try {
      const r = await invoke<ModelScanResult>("scan_models");
      showToast(
        `Gemini 모델 조회: ${r.items.length}개 · 선택 ${r.chosen?.label ?? "없음"}${r.verified ? " · 적용됨" : ""}`,
        "success"
      );
      await loadAccounts();
    } catch (e) {
      showToast(`Gemini 모델 조회 실패: ${String(e)}`, "error");
    }
  }, [loadAccounts, showToast]);

  const applyStrategy = useCallback(
    async (strategy: string, prefer: string | null) => {
      try {
        await invoke("set_model_pref", { strategy, prefer });
        await loadAccounts();
        showToast("모델 전략이 저장되었습니다.", "success");
      } catch (e) {
        showToast(`모델 전략 저장 실패: ${String(e)}`, "error");
      }
    },
    [loadAccounts, showToast]
  );

  const clearBlock = useCallback(
    async (accountId: number) => {
      try {
        await invoke("clear_account_block", { accountId });
        await loadAccounts();
        showToast("계정 차단이 해제되었습니다.", "success");
      } catch (e) {
        showToast(`차단 해제 실패: ${String(e)}`, "error");
      }
    },
    [loadAccounts, showToast]
  );

  const openChrome = useCallback(
    async (visible: boolean) => {
      try {
        const s = await invoke<ChromeStatus>("chrome_launch", { visible });
        setChrome(s);
        showToast(
          `Chrome ${s.running ? "실행 중" : "중지"} · 로그인: ${s.login}${visible ? " · 창 표시" : " · 숨김"}`,
          "success"
        );
      } catch (e) {
        showToast(`Chrome 실행 실패: ${String(e)}`, "error");
      }
    },
    [showToast]
  );

  // 페르소나 채팅이 전용 Chrome을 잠수함으로 자동 기동한 뒤 헤더 칩 갱신용
  const refreshChrome = useCallback(() => {
    invoke<ChromeStatus>("chrome_status")
      .then(setChrome)
      .catch(() => {});
  }, []);

  // Chrome 창 표시 모드: 보이기 / 숨기기 / 잠수함(Alt+Tab·작업 표시줄에서도 제외)
  const [chromeMode, setChromeMode] = useState<ChromeMode>("shown");
  // 자막 수신 후 Gemini 대화 자동 삭제 (설정에 저장, 기본 켜짐)
  const [autoDelChat, setAutoDelChat] = useState(true);
  useEffect(() => {
    invoke<string>("chrome_visibility_get")
      .then((m) => setChromeMode(m as ChromeMode))
      .catch(() => {});
    invoke<boolean>("auto_delete_chat_get")
      .then(setAutoDelChat)
      .catch(() => {});
  }, []);

  const toggleAutoDelChat = useCallback(async () => {
    try {
      const next = await invoke<boolean>("auto_delete_chat_set", { on: !autoDelChat });
      setAutoDelChat(next);
      showToast(`자막 수신 후 대화 자동 삭제: ${next ? "켜짐" : "꺼짐"}`, "success");
    } catch (e) {
      showToast(`설정 변경 실패: ${String(e)}`, "error");
    }
  }, [autoDelChat, showToast]);

  // 현재 Chrome 창 모드 (실행 중이면 세션 상태, 아니면 저장된 설정)
  const chromeModeNow: ChromeMode = chrome?.running
    ? ((chrome.mode as ChromeMode | undefined) ?? (chrome.visible ? "shown" : "hidden"))
    : chromeMode;
  // [로그인 열기] 등으로 창만 임시 표시된 상태인지 여부 (기본 설정 chromeMode 는 그대로 유지)
  const chromeTempOverride = Boolean(chrome?.running && chromeModeNow !== chromeMode);

  // 기본 설정 3단 순환: 보이기 → 숨기기 → 잠수함(Alt+Tab에서도 안 잡힘) → 보이기
  const toggleVisible = useCallback(async () => {
    const next: ChromeMode = chromeMode === "shown" ? "hidden" : chromeMode === "hidden" ? "submarine" : "shown";
    try {
      const applied = await invoke<string>("chrome_visibility_set", { mode: next });
      setChromeMode(applied as ChromeMode);
      if (chrome?.running) {
        // 상태 갱신 실패는 모드 저장 성공과 무관하므로 조용히 무시한다 (끊긴 CDP로 인한 10053 오탐 방지).
        try {
          setChrome(await invoke<ChromeStatus>("chrome_status"));
        } catch {}
      }
      showToast(
        `Chrome 기본 모드: ${CHROME_MODE_LABEL[applied as ChromeMode] ?? applied}${
          applied === "submarine" ? " (Alt+Tab·작업 표시줄에서 숨김)" : ""
        }`,
        "success"
      );
    } catch (e) {
      showToast(`창 모드 전환 실패: ${String(e)}`, "error");
    }
  }, [chromeMode, chrome?.running, showToast]);

  // 로그인 열기로 임시 표시 중인 창을 저장된 기본 설정(예: 잠수함)으로 즉시 복귀
  const restoreChromeMode = useCallback(async () => {
    try {
      const applied = await invoke<string>("chrome_visibility_set", { mode: chromeMode });
      setChromeMode(applied as ChromeMode);
      if (chrome?.running) {
        try {
          setChrome(await invoke<ChromeStatus>("chrome_status"));
        } catch {}
      }
      showToast(`Chrome 창을 기본 모드(${CHROME_MODE_LABEL[chromeMode]})로 복귀했습니다.`, "success");
    } catch (e) {
      showToast(`기본 모드 복귀 실패: ${String(e)}`, "error");
    }
  }, [chromeMode, chrome?.running, showToast]);

  const closeChrome = useCallback(async () => {
    try {
      await invoke("chrome_close");
      setChrome(null);
      showToast("Chrome을 종료했습니다.", "info");
    } catch (e) {
      showToast(`Chrome 종료 실패: ${String(e)}`, "error");
    }
  }, [showToast]);

  const harvest = useCallback(async () => {
    setBusy(true);
    // 누르는 즉시 진행 안내 토스트를 띄운다 (브라우저 수확은 수십 초 걸릴 수 있음).
    showToast("브라우저를 열어 자막을 체크합니다…", "info", 8000);
    try {
      const h = await invoke<HarvestSummary>("harvest_now");
      showToast(
        `수신 확인 — 대상 ${h.checked} · 완료 ${h.harvested} · 대기 ${h.pending} · 실패 ${h.failed}${h.message ? ` · ${h.message}` : ""}`,
        h.harvested > 0 ? "success" : "info"
      );
      await load();
    } catch (e) {
      showToast(`수신 확인 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [load, showToast]);

  const dispatch = useCallback(async (override?: JobRow[]) => {
    // 다중 선택 시 선택된 모든 작업을 순서대로 처리한다.
    // override(우클릭 메뉴 등)가 주어지면 그 항목만 처리한다.
    // 누르는 즉시 '작업중'으로 올리고, MP3 가 없으면 이 작업만 먼저 추출한 뒤 전송한다.
    const targets =
      override && override.length > 0
        ? override
        : selectedRows.length > 0
          ? selectedRows
          : selected
            ? [selected]
            : [];
    if (targets.length === 0) return;
    // 이미 전송·완료된 작업은 다시 보내지 않는다 (자막 수신은 별도 단계).
    const workable = targets.filter((t) => t.state !== "sent" && t.state !== "harvested");
    if (workable.length === 0) {
      showToast("선택한 작업은 이미 전송·완료 상태입니다.", "info");
      return;
    }
    setBusy(true);
    try {
      // 일단 전부 '작업중'으로 올린다 (성공/실패와 무관하게 표시가 남도록).
      await invoke("mark_running", { jobIds: workable.map((t) => t.id) });
    } catch {
      /* 상태 표시 실패는 작업을 막지 않는다 */
    }
    await load();
    let ok = 0;
    const failed: string[] = [];
    for (const t of workable) {
      try {
        // 어떤 상태에서 시작해도 '작업중(planned) → extracted' 로 정규화한 뒤 전송한다.
        // (이미 MP3 가 있으면 prepare 단계가 재사용한다)
        showToast(`작업 중… (${t.file_name})`, "info", 600000);
        await invoke<PrepareSummary>("prepare_job", { jobId: t.id });
        const r = await invoke<DispatchResult>("spark_dispatch", { jobId: t.id });
        ok += 1;
        if (workable.length > 1) {
          showToast(`자막 만들기 진행… ${ok}/${workable.length} (${t.file_name})`, "info", 600000);
        } else {
          showToast(`자막 만들기 완료 — ${r.files}개 파일 · ${r.message}`, "success");
        }
      } catch (e) {
        failed.push(`#${t.id}: ${String(e)}`);
        if (workable.length === 1) showToast(`자막 만들기 실패: ${String(e)}`, "error");
      } finally {
        // 진행 상태(작업중/전송중/재시도 등)를 매 건마다 화면에 반영
        await load();
      }
    }
    if (workable.length > 1) {
      showToast(
        failed.length === 0
          ? `자막 만들기 완료 — ${ok}개 작업`
          : `자막 만들기 ${ok}건 완료 · ${failed.length}건 실패 (${failed[0]})`,
        failed.length === 0 ? "success" : "error"
      );
    }
    setBusy(false);
    await load();
    await loadEvents();
  }, [selectedRows, selected, load, loadEvents, showToast]);

  const reviewSubtitle = useCallback(
    async (target?: JobRow | null) => {
      // target 이 주어지면 그 1건, 아니면 선택된 모든 항목을 순서대로 검수한다.
      const items = target ? [target] : selectedRows;
      const valid = items.filter((i) => i.existing_srt);
      if (valid.length === 0) {
        showToast("검수할 자막이 없습니다. 원본 옆에 .ko.srt 를 먼저 배치하세요.", "error");
        return;
      }
      setBusy(true);
      let done = 0;
      const failed: string[] = [];
      for (const item of valid) {
        const srt = item.existing_srt;
        if (!srt) continue;
        try {
          const r = await invoke<ReviewReport>("review_srt_cmd", {
            srtPath: srt,
            media: item.path,
          });
          setReview(r);
          done += 1;
          if (valid.length === 1) {
            showToast(
              `검수 완료 — 판정 ${r.verdict} · 커버리지 ${r.coverage_pct}% · 자막 ${r.cues}개 · 공백 ${r.speech_gaps.length}곳`,
              "success"
            );
          } else {
            showToast(`검수 중… ${done}/${valid.length} (${item.file_name})`, "info", 600000);
          }
        } catch (e) {
          failed.push(`#${item.id}: ${String(e)}`);
        }
      }
      setBusy(false);
      if (valid.length > 1) {
        showToast(
          failed.length === 0
            ? `검수 완료 — ${done}개 작업`
            : `검수 ${done}건 완료 · ${failed.length}건 실패 (${failed[0]})`,
          failed.length === 0 ? "success" : "error"
        );
      }
    },
    [selectedRows, showToast]
  );

  const askGemini = useCallback(async () => {
    if (!promptFile.trim()) {
      showToast("프롬프트 .txt 경로를 입력하세요.", "error");
      return;
    }
    setBusy(true);
    try {
      const out = await invoke<string>("ask_file_cmd", { promptFile: promptFile.trim() });
      showToast(`Gemini 상의 완료 — 저장: ${out}`, "success");
    } catch (e) {
      showToast(`Gemini 상의 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [promptFile, showToast]);

  const updateSkillRemote = useCallback(async () => {
    setBusy(true);
    try {
      showToast(await invoke<string>("skill_update_cmd"), "success");
      await loadSkill();
    } catch (e) {
      showToast(`스킬 원격 갱신 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [loadSkill, showToast]);

  const fetchLatest = useCallback(async () => {
    if (!alias.trim()) {
      showToast("가명 stem(spark.xx.yyy...)을 입력하세요.", "error");
      return;
    }
    setBusy(true);
    try {
      showToast(await invoke<string>("fetch_latest_cmd", { alias: alias.trim() }), "success");
      await load();
    } catch (e) {
      showToast(`직접 수신 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [alias, load, showToast]);

  const reconcile = useCallback(async () => {
    try {
      await invoke("reconcile_now");
      await load();
      showToast("이어하기 재연결이 완료되었습니다.", "success");
    } catch (e) {
      showToast(`재연결 실패: ${String(e)}`, "error");
    }
  }, [load, showToast]);

  const pickFolder = useCallback(async () => {
    const sel = await open({ directory: true, multiple: true, title: "자막을 만들 폴더 선택" });
    if (!sel) return;
    await ingest(Array.isArray(sel) ? sel : [sel]);
  }, [ingest]);

  const pickFiles = useCallback(async () => {
    const sel = await open({
      multiple: true,
      title: "미디어 파일 선택",
      filters: [{ name: "미디어", extensions: MEDIA_EXTENSIONS }],
    });
    if (!sel) return;
    await ingest(Array.isArray(sel) ? sel : [sel]);
  }, [ingest]);

  const pickPromptFile = useCallback(async () => {
    const sel = await open({
      multiple: false,
      title: "프롬프트 텍스트 파일 선택",
      filters: [{ name: "텍스트", extensions: ["txt", "md"] }],
    });
    if (typeof sel === "string") setPromptFile(sel);
  }, []);

  const pickSrtFile = useCallback(async () => {
    const sel = await open({
      multiple: false,
      title: "자막 파일(.srt / .vtt) 선택",
      filters: [{ name: "자막", extensions: ["srt", "vtt"] }],
    });
    if (typeof sel === "string") setYtSrtPath(sel);
  }, []);

  const openLinkModal = useCallback((prefillSrt?: string | null, prefillUrl?: string | null) => {
    setYtSrtPath(prefillSrt ?? "");
    setYtUrl(prefillUrl ?? "");
    setYtSrtText("");
    setYtHtmlResult(null);
    setLinkModalOpen(true);
  }, []);

  const addYoutubeLinkToQueue = useCallback(async () => {
    if (!ytUrl.trim()) {
      showToast("유튜브 링크 또는 11자리 영상 ID를 입력하세요.", "error");
      return;
    }
    setBusy(true);
    try {
      const r = await invoke<YoutubeJobAdded>("add_youtube_link", { url: ytUrl.trim() });
      showToast(
        r.added
          ? `유튜브 링크 등록 완료 — ${r.title}`
          : `이미 작업 큐에 등록된 링크입니다 (${r.video_id})`,
        r.added ? "success" : "info"
      );
      await load();
      setLinkModalOpen(false);
    } catch (e) {
      showToast(`링크 등록 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [ytUrl, load, showToast]);

  const generateYoutubeHtml = useCallback(async () => {
    if (!ytUrl.trim()) {
      showToast("유튜브 링크 또는 11자리 영상 ID를 입력하세요.", "error");
      return;
    }
    setBusy(true);
    try {
      const res = await invoke<YoutubeHtmlResult>("generate_youtube_html", {
        url: ytUrl.trim(),
        srtPath: ytSrtPath.trim() || null,
        srtText: ytSrtText.trim() || null,
        title: null,
      });
      setYtHtmlResult(res);
      showToast(`오버레이 HTML 생성 완료 — 자막 ${res.cue_count}큐 (${res.title})`, "success");
    } catch (e) {
      showToast(`HTML 생성 실패: ${String(e)}`, "error");
    } finally {
      setBusy(false);
    }
  }, [ytUrl, ytSrtPath, ytSrtText, showToast]);

  // 대화 URL(자막대기 상태에서 현재 상황 확인)을 기본 브라우저로 연다.
  const openUrl = useCallback(
    async (url: string) => {
      try {
        await invoke("open_url", { url });
      } catch (e) {
        showToast(`브라우저 열기 실패: ${String(e)}`, "error");
      }
    },
    [showToast]
  );

  // 오버레이 HTML 을 임시 로컬 웹서버(5포트 시도)로 띄워 브라우저에서 연다.
  // (file:// 로 열면 YouTube IFrame 이 오리진을 거부해 에러 153 이 난다)
  const openOverlayPreview = useCallback(
    async (path: string, quiet = false): Promise<boolean> => {
      try {
        const url = await invoke<string>("open_overlay_preview", { path });
        if (!quiet) showToast(`미리보기 서버 열림: ${url}`, "info");
        return true;
      } catch (e) {
        if (!quiet) showToast(`미리보기 실패: ${String(e)}`, "error");
        return false;
      }
    },
    [showToast]
  );

  // 통계 계산
  const stats = useMemo(() => {
    let done = 0;
    let harvested = 0;
    let issue = 0;
    let active = 0;
    let sent = 0;
    let running = 0;
    for (const r of rows) {
      if (r.state === "harvested") harvested++;
      if (r.state === "sent") sent++;
      if (IN_PROGRESS_STATES.has(r.state)) running++;
      if (COMPLETED_STATES.has(r.state)) done++;
      else if (ISSUE_STATES.has(r.state)) issue++;
      else active++;
    }
    return { total: rows.length, active, running, done, harvested, issue, sent };
  }, [rows]);

  const deferredSearch = useDeferredValue(search);
  const filteredRows = useMemo(() => {
    const q = deferredSearch.trim().toLowerCase();
    return rows.filter((r) => {
      if (filter === "done" && !COMPLETED_STATES.has(r.state)) return false;
      if (filter === "issue" && !ISSUE_STATES.has(r.state)) return false;
      if (filter === "active" && (COMPLETED_STATES.has(r.state) || ISSUE_STATES.has(r.state))) return false;
      if (filter === "running" && !IN_PROGRESS_STATES.has(r.state)) return false;
      if (q && !r.file_name.toLowerCase().includes(q) && !r.path.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [rows, filter, deferredSearch]);

  const completedRows = useMemo(() => rows.filter((r) => r.state === "harvested"), [rows]);

  const columns = useMemo(
    () => [
      columnHelper.accessor("id", { header: "#", cell: (c) => <span className="num">{c.getValue()}</span> }),
      columnHelper.accessor("file_name", {
        header: "파일명",
        cell: (c) => <span className="file-name-cell" title={c.row.original.path}>{c.getValue()}</span>,
      }),
      columnHelper.accessor("duration", {
        header: "길이",
        cell: (c) => <span className="num">{fmtDuration(c.getValue())}</span>,
      }),
      columnHelper.accessor("existing_srt", {
        header: "자막",
        cell: (c) => (c.getValue() ? <span className="srt-badge">SRT</span> : <span className="srt-none">—</span>),
      }),
      columnHelper.accessor("state", {
        header: "상태",
        cell: (c) => (
          <span className={`chip chip-${c.getValue()}`}>
            {STATE_LABEL[c.getValue()] ?? c.getValue()}
          </span>
        ),
      }),
      columnHelper.accessor("progress", { header: "분할", cell: (c) => c.getValue() || "—" }),
      columnHelper.accessor("message", {
        header: "메시지",
        cell: (c) => <span title={c.getValue() ?? ""}>{c.getValue() ?? ""}</span>,
      }),
    ],
    []
  );

  const table = useReactTable({
    data: filteredRows,
    columns,
    state: { sorting },
    onSortingChange: setSorting,
    getCoreRowModel: getCoreRowModel(),
    getSortedRowModel: getSortedRowModel(),
  });

  const tableRows = table.getRowModel().rows;
  tableRowsRef.current = tableRows;
  const parentRef = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: tableRows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => 42,
    overscan: 12,
  });

  // 선택 대기 id 가 있으면 그 행이 보이도록 스크롤한다 (가상 목록 대응)
  useEffect(() => {
    if (scrollToId == null) return;
    const idx = tableRows.findIndex((r) => r.original.id === scrollToId);
    if (idx >= 0) {
      virtualizer.scrollToIndex(idx, { align: "center" });
      setScrollToId(null);
    }
  }, [scrollToId, tableRows, virtualizer]);

  const headGroups = table.getHeaderGroups();

  // 탐색기식 키보드 탐색 + korea.srt.py 기준 주요 기능 단축키
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (cmdOpen || linkModalOpen || ctxMenu) return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;

      const kl = e.key.toLowerCase();

      // 숫자 1~9: 좌측 탭 빠른 전환 (9=페르소나 채팅)
      if (e.key >= "0" && e.key <= "9") {
        e.preventDefault();
        const map: Record<string, () => void> = {
          "1": () => { setTab("queue"); setFilter("all"); },
          "2": () => { setTab("queue"); setFilter("running"); },
          "3": () => setTab("inbox"),
          "4": () => setTab("accounts"),
          "5": () => setTab("tools"),
          "6": () => setTab("mcp"),
          "7": () => setTab("logs"),
          "8": () => setTab("guide"),
          "9": () => setTab("persona"),
          "0": () => setTab("room"),
        };
        map[e.key]?.();
        return;
      }

      // 전역 단일 키 단축키 (korea.srt.py 탐색기/메뉴 참조)
      if (kl === "c" && tab === "queue") {
        if (!busyRef.current && selected) {
          e.preventDefault();
          void dispatch();
        }
        return;
      }
      if (kl === "h") {
        if (!busyRef.current) {
          e.preventDefault();
          void harvest();
        }
        return;
      }
      if (kl === "e" && tab === "queue") {
        if (!busyRef.current && rows.length > 0) {
          e.preventDefault();
          void prepare();
        }
        return;
      }
      if (kl === "f") {
        if (!busyRef.current) {
          e.preventDefault();
          void pickFiles();
        }
        return;
      }
      if (kl === "d") {
        if (!busyRef.current) {
          e.preventDefault();
          void pickFolder();
        }
        return;
      }
      if (kl === "l") {
        e.preventDefault();
        openLinkModal();
        return;
      }
      if (kl === "p") {
        e.preventDefault();
        togglePotTrack();
        return;
      }
      if (kl === "o" && tab === "queue" && selected && !selected.path.startsWith("http")) {
        e.preventDefault();
        void openInExplorer(selected.path);
        return;
      }
      if (kl === "v" && tab === "queue" && !busyRef.current && selectedRows.some((r) => r.existing_srt)) {
        e.preventDefault();
        void reviewSubtitle();
        return;
      }
      if (kl === "t" && stats.done > 0) {
        e.preventDefault();
        void clearCompleted();
        return;
      }
      if (e.key === "/" && tab === "queue") {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }

      if (tab !== "queue") return;
      const ids = tableRowsRef.current.map((r) => r.original.id);
      if (ids.length === 0) return;
      const cur = selectedId == null ? -1 : ids.indexOf(selectedId);
      let next = cur;
      if (e.key === "ArrowDown" || kl === "j") next = Math.min(ids.length - 1, cur + 1);
      else if (e.key === "ArrowUp" || kl === "k") next = Math.max(0, cur < 0 ? 0 : cur - 1);
      else if (e.key === "Home") next = 0;
      else if (e.key === "End") next = ids.length - 1;
      else if (e.key === " " && selectedId != null) {
        e.preventDefault();
        setSelectedIds((prev) =>
          prev.includes(selectedId)
            ? prev.length > 1
              ? prev.filter((i) => i !== selectedId)
              : prev
            : [...prev, selectedId]
        );
        return;
      } else if (e.key === "Enter" && selectedId != null) {
        e.preventDefault();
        const row = tableRowsRef.current[cur]?.original;
        if (row) {
          if (row.path.startsWith("http")) openLinkModal(row.existing_srt, row.path);
          else void playMedia(row.path);
        }
        return;
      } else {
        return;
      }
      e.preventDefault();
      const id = ids[next];
      setSelectedIds([id]);
      virtualizer.scrollToIndex(next, { align: "auto" });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    tab,
    selectedId,
    selected,
    selectedRows,
    rows.length,
    stats.done,
    cmdOpen,
    linkModalOpen,
    ctxMenu,
    dispatch,
    harvest,
    prepare,
    pickFiles,
    pickFolder,
    openLinkModal,
    togglePotTrack,
    openInExplorer,
    reviewSubtitle,
    clearCompleted,
    playMedia,
    virtualizer,
  ]);

  const usagePctMax = Math.max(usage?.current_pct ?? 0, usage?.weekly_pct ?? 0);
  const usageWarn = usagePctMax >= 90;

  // 창 컨트롤 핸들러
  const onMinimize = () => {
    try {
      void getCurrentWindow().minimize();
    } catch {}
  };
  const onToggleMaximize = () => {
    try {
      void getCurrentWindow().toggleMaximize();
    } catch {}
  };
  const onClose = () => {
    try {
      void getCurrentWindow().close();
    } catch {}
  };
  const onForceQuit = () => {
    void invoke("app_force_quit").catch(() => {
      try {
        void getCurrentWindow().close();
      } catch {}
    });
  };

  return (
    <div className="window-frame">
      {/* Windows 11 Native-style Title Bar */}
      <header className="titlebar" data-tauri-drag-region onDoubleClick={onToggleMaximize}>
        <div className="titlebar-brand">
          <IconCat size={18} />
          <span className="titlebar-title">냥자막</span>
          <span className="titlebar-ver">v{APP_VERSION}</span>
        </div>

        <div className="titlebar-spacer" data-tauri-drag-region />

        <div className="titlebar-widgets">
          {usage && (usage.current_pct != null || usage.weekly_pct != null) && (
            <div
              className={`usage-pill ${usageWarn ? "warn" : ""}`}
              title={[
                "Google Gemini 사용량",
                usage.current_reset ? `현재 초기화: ${usage.current_reset}` : "",
                usage.weekly_reset ? `주간 초기화: ${usage.weekly_reset}` : "",
                usage.checked_at ? `조회: ${usage.checked_at}` : "",
              ]
                .filter(Boolean)
                .join(" · ")}
            >
              <span>Gemini 사용량 {usage.current_pct ?? "?"}% / 주 {usage.weekly_pct ?? "?"}%</span>
              <span className="usage-meter">
                <span className="usage-meter-fill" style={{ width: `${Math.min(100, usagePctMax)}%` }} />
              </span>
            </div>
          )}

          <button
            className={`chrome-pill ${mcpStatus?.running ? "mcp-on" : ""}`}
            onClick={() => void toggleMcpServer()}
            onContextMenu={(e) => {
              e.preventDefault();
              setTab("mcp");
            }}
            disabled={mcpBusy}
            title={
              mcpStatus?.running
                ? `MCP 서버 켜짐 (${mcpStatus.public_mcp_url || mcpStatus.local_mcp_url}) — 클릭: 끄기 / 우클릭: 설정`
                : "MCP 서버 꺼짐 — 클릭: 켜기 / 우클릭: MCP 설정"
            }
          >
            <span className={`status-dot ${mcpStatus?.running ? "on" : ""}`} />
            <span>
              {mcpBusy
                ? "MCP 전환 중…"
                : mcpStatus?.running
                  ? mcpStatus.external_owner
                    ? `MCP · 외부 :${mcpStatus.port}`
                    : `MCP · ON`
                  : "MCP · OFF"}
            </span>
          </button>

          <button
            className="chrome-pill"
            onClick={() =>
              chrome?.running
                ? void (chromeTempOverride ? restoreChromeMode() : toggleVisible())
                : void openChrome(true)
            }
            title={
              !chrome?.running
                ? "Chrome 로그인 창 열기"
                : chromeTempOverride
                  ? `임시 ${CHROME_MODE_LABEL[chromeModeNow]} 중 (기본 설정: ${CHROME_MODE_LABEL[chromeMode]}) — 클릭해 기본 모드로 복귀`
                  : `Chrome 창 모드 (${CHROME_MODE_LABEL[chromeMode]}) — 클릭해 전환`
            }
          >
            <span className={`status-dot ${chrome?.running ? "on" : ""}`} />
            <span>
              {!chrome?.running
                ? "Chrome 꺼짐"
                : chromeTempOverride
                  ? `Chrome · 임시 ${CHROME_MODE_LABEL[chromeModeNow]}`
                  : `Chrome · ${CHROME_MODE_LABEL[chromeMode]}`}
            </span>
          </button>

          <button
            className="chrome-pill"
            onClick={() =>
              setTheme((t) =>
                t === "muse" ? "light" : t === "light" ? "issuemeter" : t === "issuemeter" ? "dark" : "muse"
              )
            }
            title={
              theme === "muse"
                ? "기존 크림 스킨으로 전환"
                : theme === "light"
                  ? "이슈미터 스킨으로 전환"
                  : theme === "issuemeter"
                    ? "어두운 스킨으로 전환"
                    : "뮤즈 스킨으로 전환"
            }
          >
            <span>{theme === "muse" ? "◐" : theme === "light" ? "☀" : theme === "issuemeter" ? "◈" : "☾"}</span>
            <span>{theme === "muse" ? "뮤즈" : theme === "light" ? "밝게" : theme === "issuemeter" ? "이슈미터" : "어둡게"}</span>
          </button>
        </div>

        <div className="caption-controls">
          <button className="caption-btn" onClick={onMinimize} title="최소화" aria-label="최소화">
            <IconMinimize />
          </button>
          <button
            className="caption-btn"
            onClick={onToggleMaximize}
            title={maximized ? "이전 크기로 복원" : "최대화"}
            aria-label="최대화"
          >
            {maximized ? <IconRestore /> : <IconMaximize />}
          </button>
          <button
            className="caption-btn close"
            onClick={onClose}
            title="닫기 (MCP 가동 중엔 트레이로 숨김 · Ctrl+W)"
            aria-label="닫기"
          >
            <IconClose />
          </button>
          <button
            className="caption-btn force-close"
            onClick={onForceQuit}
            title="완전 종료 (트레이 없이 즉시 종료)"
            aria-label="완전 종료"
          >
            <svg width="16" height="12" viewBox="0 0 18 12" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
              <path d="M2 2.5 8 9.5M8 2.5 2 9.5M10 2.5 16 9.5M16 2.5 10 9.5" />
            </svg>
          </button>
        </div>
      </header>

      {/* Main Shell: WinUI 3 NavigationView + Canvas */}
      <div className="shell-body">
        <aside className={`nav-pane ${tab === "persona" ? "compact" : ""}`} onMouseLeave={hideNavTooltip}>
          <div className="nav-section-label">작업 공간</div>
          <button
            className={`nav-item ${tab === "queue" && filter !== "running" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("queue");
              setFilter("all");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "작업 큐", "1", stats.total > 0 ? String(stats.total) : undefined)}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "작업 큐", "1", stats.total > 0 ? String(stats.total) : undefined)}
            onBlur={hideNavTooltip}
            aria-label="작업 큐"
          >
            <IconQueue />
            <span>작업 큐</span>
            <span className={`nav-badge ${stats.active > 0 ? "accent" : ""}`}>{stats.total}</span>
          </button>
          <button
            className={`nav-item ${tab === "queue" && filter === "running" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("queue");
              setFilter("running");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "작업중", "2", stats.running > 0 ? String(stats.running) : undefined)}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "작업중", "2", stats.running > 0 ? String(stats.running) : undefined)}
            onBlur={hideNavTooltip}
            title={tab === "persona" ? undefined : "지금 실제로 처리 중인 작업만 보기"}
            aria-label="작업중"
          >
            <IconSpark />
            <span>작업중</span>
            <span className={`nav-badge ${stats.running > 0 ? "accent" : ""}`}>{stats.running}</span>
          </button>
          <button
            className={`nav-item ${tab === "inbox" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("inbox");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "완료 · 수신함", "3", stats.harvested > 0 ? String(stats.harvested) : undefined)}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "완료 · 수신함", "3", stats.harvested > 0 ? String(stats.harvested) : undefined)}
            onBlur={hideNavTooltip}
            aria-label="완료 · 수신함"
          >
            <IconInbox />
            <span>완료 · 수신함</span>
            <span className={`nav-badge ${stats.harvested > 0 ? "success" : ""}`}>{stats.harvested}</span>
          </button>

          <div className="nav-section-label">페르소나</div>
          <button
            className={`nav-item ${tab === "persona" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("persona");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "페르소나 채팅", "9")}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "페르소나 채팅", "9")}
            onBlur={hideNavTooltip}
            title={tab === "persona" ? undefined : "영화 Her 감성의 1:1 페르소나 티키타카 채팅방"}
            aria-label="페르소나 채팅"
          >
            <IconPersonaChat />
            <span>페르소나 채팅</span>
          </button>
          <button
            className={`nav-item ${tab === "room" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("room");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "3D 방", "0")}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "3D 방", "0")}
            onBlur={hideNavTooltip}
            title={tab === "persona" ? undefined : "릴리의 3D 거실 — 얼굴 보면서 채팅하고 릴리 목소리로 듣기"}
            aria-label="3D 방"
          >
            <IconHome />
            <span>3D 방</span>
          </button>

          <div className="nav-section-label">관리</div>
          <button
            className={`nav-item ${tab === "accounts" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("accounts");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "계정 · 스킬", "4")}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "계정 · 스킬", "4")}
            onBlur={hideNavTooltip}
            aria-label="계정 · 스킬"
          >
            <IconUsers />
            <span>계정 · 스킬</span>
          </button>
          <button
            className={`nav-item ${tab === "tools" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("tools");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "도구", "5")}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "도구", "5")}
            onBlur={hideNavTooltip}
            aria-label="도구"
          >
            <IconTools />
            <span>도구</span>
          </button>
          <button
            className={`nav-item ${tab === "mcp" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("mcp");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "MCP 서버", "6", mcpStatus?.running ? "ON" : undefined)}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "MCP 서버", "6", mcpStatus?.running ? "ON" : undefined)}
            onBlur={hideNavTooltip}
            title={tab === "persona" ? undefined : "내장 MCP 서버 및 PC 원격 관리 설정"}
            aria-label="MCP 서버"
          >
            <IconServer />
            <span>MCP 서버</span>
            {mcpStatus?.running && <span className="nav-badge success">ON</span>}
          </button>
          <button
            className={`nav-item ${tab === "logs" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("logs");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "활동 로그", "7")}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "활동 로그", "7")}
            onBlur={hideNavTooltip}
            aria-label="활동 로그"
          >
            <IconLogs />
            <span>활동 로그</span>
          </button>
          <button
            className={`nav-item ${tab === "guide" ? "active" : ""}`}
            onClick={() => {
              hideNavTooltip();
              setTab("guide");
            }}
            onMouseEnter={(e) => showNavTooltip(e, "사용 설명서", "8")}
            onMouseLeave={hideNavTooltip}
            onFocus={(e) => showNavTooltip(e, "사용 설명서", "8")}
            onBlur={hideNavTooltip}
            aria-label="사용 설명서"
          >
            <IconBook />
            <span>사용 설명서</span>
          </button>

          {navTooltip && tab === "persona" && (
            <div
              className="nav-rail-tooltip"
              role="tooltip"
              style={{ top: navTooltip.top, left: navTooltip.left }}
            >
              <span className="nav-rail-tooltip-label">{navTooltip.label}</span>
              {navTooltip.badge && (
                <span className={`nav-rail-tooltip-badge ${navTooltip.badge === "ON" ? "on" : ""}`}>
                  {navTooltip.badge}
                </span>
              )}
              {navTooltip.kbd && <kbd className="nav-rail-tooltip-kbd">{navTooltip.kbd}</kbd>}
            </div>
          )}

          <div className="nav-spacer" />

          {/* Compact Chrome Controller */}
          <div className="nav-chrome-card">
            <div className="nav-chrome-head">
              <IconGlobe size={14} />
              <span>Chrome 엔진</span>
              <span className="nav-chrome-sub">{chrome?.running ? chrome.login : "대기"}</span>
            </div>
            <div className="nav-chrome-btns">
              <button className="btn sm" onClick={() => void openChrome(true)}>
                로그인 열기
              </button>
              <button className="btn sm danger" onClick={() => void closeChrome()} disabled={!chrome?.running} title="전용 Chrome 엔진만 종료합니다">
                크롬종료
              </button>
            </div>
            <button
              className="nav-chrome-more-btn"
              onClick={() => setChromeOptsOpen((v) => !v)}
              aria-expanded={chromeOptsOpen}
            >
              <span>엔진 옵션 {chromeOptsOpen ? "▴" : "▾"}</span>
            </button>
            {chromeOptsOpen && (
              <div className="nav-chrome-btns">
                <button
                  className="btn sm"
                  onClick={() => void toggleVisible()}
                  title={`기본 모드: ${CHROME_MODE_LABEL[chromeMode]} — 클릭해 변경 (로그인 열기로 임시 표시해도 기본 설정은 유지됩니다)`}
                >
                  {chromeMode === "shown" ? (
                    <IconEye size={13} />
                  ) : (
                    <IconEyeOff size={13} />
                  )}
                  <span>{CHROME_MODE_LABEL[chromeMode]}</span>
                </button>
                <button
                  className="btn sm"
                  onClick={() => void toggleAutoDelChat()}
                  title="자막 수신 후 Gemini 대화 내역을 자동 삭제"
                >
                  대화삭제 {autoDelChat ? "켜짐" : "꺼짐"}
                </button>
                <button
                  className="btn sm"
                  style={{ gridColumn: "1 / -1" }}
                  onClick={() => void scanModels()}
                  disabled={!chrome?.running}
                  title="Gemini 웹에서 사용 가능한 모델 목록을 불러와 선택 전략을 적용합니다"
                >
                  Gemini 모델 조회
                </button>
              </div>
            )}
          </div>
        </aside>

        {/* Main Fluent Content Surface */}
        <main className="canvas">
          {tab === "queue" && (
            <>
              <div className="view-header">
                <div className="view-header-top">
                  <h1 className="view-title">작업 큐</h1>
                  <span className="view-subtitle">
                    미디어 파일을 끌어다 놓거나 폴더를 추가해 자막을 생성하세요
                  </span>
                </div>
                <div className="command-bar">
                  <button className="btn" onClick={() => void pickFolder()} disabled={busy} title="폴더 추가 (D)">
                    <IconFolderPlus /> {busy ? "추가 중…" : "폴더 추가"} <span className="btn-kbd">D</span>
                  </button>
                  <button className="btn" onClick={() => void pickFiles()} disabled={busy} title="파일 추가 (F)">
                    <IconFilePlus /> 파일 추가 <span className="btn-kbd">F</span>
                  </button>
                  <button
                    className="btn"
                    onClick={() => openLinkModal()}
                    title="유튜브 링크를 큐에 추가하거나 한글 자막 오버레이 HTML 생성 (L)"
                  >
                    <IconLink /> 링크 추가 <span className="btn-kbd">L</span>
                  </button>
                  <button
                    className={`btn ${potTrack ? "toggled" : ""}`}
                    onClick={() => togglePotTrack()}
                    title={potTrack ? "팟플 추적 켜짐 (클릭 또는 P: 끄기)" : "팟플 추적 꺼짐 (클릭 또는 P: 켜기)"}
                  >
                    <IconPlay /> 팟플 추적 <span className="btn-kbd">P</span>
                  </button>

                  <span className="cmd-divider" />

                  <button className="btn" onClick={() => void prepare()} disabled={busy || rows.length === 0} title="음원 추출 (E)">
                    <IconAudio /> {busy ? "음원추출 중…" : "음원추출"} <span className="btn-kbd">E</span>
                  </button>
                  <button
                    className="btn primary"
                    onClick={() => void dispatch()}
                    disabled={busy || !selected}
                    title="선택한 작업을 Gemini Spark로 전송 (C)"
                  >
                    <IconSpark /> 자막 만들기 <span className="btn-kbd">C</span>
                  </button>
                  <button className="btn" onClick={() => void harvest()} disabled={busy} title="수신 확인 (H)">
                    <IconDownload /> 수신 확인 <span className="btn-kbd">H</span>
                  </button>
                </div>
              </div>

              <div className="filter-bar">
                <div className="segmented">
                  {(
                    [
                      ["all", "전체", stats.total],
                      ["active", "대기·진행", stats.active],
                      ["running", "진행중", stats.running],
                      ["done", "완료", stats.done],
                      ["issue", "보류·오류", stats.issue],
                    ] as const
                  ).map(([key, label, count]) => (
                    <button
                      key={key}
                      className={`seg-btn ${filter === key ? "active" : ""}`}
                      onClick={() => setFilter(key)}
                    >
                      <span>{label}</span>
                      <span className="seg-count">{count}</span>
                    </button>
                  ))}
                </div>

                <div className="search-box">
                  <IconSearch />
                  <input
                    ref={searchInputRef}
                    className="input"
                    placeholder="파일명 또는 경로 검색… (/)"
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                  />
                  {search && (
                    <button className="search-clear" onClick={() => setSearch("")} aria-label="검색 지우기">
                      <IconClose size={10} />
                    </button>
                  )}
                </div>
                {selected && (
                  <button
                    className={`btn sm ${inspectorOpen ? "toggled" : ""}`}
                    onClick={() => setInspectorOpen((v) => !v)}
                    title={inspectorOpen ? "우측 상세 패널 접기" : "우측 상세 패널 펼치기"}
                  >
                    상세 {inspectorOpen ? "접기" : "보기"}
                  </button>
                )}
              </div>

              <div className="queue-workspace">
                <div className="grid-wrap">
                  <div className="grid" ref={parentRef}>
                    <div className="grid-head">
                      <div className="cell check">
                        <input
                          type="checkbox"
                          className="row-check"
                          aria-label="전체 선택"
                          checked={tableRows.length > 0 && tableRows.every((r) => selectedIdSet.has(r.original.id))}
                          onChange={(e) => {
                            if (e.target.checked) {
                              setSelectedIds(tableRows.map((r) => r.original.id));
                            } else {
                              setSelectedIds([]);
                            }
                          }}
                        />
                      </div>
                      {headGroups[0].headers.map((h) => (
                        <div key={h.id} className="cell head" onClick={h.column.getToggleSortingHandler()}>
                          {flexRender(h.column.columnDef.header, h.getContext())}
                          {h.column.getIsSorted() === "asc" ? " ▲" : h.column.getIsSorted() === "desc" ? " ▼" : ""}
                        </div>
                      ))}
                    </div>

                    {tableRows.length > 0 ? (
                      <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
                        {virtualizer.getVirtualItems().map((vi) => {
                          const row = tableRows[vi.index];
                          const original = row.original;
                          const isSelected = selectedIdSet.has(original.id);
                          return (
                            <div
                              key={row.id}
                              data-job-id={original.id}
                              className={isSelected ? "grid-row selected" : "grid-row"}
                              onContextMenu={(e) => {
                                e.preventDefault();
                                setSelectedIds((prev) =>
                                  selectedIdSet.has(original.id) ? prev : [original.id]
                                );
                                const x = Math.min(e.clientX, Math.max(8, window.innerWidth - 210));
                                const y = Math.min(e.clientY, Math.max(8, window.innerHeight - 310));
                                setCtxMenu({ x, y, row: original });
                              }}
                              onClick={(e) => {
                                // 탐색기 기본 동작: Shift=범위, Ctrl=토글, 단일=하나만
                                if (e.shiftKey && selectedId != null) {
                                  const ids = tableRows.map((r) => r.original.id);
                                  const a = ids.indexOf(selectedId);
                                  const b = ids.indexOf(original.id);
                                  if (a >= 0 && b >= 0) {
                                    const [lo, hi] = a < b ? [a, b] : [b, a];
                                    setSelectedIds(Array.from(new Set([...selectedIds, ...ids.slice(lo, hi + 1)])));
                                    return;
                                  }
                                }
                                if (e.ctrlKey || e.metaKey) {
                                  setSelectedIds((prev) =>
                                    selectedIdSet.has(original.id)
                                      ? prev.filter((i) => i !== original.id)
                                      : [...prev, original.id]
                                  );
                                } else {
                                  setSelectedIds([original.id]);
                                }
                              }}
                              onDoubleClick={() => {
                                if (isSelected && selectedIds.length > 1) {
                                  void playSelected();
                                } else {
                                  setSelectedIds([original.id]);
                                  if (original.path.startsWith("http")) {
                                    // 오버레이 HTML 이 있으면 임시 웹서버 미리보기, 없으면 링크 모달.
                                    if (original.existing_srt) {
                                      void openOverlayPreview(original.existing_srt, true).then((ok) => {
                                        if (!ok) openLinkModal(original.existing_srt, original.path);
                                      });
                                    } else {
                                      openLinkModal(original.existing_srt, original.path);
                                    }
                                  } else {
                                    void playMedia(original.path);
                                  }
                                }
                              }}
                              style={{
                                position: "absolute",
                                top: 0,
                                left: 0,
                                width: "100%",
                                height: vi.size,
                                transform: `translateY(${vi.start}px)`,
                              }}
                            >
                              <div className="cell check" onClick={(e) => e.stopPropagation()}>
                                <input
                                  type="checkbox"
                                  className="row-check"
                                  aria-label={`${original.file_name} 선택`}
                                  checked={isSelected}
                                  onChange={() => {
                                    setSelectedIds((prev) =>
                                      selectedIdSet.has(original.id)
                                        ? prev.filter((i) => i !== original.id)
                                        : [...prev, original.id]
                                    );
                                  }}
                                />
                              </div>
                              {row.getVisibleCells().map((cell) => (
                                <div key={cell.id} className="cell">
                                  {flexRender(cell.column.columnDef.cell, cell.getContext())}
                                </div>
                              ))}
                            </div>
                          );
                        })}
                      </div>
                    ) : (
                      <div className="empty-state">
                        <div className="empty-icon">
                          <IconFolderPlus size={22} />
                        </div>
                        <div className="empty-title">
                          {rows.length === 0 ? "작업 큐가 비어 있습니다" : "조건에 맞는 항목이 없습니다"}
                        </div>
                        <div className="empty-desc">
                          {rows.length === 0
                            ? "영상이나 오디오 파일, 또는 폴더를 이 창으로 끌어다 놓아 바로 시작하세요."
                            : "다른 필터를 선택하거나 검색어를 지워보세요."}
                        </div>
                        {rows.length === 0 && (
                          <div className="empty-actions">
                            <button className="btn primary" onClick={() => void pickFiles()}>
                              <IconFilePlus /> 파일 선택
                            </button>
                            <button className="btn" onClick={() => void pickFolder()}>
                              <IconFolderPlus /> 폴더 선택
                            </button>
                            <button className="btn" onClick={() => openLinkModal()}>
                              <IconLink /> 유튜브 링크
                            </button>
                          </div>
                        )}
                      </div>
                    )}
                  </div>

                  {selectedIds.length > 0 && (
                    <div className="selection-bar" role="region" aria-label="선택된 항목 작업">
                      <span className="selection-count">{selectedIds.length}개 선택됨</span>
                      <button
                        className="btn sm primary"
                        onClick={() => void dispatch()}
                        disabled={busy}
                      >
                        <IconSpark size={13} /> 자막 만들기
                      </button>
                      <button
                        className="btn sm"
                        onClick={() => playSelected()}
                        disabled={selectedRows.every((r) => r.path.startsWith("http"))}
                      >
                        <IconPlay size={13} /> 재생
                      </button>
                      <button
                        className="btn sm danger"
                        onClick={() => void deleteSelected()}
                        disabled={busy}
                      >
                        <IconBroom size={13} /> 선택큐 정리
                      </button>
                      <button
                        className="btn sm subtle"
                        onClick={() => setSelectedIds([])}
                        title="선택 해제 (Esc)"
                      >
                        해제
                      </button>
                    </div>
                  )}
                </div>

                {/* Right Windows 11 Details Inspector Pane (선택 시 표시, 접기 가능) */}
                {selected && inspectorOpen && (
                <aside className="inspector">
                  <>
                      <div className="inspector-head">
                        <div className="inspector-head-row">
                          <div className="inspector-eyebrow">
                            {selectedRows.length > 1 ? `${selectedRows.length}개 선택 · #${selected.id} 상세 정보` : `작업 #${selected.id} 상세 정보`}
                          </div>
                          <button
                            className="inspector-close"
                            onClick={() => setInspectorOpen(false)}
                            title="상세 패널 접기"
                            aria-label="상세 패널 접기"
                          >
                            <IconClose size={12} />
                          </button>
                        </div>
                        <div className="inspector-title">{selected.file_name}</div>
                      </div>
                      <div className="inspector-body">
                        <div className="prop-list">
                          <div className="prop-item">
                            <span className="prop-label">상태</span>
                            <div>
                              <span className={`chip chip-${selected.state}`}>
                                {STATE_LABEL[selected.state] ?? selected.state}
                              </span>
                            </div>
                          </div>
                          <div className="prop-item">
                            <span className="prop-label">길이 · 분할 · 계정</span>
                            <span className="prop-val">
                              {fmtDuration(selected.duration)} · {selected.progress || "1 part"} · {selected.account ?? "—"}
                            </span>
                          </div>
                          <div className="prop-item">
                            <span className="prop-label">원본 파일 경로</span>
                            <span className="prop-val mono">{selected.path}</span>
                          </div>
                          <div className="prop-item">
                            <span className="prop-label">자막 파일 (.srt)</span>
                            <span className="prop-val mono">{selected.existing_srt ?? "없음"}</span>
                          </div>
                          {selected.message && (
                            <div className="prop-item">
                              <span className="prop-label">메시지</span>
                              <span className="prop-val">{selected.message}</span>
                            </div>
                          )}
                        </div>

                        <div className="inspector-actions">
                          <button
                            className="btn primary"
                            onClick={() => void dispatch()}
                            disabled={busy}
                          >
                            <IconSpark /> 자막 만들기
                          </button>
                          <div className="inspector-actions-row">
                            <button
                              className="btn sm"
                              onClick={() => void openInExplorer(selected.path)}
                              disabled={selected.path.startsWith("http")}
                            >
                              <IconFolderOpen size={13} /> 폴더 열기
                            </button>
                            <button
                              className="btn sm"
                              onClick={() => playSelected()}
                              disabled={selectedRows.every((r) => r.path.startsWith("http"))}
                            >
                              <IconPlay size={13} /> 재생
                            </button>
                            <button
                              className="btn sm"
                              onClick={() =>
                                void copyText(
                                  selectedRows.map((r) => r.path).join("\n"),
                                  selectedRows.length > 1 ? `${selectedRows.length}개 파일 경로` : "파일 경로"
                                )
                              }
                            >
                              <IconCopy size={13} /> 경로 복사
                            </button>
                            <button
                              className="btn sm"
                              onClick={() => selected.chat_url && void openUrl(selected.chat_url)}
                              disabled={!selected.chat_url}
                              title="Gemini 대화 페이지를 열어 현재 진행 상황을 확인합니다"
                            >
                              <IconGlobe size={13} /> 대화 열기
                            </button>
                          </div>
                          <button
                            className="btn sm"
                            onClick={() => void reviewSubtitle()}
                            disabled={busy || selectedRows.every((r) => !r.existing_srt)}
                          >
                            <IconCheckCircle size={13} /> 자막 VAD 검수
                          </button>
                          <button
                            className="btn sm"
                            onClick={() => void finishEmpty()}
                            disabled={busy || selectedRows.every((r) => r.state === "harvested")}
                            title="음성/대사가 없어 자막이 나오지 않은 작업을 빈 .srt 로 완료 처리합니다"
                          >
                            🔇 빈 자막으로 완료
                          </button>
                          <button
                            className="btn sm"
                            onClick={() =>
                              openLinkModal(
                                selected.existing_srt,
                                selected.path.startsWith("http") ? selected.path : ""
                              )
                            }
                            disabled={!selected.existing_srt}
                          >
                            <IconCode size={13} /> 오버레이 HTML
                          </button>
                          <button
                            className="btn sm danger"
                            onClick={() => void deleteSelected()}
                          >
                            <IconBroom size={13} /> 선택큐 정리
                            {selectedRows.length > 1 && <span className="btn-count">{selectedRows.length}</span>}
                          </button>
                        </div>
                      </div>
                    </>
                </aside>
                )}
              </div>
            </>
          )}

          {tab === "inbox" && (
            <>
              <div className="view-header">
                <div className="view-header-top">
                  <h1 className="view-title">완료 · 수신함</h1>
                  <span className="view-subtitle">
                    자막 수신이 완료된 작업 {completedRows.length}건
                  </span>
                </div>
                <div className="command-bar">
                  <button className="btn primary" onClick={() => void harvest()} disabled={busy}>
                    <IconDownload /> 지금 수신 확인
                  </button>
                  <button
                    className="btn"
                    onClick={() => void clearCompleted()}
                    disabled={stats.done === 0}
                    title="완료·취소·건너뜀 상태의 작업을 큐 목록에서 일괄 정리합니다 (원본/자막 파일은 삭제되지 않음)"
                  >
                    <IconBroom /> 완료큐 정리
                    {stats.done > 0 && <span className="btn-count">{stats.done}</span>}
                  </button>
                  <div className="cmd-divider" />
                  <button
                    className="btn"
                    onClick={() => void sweep()}
                    title="사용하지 않는 임시 MP3 캐시 삭제 (10분마다 자동 정리됨)"
                  >
                    <IconBroom /> 캐시 정리
                  </button>
                  <button
                    className="btn"
                    onClick={() => void reconcile()}
                    title="중단된 작업·MP3 상태 재점검 (앱 시작 시 자동 실행됨)"
                  >
                    <IconRefresh /> 재연결
                  </button>
                </div>
              </div>

              <div className="page-scroll">
                {completedRows.length > 0 ? (
                  completedRows.map((item) => (
                    <div
                      key={item.id}
                      className="inbox-row"
                      onDoubleClick={() => {
                        if (!item.path.startsWith("http")) void playMedia(item.path);
                      }}
                      title="더블클릭: 미디어 재생"
                    >
                      <div>
                        <div className="inbox-title">{item.file_name}</div>
                        <div className="inbox-path">{item.existing_srt ?? item.path}</div>
                      </div>
                      <span className="chip chip-harvested">완료</span>
                      <button
                        className="btn sm"
                        onClick={() => void playMedia(item.path)}
                        disabled={item.path.startsWith("http")}
                        title="원본 미디어 재생"
                      >
                        ▶ 재생
                      </button>
                      <button
                        className="btn sm"
                        onClick={() => void openInExplorer(item.existing_srt ?? item.path)}
                        disabled={(item.existing_srt ?? item.path).startsWith("http")}
                      >
                        <IconFolderOpen size={13} /> 폴더 열기
                      </button>
                      <button
                        className="btn sm"
                        disabled={busy || !item.existing_srt}
                        onClick={() => {
                          setSelectedIds([item.id]);
                          setTab("tools");
                          void reviewSubtitle(item);
                        }}
                      >
                        <IconCheckCircle size={13} /> 검수
                      </button>
                    </div>
                  ))
                ) : (
                  <div className="empty-state">
                    <div className="empty-icon">
                      <IconInbox size={22} />
                    </div>
                    <div className="empty-title">완료된 자막이 아직 없습니다</div>
                    <div className="empty-desc">
                      자막 만들기 후 수신 확인을 누르면 완료된 자막이 이곳에 정리됩니다.
                    </div>
                  </div>
                )}
              </div>
            </>
          )}

          {tab === "accounts" && (
            <>
              <div className="view-header">
                <div className="view-header-top">
                  <h1 className="view-title">계정 · 스킬</h1>
                  <span className="view-subtitle">Gemini 계정 상태, 모델 선택 전략 및 /srt 스킬 관리</span>
                </div>
              </div>

              <div className="page-scroll">
                {/* 🔑 현재 등록된 구글 계정을 가장 먼저 보여준다 */}
                <div className="card account-summary">
                  <div className="card-head">현재 등록된 구글 계정</div>
                  <div className="account-email">
                    {rcloneStatus?.remote_email ?? rcloneStatus?.expected_email ?? savedRclone?.email ?? "미설정"}
                  </div>
                  <div className="card-row">
                    <span
                      className={`chip ${rcloneStatus?.ready ? "chip-harvested" : rcloneStatus?.conf_exists ? "chip-held_quota" : "chip-policy_blocked"}`}
                    >
                      구드 수신 {rcloneStatus == null ? "확인 중" : rcloneStatus.ready ? "연결됨" : rcloneStatus.conf_exists ? "확인 필요" : "미설정"}
                    </span>
                    <span className="chip chip-ingested">
                      Chrome{" "}
                      {chrome == null
                        ? "확인 중"
                        : !chrome.running
                          ? "꺼짐"
                          : chrome.login === "logged_in"
                            ? "로그인됨"
                            : chrome.login === "login_required"
                              ? "로그인 필요"
                              : chrome.login}
                    </span>
                    {(() => {
                      const primaryAcc = accounts?.accounts?.[0];
                      if (!primaryAcc) return null;
                      const resetInfo = primaryAcc.reset_text ?? primaryAcc.quota_until ?? "";
                      return (
                        <>
                          <span
                            className={`chip ${primaryAcc.block_kind ? "chip-held_account" : "chip-harvested"}`}
                            title={
                              primaryAcc.block_kind
                                ? `Gemini 발송 채널 상태: ${primaryAcc.block_kind}${resetInfo ? ` (${resetInfo})` : ""}`
                                : "Gemini 자막 발송 채널 정상"
                            }
                          >
                            {primaryAcc.block_kind
                              ? `발송 차단 (${primaryAcc.block_kind}${resetInfo ? ` · ${resetInfo}` : ""})`
                              : primaryAcc.plan
                                ? `발송 정상 · ${primaryAcc.plan}`
                                : "발송 정상"}
                          </span>
                          {primaryAcc.block_kind && (
                            <button className="btn sm" onClick={() => void clearBlock(primaryAcc.id)}>
                              차단 해제
                            </button>
                          )}
                        </>
                      );
                    })()}
                    {rcloneStatus?.email_match === false && (
                      <span className="chip chip-policy_blocked">⚠️ rclone 계정 ≠ 기대 계정</span>
                    )}
                    <span className="view-subtitle" style={{ marginLeft: "auto" }}>
                      {rcloneStatus?.remote ?? savedRclone?.remote ?? ""}
                    </span>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">모델 선택 전략</div>
                  <div className="card-row">
                    <select
                      className="select"
                      value={accounts?.strategy ?? "auto_second"}
                      onChange={(e) => void applyStrategy(e.target.value, accounts?.prefer ?? null)}
                    >
                      <option value="auto_second">자동 2번째 모델</option>
                      <option value="auto_default">현재 기본 모델</option>
                      <option value="prefer">지정 모델 우선</option>
                      <option value="ask">매번 묻기</option>
                    </select>
                    <input
                      className="input"
                      style={{ minWidth: 220 }}
                      placeholder="선호 모델명 (prefer 모드)"
                      defaultValue={accounts?.prefer ?? ""}
                      onBlur={(e) => {
                        if ((accounts?.strategy ?? "") === "prefer") {
                          void applyStrategy("prefer", e.target.value || null);
                        }
                      }}
                    />
                    <button
                      className="btn"
                      onClick={() => void scanModels()}
                      disabled={!chrome?.running}
                      title="Gemini 웹에서 사용 가능한 모델 목록을 불러와 선택 전략을 적용합니다"
                    >
                      Gemini 모델 조회
                    </button>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">
                    <span>구글 드라이브 수신 (rclone)</span>
                    <span
                      className={`chip ${rcloneStatus?.ready ? "chip-harvested" : rcloneStatus?.conf_exists ? "chip-held_quota" : "chip-policy_blocked"}`}
                    >
                      {rcloneStatus == null
                        ? "확인 중"
                        : rcloneStatus.ready
                          ? "연결됨"
                          : rcloneStatus.conf_exists
                            ? "확인 필요"
                            : "미설정"}
                    </span>
                  </div>
                  <div className="card-desc">
                    {rcloneStatus == null ? (
                      "연결 상태 확인 중…"
                    ) : rcloneStatus.ready ? (
                      <>
                        <span className="mono">{rcloneStatus.remote}</span> →{" "}
                        <span className="mono">{rcloneStatus.remote_email ?? rcloneStatus.expected_email ?? ""}</span>
                      </>
                    ) : (
                      rcloneStatus.message
                    )}
                  </div>
                  <div className="card-row">
                    <button className="btn primary" onClick={() => void setupRclone()}>
                      계정 설정
                    </button>
                    <button className="btn" onClick={() => void addRcloneAccount()} disabled={rcloneBusyMsg != null}>
                      {rcloneBusyMsg ?? "새 구글 계정"}
                    </button>
                    <button className="btn" onClick={() => void loadRcloneStatus()}>
                      <IconRefresh size={13} /> 새로고침
                    </button>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">
                    <span>스킬 · {skill?.name ?? "srt"}</span>
                    <span
                      className={
                        !skill
                          ? "chip chip-ingested"
                          : !skill.changed
                            ? "chip chip-harvested"
                            : skill.newer_side === "installed"
                              ? "chip chip-ingested"
                              : "chip chip-held_quota"
                      }
                    >
                      {!skill
                        ? "미확인"
                        : !skill.changed
                          ? "최신 일치"
                          : skill.newer_side === "local"
                            ? "로컬이 더 최신"
                            : skill.newer_side === "installed"
                              ? "설치본이 더 최신"
                              : "내용 다름"}
                    </span>
                  </div>
                  <div
                    className="card-desc"
                    title={
                      skill
                        ? `로컬 해시: ${skill.hash.slice(0, 12)} / 설치 해시: ${skill.installed_hash?.slice(0, 12) ?? "없음"}`
                        : undefined
                    }
                  >
                    로컬 수정 {skill?.local_updated_at ?? "미확인"} · 마지막 Gemini 설치{" "}
                    {skill?.installed_at ?? (skill?.installed_hash ? "시각 기록 없음" : "미설치")}
                    {skill?.changed && (
                      <>
                        {" · "}
                        <strong>
                          {skill.newer_side === "local"
                            ? "로컬 → Gemini 반영 권장"
                            : skill.newer_side === "installed"
                              ? "Gemini → 로컬 동기화 권장"
                              : "최신으로 동기화 시 자동 대조"}
                        </strong>
                      </>
                    )}
                  </div>
                  <div className="card-row">
                    <button
                      className={`btn ${skill?.changed ? "primary" : ""}`}
                      onClick={() => void syncSkill()}
                      disabled={busy}
                      title="로컬 srt.txt 와 Gemini 스킬을 해시·시각으로 대조해 최신 쪽으로 자동 반영"
                    >
                      <IconRefresh size={13} /> 최신으로 동기화
                    </button>
                    <button className="btn" onClick={() => void verifySkill()} disabled={!chrome?.running}>
                      스킬 확인 (/srt)
                    </button>
                    <button className="btn" onClick={() => void markInstalled()} disabled={!skill}>
                      설치됨 표시
                    </button>
                    <button className="btn" onClick={() => void copySkill()} disabled={!skill}>
                      <IconCopy size={13} /> 3필드 복사
                    </button>
                  </div>
                  {skill && (
                    <details>
                      <summary>스킬 지침 미리보기</summary>
                      <pre className="skill-pre">{skill.instructions.slice(0, 4000)}</pre>
                    </details>
                  )}
                </div>
              </div>
            </>
          )}

          {tab === "tools" && (
            <>
              <div className="view-header">
                <div className="view-header-top">
                  <h1 className="view-title">도구</h1>
                  <span className="view-subtitle">자막 VAD 검수, Gemini 상의, 스킬 원격 갱신 및 수동 수신</span>
                </div>
              </div>

              <div className="page-scroll">
                <div className="tools-grid">
                  <div className="card">
                    <div className="card-head">자막 검수 (VAD 음성 대조)</div>
                    <div className="card-desc">
                      선택한 작업의 자막(.ko.srt)을 ffmpeg 음성 구간과 대조해 커버리지와 누락 공백을 수치로 분석합니다.
                    </div>
                    <div className="card-row">
                      <button
                        className="btn primary"
                        onClick={() => void reviewSubtitle()}
                        disabled={busy || !selected?.existing_srt}
                      >
                        <IconCheckCircle /> 검수 실행
                      </button>
                      <span className="view-subtitle">
                        {selected ? `대상: ${selected.file_name}` : "작업 큐에서 대상을 먼저 선택하세요"}
                      </span>
                    </div>
                    {review && (
                      <>
                        <div className="review-metrics">
                          <div className="metric-box">
                            <div className="metric-label">판정</div>
                            <div className="metric-val">{review.verdict}</div>
                          </div>
                          <div className="metric-box">
                            <div className="metric-label">커버리지</div>
                            <div className="metric-val">{review.coverage_pct}%</div>
                          </div>
                          <div className="metric-box">
                            <div className="metric-label">자막 큐</div>
                            <div className="metric-val">{review.cues}</div>
                          </div>
                          <div className="metric-box">
                            <div className="metric-label">누락 공백</div>
                            <div className="metric-val">{review.speech_gaps.length}곳</div>
                          </div>
                        </div>
                        {review.speech_gaps.length > 0 && (
                          <pre className="skill-pre">
                            {review.speech_gaps.map(([s, e]) => `${s.toFixed(1)}~${e.toFixed(1)}s`).join(", ")}
                          </pre>
                        )}
                      </>
                    )}
                  </div>

                  <div className="card">
                    <div className="card-head">Gemini 상의</div>
                    <div className="card-desc">
                      프롬프트 텍스트 파일(.txt)을 Gemini에 전송하고 답변을 ask_reply.txt로 저장합니다.
                    </div>
                    <div className="card-row">
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        placeholder="프롬프트 .txt 경로"
                        value={promptFile}
                        onChange={(e) => setPromptFile(e.target.value)}
                      />
                      <button className="btn" onClick={() => void pickPromptFile()}>
                        찾아보기
                      </button>
                      <button
                        className="btn primary"
                        onClick={() => void askGemini()}
                        disabled={busy || !promptFile.trim()}
                      >
                        보내기
                      </button>
                    </div>
                  </div>

                  <div className="card">
                    <div className="card-head">스킬 원격 갱신</div>
                    <div className="card-desc">
                      로컬 srt.txt의 요청사항 3필드를 Gemini 스킬에 자동으로 반영합니다.
                    </div>
                    <div className="card-row">
                      <button className="btn" onClick={() => void updateSkillRemote()} disabled={busy}>
                        원격 갱신 실행
                      </button>
                    </div>
                  </div>

                  <div className="card">
                    <div className="card-head">최근 대화 직접 수신</div>
                    <div className="card-desc">
                      가명 stem(spark.xx.yyy...)의 최근 대화 Drive 링크에서 SRT를 내려받아 원본 파일 옆에 배치합니다.
                    </div>
                    <div className="card-row">
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        placeholder="spark.xx.yyy 가명 입력"
                        value={alias}
                        onChange={(e) => setAlias(e.target.value)}
                      />
                      <button
                        className="btn primary"
                        onClick={() => void fetchLatest()}
                        disabled={busy || !alias.trim()}
                      >
                        직접 수신
                      </button>
                    </div>
                  </div>

                  <div className="card">
                    <div className="card-head">Gemini 대화 일괄 정리</div>
                    <div className="card-desc">
                      사이드바 대화 중 제목에 키워드가 포함된 것을 순서대로 삭제합니다. 과거 내역까지
                      지워지며 되돌릴 수 없습니다.
                    </div>
                    <div className="card-row">
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        placeholder="키워드 (쉼표 구분, 비우면 전체)"
                        value={purgeKeyword}
                        onChange={(e) => {
                          setPurgeKeyword(e.target.value);
                          setPurgeArmed(false);
                        }}
                      />
                      <button
                        className={`btn ${purgeArmed ? "danger" : ""}`}
                        onClick={() => {
                          if (!purgeArmed) {
                            setPurgeArmed(true);
                            return;
                          }
                          setPurgeArmed(false);
                          void purgeChats();
                        }}
                        disabled={busy}
                      >
                        {purgeArmed ? "정말 삭제? (한 번 더)" : "일괄 삭제"}
                      </button>
                    </div>
                  </div>

                  <div className="card">
                    <div className="card-head" style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <span>CUA GUI 드라이버 설치 (cua-driver.exe)</span>
                      <span
                        className={`chip ${cuaInfo?.installed ? "chip-harvested" : "chip-canceled"}`}
                        style={{ marginLeft: "auto" }}
                      >
                        {cuaInfo?.installed ? "감지됨" : "미설치"}
                      </span>
                    </div>
                    <div className="card-desc">
                      <b>CUA(Computer Use Agent) 드라이버</b>는 웹쫀쿠mcp(외부 AI)가 내 PC의 실행 중인
                      프로그램 창을 확인하고, 화면 캡처·마우스 클릭·키보드 입력·브라우저 조작까지 수행할 수 있게
                      해주는 오픈소스 데스크톱 제어 브리지입니다. 기본 MCP 도구(파일·터미널·Git)만 쓸 때는
                      설치가 필요 없으며, <b>MCP 서버 탭의 CUA GUI 제어 권한</b>을 켜서 화면 자동화까지 쓰고 싶을 때
                      설치하세요.
                    </div>
                    {cuaInfo?.installed && cuaInfo.path && (
                      <div
                        className="view-subtitle"
                        style={{ marginBottom: 8, wordBreak: "break-all" }}
                      >
                        설치 경로: <code>{cuaInfo.path}</code>
                      </div>
                    )}
                    <div className="card-row">
                      <button
                        className="btn primary"
                        onClick={() => void installCuaDriver()}
                        disabled={cuaInstalling || busy}
                      >
                        {cuaInstalling
                          ? "설치 중…"
                          : cuaInfo?.installed
                            ? "CUA 드라이버 재설치 / 업데이트"
                            : "CUA 드라이버 자동 설치"}
                      </button>
                      <button
                        className="btn"
                        onClick={() => void refreshCuaStatus()}
                        disabled={cuaInstalling}
                      >
                        설치 확인
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </>
          )}

          {/* [fix] 숨김 유지(hidden) 시에도 .canvas 의 flex 자식을 그대로 채우도록 래퍼에 flex:1 을 준다.
              (래퍼가 일반 block 이면 persona-shell 이 높이를 못 받아 채팅창이 중간에 붕 뜬다) */}
          <div
            style={{
              display: tab === "persona" ? "flex" : "none",
              flex: 1,
              minHeight: 0,
            }}
          >
            {(tab === "persona" || personaMounted) && (
              <PersonaChatView
                onToast={showToast}
                mcpStatus={mcpStatus}
                chrome={chrome}
                onOpenMcp={() => setTab("mcp")}
                onToggleMcp={toggleMcpServer}
                onOpenChrome={openChrome}
                onRefreshChrome={refreshChrome}
                fontSize={fontSize}
                onFontSizeChange={setFontSize}
                theme={theme}
                onThemeChange={setTheme}
                onOpenUrl={openUrl}
                droppedFiles={personaDroppedFiles}
                onConsumeDroppedFiles={() => setPersonaDroppedFiles([])}
              />
            )}
          </div>

          <div
            style={{
              display: tab === "room" ? "flex" : "none",
              flex: 1,
              minHeight: 0,
            }}
          >
            {(tab === "room" || roomMounted) && (
              <Room3DView onToast={showToast} active={tab === "room"} />
            )}
          </div>

          {tab === "mcp" && (
            <McpSettingsView
              status={mcpStatus}
              busy={mcpBusy}
              onToggle={toggleMcpServer}
              onRefreshStatus={refreshMcpStatus}
              onOpenUrl={openUrl}
              onCopy={copyText}
              showToast={showToast}
            />
          )}

          {tab === "logs" && (
            <>
              <div className="view-header">
                <div className="view-header-top">
                  <h1 className="view-title">활동 로그</h1>
                  <span className="view-subtitle">최근 이벤트 {events.length}건</span>
                  <div style={{ marginLeft: "auto" }} className="card-row">
                    <button className="btn sm" onClick={() => void loadEvents()}>
                      <IconRefresh size={13} /> 새로고침
                    </button>
                    <button className="btn sm danger" onClick={() => void clearEvents()} disabled={events.length === 0}>
                      <IconBroom size={13} /> 로그 초기화
                    </button>
                  </div>
                </div>
              </div>

              <div className="log-table">
                {events.length > 0 ? (
                  events.map((e) => (
                    <div key={e.id} className="log-line">
                      <span className="log-time">{fmtLogTime(e.at)}</span>
                      <span className="log-state">{e.state ?? "-"}</span>
                      <span className="log-msg">{e.message ?? ""}</span>
                    </div>
                  ))
                ) : (
                  <div className="empty-state">
                    <div className="empty-icon">
                      <IconLogs size={20} />
                    </div>
                    <div className="empty-title">기록된 이벤트가 없습니다</div>
                  </div>
                )}
              </div>
            </>
          )}

          {tab === "guide" && (
            <>
              <div className="view-header">
                <div className="view-header-top">
                  <h1 className="view-title">사용 설명서</h1>
                  <span className="view-subtitle">자막 생성 파이프라인 · 페르소나 채팅 · 단축키 안내</span>
                </div>
              </div>

              <div className="page-scroll">
                <div className="card">
                  <div className="card-head">
                    <IconSpark size={15} /> 자막은 이렇게 만들어집니다
                  </div>
                  <ol className="guide-list">
                    <li className="guide-step">
                      <span className="guide-num">1</span>
                      <div className="guide-step-body">
                        <strong>수집</strong> — 미디어 파일·폴더·유튜브 링크를 작업 큐에 추가합니다.
                        같은 이름의 자막(<span className="guide-code">.ko.srt</span>{" "}
                        <span className="guide-code">.srt</span>{" "}
                        <span className="guide-code">.smi</span>{" "}
                        <span className="guide-code">.vtt</span>{" "}
                        <span className="guide-code">.ass</span>{" "}
                        <span className="guide-code">.ssa</span>)이 이미 있으면 건너뜁니다.
                      </div>
                    </li>
                    <li className="guide-step">
                      <span className="guide-num">2</span>
                      <div className="guide-step-body">
                        <strong>계획 · 추출</strong> — ffmpeg로 전사용 64kbps MP3(24kHz)를 만듭니다.
                        3시간이 넘는 영상은 음성이 끊기는 지점(VAD)을 찾아 2개 파트로 나누고,
                        6시간이 넘으면 작업을 차단합니다.
                      </div>
                    </li>
                    <li className="guide-step">
                      <span className="guide-num">3</span>
                      <div className="guide-step-body">
                        <strong>전송</strong> — 전용 Chrome(숨김)에서 Gemini Spark에 MP3를 업로드하고{" "}
                        <span className="guide-code">/srt</span> 스킬을 호출해 자막 생성을 요청합니다.
                      </div>
                    </li>
                    <li className="guide-step">
                      <span className="guide-num">4</span>
                      <div className="guide-step-body">
                        <strong>수신</strong> — Google Drive에 도착한 SRT를 rclone으로 회수합니다.
                        파트로 나뉜 자막은 타임코드를 이어 붙여 하나로 병합한 뒤 원본 미디어 옆에
                        저장하고, 임시 MP3는 즉시 삭제합니다.
                      </div>
                    </li>
                    <li className="guide-step">
                      <span className="guide-num">5</span>
                      <div className="guide-step-body">
                        <strong>검수</strong> — ffmpeg VAD 음성 구간과 자막 큐를 대조해 커버리지와
                        싱크 오차를 숫자로 보여줍니다. (도구 → 자막 검수)
                      </div>
                    </li>
                  </ol>
                </div>

                <div className="card">
                  <div className="card-head">
                    <IconPersonaChat size={15} /> 페르소나 채팅 — 일반 채팅과 다른 점
                  </div>
                  <div className="guide-kv">
                    <span className="k">Gemini 웹 세션</span>
                    <span className="v">
                      별도 API 키·과금 없이 전용 Chrome(잠수함)의 Google Gemini 웹 세션을 직접 유지하며 실시간 스트리밍합니다.
                    </span>
                    <span className="k">MCP PC 제어</span>
                    <span className="v">
                      일반 대화와 달리 내장 MCP 서버(<span className="guide-code">mcpsrt</span>)와 연동해 명령 실행·시스템 진단·화면 공유·CUA GUI 제어·자막 큐 작업까지 대화 중 직접 수행합니다.
                    </span>
                    <span className="k">장기 기억 · 압축</span>
                    <span className="v">
                      세션과 별개로 로컬 SQLite에 기억을 영구 축적하며, 대화가 길어지면 기억만 압축해 새 Gemini 세션으로 속도를 회복합니다.
                    </span>
                    <span className="k">티키타카 · 예약 큐</span>
                    <span className="v">
                      대화 중에도 페르소나를 즉시 갈아입힐 수 있고, MCP 도구 실행·응답 대기 중에도 다음 메시지를 예약 대기열로 이어 보낼 수 있습니다.
                    </span>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">
                    <IconQueue size={15} /> 작업 큐는 앱과 별도로 관리됩니다
                  </div>
                  <div className="guide-kv">
                    <span className="k">재시작해도 유지</span>
                    <span className="v">
                      작업 목록과 진행 상태는 로컬 DB(SQLite)에 저장되므로, 앱을 껐다 켜도 그대로 이어집니다.
                    </span>
                    <span className="k">진행 중 작업</span>
                    <span className="v">
                      재시작 시 자동 재조정됩니다. 전송 중이던 작업은 발송 기록이 있으면 자막 수신부터, 없으면 재전송 대기로 돌아갑니다.
                    </span>
                    <span className="k">강제 종료</span>
                    <span className="v">앱이 비정상 종료되어도 등록된 큐는 사라지지 않습니다.</span>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">
                    <IconQueue size={15} /> 작업 상태 읽는 법
                  </div>
                  <div className="guide-kv">
                    <span className="k">ingested</span>
                    <span className="v">큐에 등록됨 · 오디오 계획 대기</span>
                    <span className="k">planned</span>
                    <span className="v">분할·추출 계획 수립 완료</span>
                    <span className="k">extracted</span>
                    <span className="v">MP3 추출 완료 · 전송 대기</span>
                    <span className="k">dispatching</span>
                    <span className="v">Gemini Spark로 전송 중</span>
                    <span className="k">sent</span>
                    <span className="v">전송 완료 · 자막 수신 대기</span>
                    <span className="k">harvested</span>
                    <span className="v">자막 수신·병합·저장 완료</span>
                    <span className="k">retry_wait</span>
                    <span className="v">잠시 후 자동 재시도 대기</span>
                    <span className="k">held_quota · held_account</span>
                    <span className="v">사용량·계정 문제로 보류</span>
                    <span className="k">needs_reconcile</span>
                    <span className="v">전송 여부 확인 필요 · Drive 재조회</span>
                    <span className="k">blocked · policy_blocked</span>
                    <span className="v">오류 또는 정책으로 차단</span>
                    <span className="k">canceled · skipped</span>
                    <span className="v">취소되었거나 건너뜀</span>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">
                    <IconCheckCircle size={15} /> 자막 품질을 지키는 규칙
                  </div>
                  <div className="guide-kv">
                    <span className="k">기존 자막</span>
                    <span className="v">같은 이름의 자막이 있으면 새로 만들지 않습니다.</span>
                    <span className="k">화자 태그</span>
                    <span className="v">man1 · woman1 같은 태그와 타임코드를 병합 시 그대로 보존합니다.</span>
                    <span className="k">파트 병합</span>
                    <span className="v">이전 파트의 길이만큼 타임코드를 밀어 끊김 없이 이어 붙입니다.</span>
                    <span className="k">임시 MP3</span>
                    <span className="v">수신 즉시 삭제하고, 실패분은 48시간 뒤 자동 정리합니다.</span>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">
                    <IconTools size={15} /> 자주 묻는 것
                  </div>
                  <div className="guide-kv">
                    <span className="k">Chrome 로그인</span>
                    <span className="v">사이드바의 [로그인 열기] 또는 상단 Chrome 칩을 사용합니다.</span>
                    <span className="k">모델 선택</span>
                    <span className="v">계정 · 스킬 → 모델 선택 전략에서 바꿀 수 있습니다.</span>
                    <span className="k">유튜브 링크</span>
                    <span className="v">링크 추가 모달에서 자막 파일 없이 추가하면 Spark 생성 후 한글 자막 오버레이 HTML도 함께 만듭니다.</span>
                    <span className="k">6시간 초과</span>
                    <span className="v">한 번에 처리할 수 없으니 구간을 나눠 작업하세요.</span>
                    <span className="k">출력 위치</span>
                    <span className="v">원본 미디어와 같은 폴더에 <span className="guide-code">이름.srt</span>로 저장됩니다.</span>
                  </div>
                </div>

                <div className="card">
                  <div className="card-head">
                    <IconSpark size={15} /> 키보드 단축키 (korea.srt.py 연동)
                  </div>
                  <div className="guide-kv">
                    <span className="k"><span className="guide-code">C</span> / <span className="guide-code">E</span> / <span className="guide-code">H</span></span>
                    <span className="v">선택 항목 자막 만들기(C) · 음원 추출(E) · 수신 확인(H)</span>
                    <span className="k"><span className="guide-code">F</span> / <span className="guide-code">D</span> / <span className="guide-code">L</span></span>
                    <span className="v">파일 추가(F) · 폴더 추가(D) · 유튜브 링크 추가(L)</span>
                    <span className="k"><span className="guide-code">P</span> / <span className="guide-code">O</span> / <span className="guide-code">V</span> / <span className="guide-code">T</span></span>
                    <span className="v">팟플 추적 토글(P) · 폴더 열기(O) · 자막 VAD 검수(V) · 완료큐 정리(T)</span>
                    <span className="k"><span className="guide-code">↑↓</span> · <span className="guide-code">J/K</span> · <span className="guide-code">Space</span></span>
                    <span className="v">목록 이동 · Space로 다중 선택 토글 · Enter로 재생</span>
                    <span className="k"><span className="guide-code">/</span> · <span className="guide-code">1~9</span> · <span className="guide-code">Ctrl+K</span></span>
                    <span className="v">검색창 포커스(/) · 탭 빠른 이동(1~9, 6=MCP 서버, 9=페르소나 채팅) · 명령 팔레트(Ctrl+K)</span>
                    <span className="k"><span className="guide-code">Ctrl+W</span> · <span className="guide-code">×</span></span>
                    <span className="v">창 닫기 (MCP 가동 중엔 트레이로 숨김)</span>
                    <span className="k"><span className="guide-code">××</span></span>
                    <span className="v">트레이로 숨기지 않고 MCP·DB 정리 후 앱 즉시 완전 종료</span>
                  </div>
                </div>
              </div>
            </>
          )}

          {/* 우클릭 컨텍스트 메뉴 (탐색기식 빠른 작업) */}
          {ctxMenu && (
            <div
              className="ctx-backdrop"
              onClick={() => setCtxMenu(null)}
              onContextMenu={(e) => {
                e.preventDefault();
                setCtxMenu(null);
              }}
            >
              <div
                className="ctx-menu"
                style={{ left: ctxMenu.x, top: ctxMenu.y }}
                onClick={(e) => e.stopPropagation()}
              >
                <button
                  className="ctx-item"
                  disabled={busy || ctxMenu.row.state === "harvested"}
                  onClick={() => {
                    setSelectedIds([ctxMenu.row.id]);
                    void dispatch([ctxMenu.row]);
                    setCtxMenu(null);
                  }}
                >
                  <IconSpark size={14} /> 자막 만들기
                </button>
                <div className="ctx-sep" />
                <button
                  className="ctx-item"
                  disabled={ctxMenu.row.path.startsWith("http")}
                  onClick={() => {
                    void playMedia(ctxMenu.row.path);
                    setCtxMenu(null);
                  }}
                >
                  <IconPlay size={14} /> 미디어 재생
                </button>
                <button
                  className="ctx-item"
                  disabled={!ctxMenu.row.chat_url}
                  onClick={() => {
                    if (ctxMenu.row.chat_url) void openUrl(ctxMenu.row.chat_url);
                    setCtxMenu(null);
                  }}
                >
                  <IconGlobe size={14} /> 대화 열기 (진행 상황)
                </button>
                <button
                  className="ctx-item danger"
                  disabled={!ctxMenu.row.chat_url}
                  onClick={() => {
                    void deleteChat(ctxMenu.row.id);
                    setCtxMenu(null);
                  }}
                >
                  <IconBroom size={14} /> 대화 내역 삭제
                </button>
                <button
                  className="ctx-item"
                  disabled={ctxMenu.row.path.startsWith("http")}
                  onClick={() => {
                    void openInExplorer(ctxMenu.row.path);
                    setCtxMenu(null);
                  }}
                >
                  <IconFolderOpen size={14} /> 폴더 열기
                </button>
                <button
                  className="ctx-item"
                  disabled={!ctxMenu.row.existing_srt}
                  onClick={() => {
                    if (ctxMenu.row.existing_srt) void openInExplorer(ctxMenu.row.existing_srt);
                    setCtxMenu(null);
                  }}
                >
                  <IconFilePlus size={14} /> 자막 폴더 열기
                </button>
                <button
                  className="ctx-item"
                  onClick={() => {
                    void copyText(ctxMenu.row.path, "파일 경로");
                    setCtxMenu(null);
                  }}
                >
                  <IconCopy size={14} /> 경로 복사
                </button>
                <div className="ctx-sep" />
                <button
                  className="ctx-item"
                  disabled={busy || ctxMenu.row.state === "harvested"}
                  onClick={() => {
                    void finishEmpty([ctxMenu.row.id]);
                    setCtxMenu(null);
                  }}
                >
                  <IconCheckCircle size={14} /> 빈 자막으로 완료
                </button>
                <button
                  className="ctx-item"
                  disabled={busy || !ctxMenu.row.existing_srt}
                  onClick={() => {
                    void reviewSubtitle(ctxMenu.row);
                    setCtxMenu(null);
                  }}
                >
                  <IconCheckCircle size={14} /> 자막 검수
                </button>
                <button
                  className="ctx-item danger"
                  onClick={() => {
                    void deleteSelected([ctxMenu.row.id]);
                    setCtxMenu(null);
                  }}
                >
                  <IconBroom size={14} /> 큐에서 제거
                </button>
              </div>
            </div>
          )}

          {/* Floating Fluent InfoBar Toast Stack */}
          {toasts.length > 0 && (
            <div className="toast-stack" role="status" aria-live="polite">
              {toasts.map((t) => (
                <div key={t.id} className={`toast ${t.kind}`}>
                  <span>{t.text}</span>
                  <button className="toast-close" onClick={() => dismissToast(t.id)} aria-label="닫기">
                    <IconClose size={11} />
                  </button>
                </div>
              ))}
            </div>
          )}
        </main>
      </div>

      {/* Native-style Windows Status Bar */}
      <footer className="statusbar">
        <span className="status-item">전체 {stats.total}</span>
        <span className="status-sep" />
        <span className="status-item">진행·대기 {stats.active}</span>
        <span className="status-sep" />
        <span className="status-item">완료 {stats.harvested}</span>
        <span className="status-sep" />
        <span className="status-item">수신 대기 {stats.sent}</span>
        {stats.issue > 0 && (
          <>
            <span className="status-sep" />
            <span className="status-item" style={{ color: "var(--warning)" }}>
              보류·오류 {stats.issue}
            </span>
          </>
        )}
        <span className="statusbar-spacer" />
        <span className="status-item">{busy ? "작업 처리 중…" : "준비됨"}</span>
      </footer>

      {/* Drag & Drop Overlay */}
      {dragging && (
        <div className="drop-overlay">
          <div className="empty-icon" style={{ width: 60, height: 60 }}>
            <IconFolderPlus size={28} />
          </div>
          <div className="drop-overlay-title">
            {tab === "persona" ? "여기에 이미지를 놓으세요" : "여기에 파일 또는 폴더를 놓으세요"}
          </div>
          <div className="drop-overlay-sub">
            {tab === "persona"
              ? "페르소나 채팅 입력창에 사진이 바로 첨부됩니다"
              : "미디어 파일을 자동으로 스캔해 작업 큐에 추가합니다"}
          </div>
        </div>
      )}

      {/* Google Drive rclone 웹 설정 모달 (콘솔 없이 즉시 수정·저장) */}
      {rcloneModalOpen && (
        <div className="modal-backdrop" onClick={() => setRcloneModalOpen(false)}>
          <div className="modal-dialog" style={{ width: 580, maxWidth: "92vw" }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <h2 className="modal-title">
                <IconUsers size={16} /> 구글 드라이브 계정 설정
              </h2>
              <button className="toast-close" onClick={() => setRcloneModalOpen(false)} aria-label="닫기">
                <IconClose size={12} />
              </button>
            </div>

            <div className="modal-body" style={{ gap: 12 }}>
              <div className="card-row" style={{ justifyContent: "space-between" }}>
                <div className="card-row" style={{ gap: 6 }}>
                  <button
                    className={`btn sm ${rcloneModalTab === "list" ? "primary" : ""}`}
                    onClick={() => setRcloneModalTab("list")}
                  >
                    구글 드라이브 목록
                  </button>
                  <button
                    className={`btn sm ${rcloneModalTab === "conf" ? "primary" : ""}`}
                    onClick={() => setRcloneModalTab("conf")}
                  >
                    rclone.conf 직접 편집
                  </button>
                </div>
                <button
                  className="btn sm"
                  onClick={() => void addRcloneAccount()}
                  disabled={rcloneBusyMsg != null || rcloneSaving}
                >
                  {rcloneBusyMsg ?? "+ 새 구글 계정 연결"}
                </button>
              </div>

              {rcloneModalTab === "list" ? (
                <>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6, maxHeight: 280, overflowY: "auto" }}>
                    {(() => {
                      const driveList = (rcloneDetails?.entries ?? []).filter((e) => e.kind === "drive");
                      if (driveList.length === 0) {
                        return (
                          <div className="card-desc">
                            등록된 Google Drive 계정이 없습니다. 우측 상단 <strong>+ 새 구글 계정 연결</strong>을 눌러 추가하세요.
                          </div>
                        );
                      }
                      return driveList.map((entry) => (
                        <div
                          key={entry.name}
                          className="account-row"
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            padding: "8px 12px",
                            borderRadius: 10,
                            border: "1px solid var(--border-subtle)",
                            background: entry.is_active ? "var(--accent-soft)" : "var(--bg-card)",
                          }}
                        >
                          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                            <span className="mono" style={{ fontWeight: 600 }}>{entry.name}:</span>
                            {entry.is_active && <span className="chip chip-harvested">사용 중</span>}
                          </div>
                          <div className="card-row" style={{ gap: 6 }}>
                            {!entry.is_active && (
                              <button
                                className="btn sm primary"
                                disabled={rcloneSaving}
                                onClick={() => void selectRcloneRemote(entry.name)}
                              >
                                선택 적용
                              </button>
                            )}
                            <button
                              className={`btn sm ${armedRcloneDel === entry.name ? "danger" : ""}`}
                              disabled={rcloneSaving}
                              onClick={() => {
                                if (armedRcloneDel !== entry.name) {
                                  setArmedRcloneDel(entry.name);
                                } else {
                                  void deleteRcloneRemote(entry.name);
                                }
                              }}
                              title={armedRcloneDel === entry.name ? "한 번 더 누르면 rclone.conf에서 삭제" : "계정 삭제"}
                            >
                              {armedRcloneDel === entry.name ? "삭제 확인" : "삭제"}
                            </button>
                          </div>
                        </div>
                      ));
                    })()}
                  </div>

                  <div className="modal-field">
                    <label className="modal-label">기대 구글 이메일 (수신 계정 일치 확인용)</label>
                    <div className="card-row">
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        placeholder="example@gmail.com"
                        value={rcloneEditEmail}
                        onChange={(e) => setRcloneEditEmail(e.target.value)}
                      />
                      <button
                        className="btn sm"
                        disabled={rcloneSaving}
                        onClick={() => void saveRcloneConf()}
                      >
                        이메일 저장
                      </button>
                    </div>
                  </div>
                </>
              ) : (
                <div className="modal-field">
                  <label className="modal-label mono" style={{ fontSize: 12 }}>
                    {rcloneDetails?.conf_path ?? "rclone.conf"}
                  </label>
                  <textarea
                    className="input mono"
                    style={{ minHeight: 260, fontSize: 12.5, lineHeight: 1.5, resize: "vertical" }}
                    spellCheck={false}
                    value={rcloneEditConf}
                    onChange={(e) => setRcloneEditConf(e.target.value)}
                  />
                </div>
              )}
            </div>

            <div className="modal-foot">
              <button className="btn" onClick={() => setRcloneModalOpen(false)}>
                닫기
              </button>
              {rcloneModalTab === "conf" && (
                <button className="btn primary" disabled={rcloneSaving} onClick={() => void saveRcloneConf()}>
                  {rcloneSaving ? "저장 중…" : "환경파일 즉시 저장"}
                </button>
              )}
            </div>
          </div>
        </div>
      )}

      {/* YouTube Link + Overlay HTML Modal */}
      {linkModalOpen && (
        <div className="modal-backdrop" onClick={() => setLinkModalOpen(false)}>
          <div className="modal-dialog" onClick={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <h2 className="modal-title">
                <IconLink size={16} /> 유튜브 링크 추가 · 한글 자막 오버레이 HTML
              </h2>
              <button className="toast-close" onClick={() => setLinkModalOpen(false)} aria-label="닫기">
                <IconClose size={12} />
              </button>
            </div>

            <div className="modal-body">
              <div className="modal-field">
                <label className="modal-label">유튜브 링크 또는 11자리 영상 ID</label>
                <input
                  className="input"
                  placeholder="https://www.youtube.com/watch?v=... 또는 https://youtu.be/..."
                  value={ytUrl}
                  onChange={(e) => setYtUrl(e.target.value)}
                  autoFocus
                />
              </div>

              <div className="modal-field">
                <label className="modal-label">자막 파일 (.srt / .vtt) — 오버레이 HTML 생성 시 선택</label>
                <div className="card-row">
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    placeholder="비워두고 [작업 큐에 추가]하면 Spark로 자막 생성 후 HTML 자동 생성"
                    value={ytSrtPath}
                    onChange={(e) => setYtSrtPath(e.target.value)}
                  />
                  <button className="btn" onClick={() => void pickSrtFile()}>
                    찾아보기
                  </button>
                </div>
              </div>

              {!ytSrtPath.trim() && (
                <div className="modal-field">
                  <label className="modal-label">또는 SRT 자막 텍스트 직접 붙여넣기 (선택)</label>
                  <textarea
                    className="modal-textarea"
                    placeholder={"1\n00:00:01,000 --> 00:00:03,500\n안녕하세요, 한글 자막 오버레이입니다."}
                    value={ytSrtText}
                    onChange={(e) => setYtSrtText(e.target.value)}
                  />
                </div>
              )}

              {ytHtmlResult && (
                <div className="html-result-box">
                  <div className="card-head" style={{ fontSize: 13 }}>
                    <span style={{ color: "var(--success)" }}>HTML 생성 완료</span>
                    <span className="view-subtitle">
                      {ytHtmlResult.title} · 자막 {ytHtmlResult.cue_count}큐
                    </span>
                  </div>
                  <div className="prop-val mono">{ytHtmlResult.html_path}</div>
                  <div className="card-row">
                    <button
                      className="btn primary sm"
                      onClick={() => void copyText(ytHtmlResult.html_source, "오버레이 HTML 소스")}
                    >
                      <IconCopy size={13} /> HTML 소스 복사
                    </button>
                    <button
                      className="btn sm"
                      onClick={() => void openOverlayPreview(ytHtmlResult.html_path)}
                    >
                      <IconGlobe size={13} /> 브라우저 미리보기
                    </button>
                    <button
                      className="btn sm"
                      onClick={() => void openInExplorer(ytHtmlResult.html_path)}
                    >
                      <IconFolderOpen size={13} /> 폴더 열기
                    </button>
                  </div>
                  <details>
                    <summary>생성된 HTML 소스 미리보기 ({ytHtmlResult.html_source.length.toLocaleString()}자)</summary>
                    <pre className="skill-pre">{ytHtmlResult.html_source.slice(0, 6000)}</pre>
                  </details>
                </div>
              )}
            </div>

            <div className="modal-foot">
              <button className="btn" onClick={() => setLinkModalOpen(false)}>
                닫기
              </button>
              <button
                className="btn"
                onClick={() => void addYoutubeLinkToQueue()}
                disabled={busy || !ytUrl.trim()}
                title="유튜브 링크를 작업 큐에 넣어 Spark로 자막 생성 후 HTML까지 자동 생성"
              >
                <IconSpark size={14} /> 작업 큐에 추가
              </button>
              <button
                className="btn primary"
                onClick={() => void generateYoutubeHtml()}
                disabled={busy || !ytUrl.trim() || (!ytSrtPath.trim() && !ytSrtText.trim())}
                title="선택한 SRT로 유튜브 한글 자막 오버레이 독립 HTML 즉시 생성"
              >
                <IconCode size={14} /> 오버레이 HTML 생성
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Command Palette (Ctrl+K) */}
      {cmdOpen && (() => {
        const allCmds = [
          { id: "files", label: "파일 추가", kbd: "F", run: () => void pickFiles(), disabled: busy },
          { id: "folder", label: "폴더 추가", kbd: "D", run: () => void pickFolder(), disabled: busy },
          { id: "link", label: "유튜브 링크 추가 · 오버레이 HTML", kbd: "L", run: () => openLinkModal(), disabled: false },
          { id: "dispatch", label: "선택 항목 자막 만들기", kbd: "C", run: () => void dispatch(), disabled: busy || !selected },
          { id: "harvest", label: "지금 수신 확인", kbd: "H", run: () => void harvest(), disabled: busy },
          { id: "prepare", label: "음원 추출 실행", kbd: "E", run: () => void prepare(), disabled: busy || rows.length === 0 },
          { id: "review", label: "선택 항목 자막 VAD 검수", kbd: "V", run: () => void reviewSubtitle(), disabled: busy || !selectedRows.some((r) => r.existing_srt) },
          { id: "explorer", label: "선택 항목 폴더 열기", kbd: "O", run: () => { if (selected && !selected.path.startsWith("http")) void openInExplorer(selected.path); }, disabled: !selected || selected.path.startsWith("http") },
          { id: "pot", label: potTrack ? "팟플 추적 끄기" : "팟플 추적 켜기", kbd: "P", run: () => togglePotTrack(), disabled: false },
          { id: "clear-done", label: "완료큐 정리", kbd: "T", run: () => void clearCompleted(), disabled: stats.done === 0 },
          {
            id: "theme",
            label:
              theme === "muse"
                ? "스킨 전환: 밝게 (현재: 뮤즈)"
                : theme === "light"
                  ? "스킨 전환: 이슈미터 (현재: 밝게)"
                  : theme === "issuemeter"
                    ? "스킨 전환: 어둡게 (현재: 이슈미터)"
                    : "스킨 전환: 뮤즈 (현재: 어둡게)",
            kbd: "", 
            run: () =>
              setTheme((t) =>
                t === "muse" ? "light" : t === "light" ? "issuemeter" : t === "issuemeter" ? "dark" : "muse"
              ),
            disabled: false,
          },
          { id: "chrome", label: chrome?.running ? "Chrome 창 모드 전환 (보이기/숨기기/잠수함)" : "Chrome 로그인 창 열기", kbd: "", run: () => (chrome?.running ? void toggleVisible() : void openChrome(true)), disabled: false },
          { id: "mcp-toggle", label: mcpStatus?.running ? "MCP 서버 끄기" : "MCP 서버 켜기", kbd: "", run: () => void toggleMcpServer(), disabled: mcpBusy },
          { id: "mcp-copy", label: "MCP URL 복사 (Google Tasks용)", kbd: "", run: () => { if (mcpStatus?.public_mcp_url) void copyText(mcpStatus.public_mcp_url, "Google Tasks MCP URL"); }, disabled: !mcpStatus?.running || !mcpStatus.public_mcp_url },
          { id: "tab-queue", label: "이동: 작업 큐", kbd: "1", run: () => { setTab("queue"); setFilter("all"); }, disabled: false },
          { id: "tab-running", label: "이동: 작업중", kbd: "2", run: () => { setTab("queue"); setFilter("running"); }, disabled: false },
          { id: "tab-inbox", label: "이동: 완료 · 수신함", kbd: "3", run: () => setTab("inbox"), disabled: false },
          { id: "tab-accounts", label: "이동: 계정 · 스킬", kbd: "4", run: () => setTab("accounts"), disabled: false },
          { id: "tab-tools", label: "이동: 도구", kbd: "5", run: () => setTab("tools"), disabled: false },
          { id: "tab-mcp", label: "이동: MCP 서버 설정", kbd: "6", run: () => setTab("mcp"), disabled: false },
          { id: "tab-logs", label: "이동: 활동 로그", kbd: "7", run: () => setTab("logs"), disabled: false },
          { id: "tab-guide", label: "이동: 사용 설명서", kbd: "8", run: () => setTab("guide"), disabled: false },
          { id: "tab-persona", label: "이동: 페르소나 채팅", kbd: "9", run: () => setTab("persona"), disabled: false },
          { id: "sel-all", label: "작업 큐 전체 선택", kbd: "Ctrl+A", run: () => { setTab("queue"); setSelectedIds(tableRows.map((r) => r.original.id)); }, disabled: tableRows.length === 0 },
          { id: "sweep", label: "임시 MP3 캐시 정리", kbd: "", run: () => void sweep(), disabled: false },
        ];
        const q = cmdQuery.trim().toLowerCase();
        const visibleCmds = q ? allCmds.filter((c) => c.label.toLowerCase().includes(q)) : allCmds;
        const safeIdx = Math.min(cmdIdx, Math.max(0, visibleCmds.length - 1));
        return (
          <div className="modal-backdrop" onClick={() => setCmdOpen(false)}>
            <div className="cmd-dialog" onClick={(e) => e.stopPropagation()}>
              <div className="cmd-input-wrap">
                <IconSearch size={15} />
                <input
                  className="cmd-input"
                  placeholder="실행할 명령이나 이동할 화면을 검색하세요…"
                  value={cmdQuery}
                  autoFocus
                  onChange={(e) => {
                    setCmdQuery(e.target.value);
                    setCmdIdx(0);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowDown") {
                      e.preventDefault();
                      setCmdIdx((i) => Math.min(visibleCmds.length - 1, i + 1));
                    } else if (e.key === "ArrowUp") {
                      e.preventDefault();
                      setCmdIdx((i) => Math.max(0, i - 1));
                    } else if (e.key === "Enter" && visibleCmds[safeIdx] && !visibleCmds[safeIdx].disabled) {
                      e.preventDefault();
                      const chosen = visibleCmds[safeIdx];
                      setCmdOpen(false);
                      chosen.run();
                    }
                  }}
                />
                <span className="cmd-kbd">Esc</span>
              </div>
              <div className="cmd-list">
                {visibleCmds.length > 0 ? (
                  visibleCmds.map((c, idx) => (
                    <button
                      key={c.id}
                      className={`cmd-item ${idx === safeIdx ? "active" : ""}`}
                      disabled={c.disabled}
                      onMouseEnter={() => setCmdIdx(idx)}
                      onClick={() => {
                        setCmdOpen(false);
                        c.run();
                      }}
                    >
                      <span>{c.label}</span>
                      {c.kbd && <span className="cmd-kbd">{c.kbd}</span>}
                    </button>
                  ))
                ) : (
                  <div className="cmd-empty">일치하는 명령이 없습니다.</div>
                )}
              </div>
            </div>
          </div>
        );
      })()}
    </div>
  );
}
