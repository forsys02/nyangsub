import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type { McpStatus } from "./McpSettingsView";
import { PersonaMarkdown } from "./PersonaMarkdown";
import { claimVoice, museVoiceTimeoutMs, registerVoiceOwner, splitSpeechChunks, unregisterVoiceOwner } from "./voiceBus";
import { cleanSessionTitle, filterSystemMemoMessages } from "./memoFilter";
import { TypingIndicator } from "./TypingIndicator";
import { PersonaSceneBox, stripSceneTag } from "./PersonaSceneBox";
// 목소리 테스트 샘플: 목소리마다 5초짜리 공통 샘플을 앱에 포함해 둔다.
// 페르소나별 지정 없이, 호출 시 생성하지 않고 바로 재생한다.
const VOICE_SAMPLE_MODULES = import.meta.glob<string>("./assets/voice-samples/*.mp3", {
  eager: true,
  query: "?url",
  import: "default",
});
const VOICE_SAMPLE_URLS: Record<string, string> = {};
for (const [path, url] of Object.entries(VOICE_SAMPLE_MODULES)) {
  const name = path.split("/").pop()?.replace(/\.mp3$/, "");
  if (name) VOICE_SAMPLE_URLS[name] = url;
}
function voiceSampleUrl(voiceId: string): string | null {
  const key = voiceId.startsWith("muse:") ? `muse-${voiceId.slice(5)}` : voiceId;
  return VOICE_SAMPLE_URLS[key] ?? null;
}

interface PendingQueuedTurn {
  id: number;
  sessionId: string;
  text: string;
  requestImage: boolean;
  shareScreen: boolean;
  forceMcp: boolean | null;
  attachedImagePath: string | null;
  attachedImagePreview: string | null;
  editTargetId: number | null;
}

export interface PersonaSession {
  id: string;
  title: string;
  persona_name: string;
  persona_prompt: string;
  chat_url: string | null;
  voice: string;
  voice_rate: string;
  accent_color: string;
  avatar_path: string | null;
  speech_style: string;
  reply_length: string;
  model_speed: string;
  mcp_mode: string;
  auto_allow_mcp: boolean;
  pinned: boolean;
  greeting: string | null;
  created_at: string;
  updated_at: string;
  engine?: string;
}

export interface ToolCallRecord {
  name: string;
  preview: string;
  ok: boolean;
  duration_ms: number;
}

export interface PersonaMessage {
  id: number;
  session_id: string;
  role: "user" | "assistant" | string;
  content: string;
  image_path: string | null;
  image_tag: string | null;
  tool_calls_json: string | null;
  created_at: string;
}

export interface PersonaPreset {
  id: string;
  name: string;
  tagline: string;
  category: string;
  prompt: string;
  greeting: string;
  voice: string;
  voice_rate: string;
  accent_color: string;
  speech_style: string;
  is_builtin: boolean;
  created_at: string;
  updated_at: string;
  engine?: string;
}

export interface PersonaMemory {
  id: number;
  scope: string;
  category: string;
  content: string;
  importance: number;
  created_at: string;
  updated_at: string;
}

interface VoiceOption {
  id: string;
  label: string;
  gender: string;
  style: string;
}

interface PersonaStreamPayload {
  session_id: string;
  phase: string;
  partial_text: string;
  status_label: string;
  tool_calls: ToolCallRecord[];
  elapsed_ms: number;
}

interface PersonaTurnResult {
  user_message: PersonaMessage;
  assistant_message: PersonaMessage;
  chat_url: string | null;
  voice_data_url?: string | null;
  elapsed_ms: number;
  used_mcp: boolean;
  tool_calls: ToolCallRecord[];
}

interface ChromeMini {
  running: boolean;
  visible: boolean;
  mode?: string;
  port: number | null;
  login: string;
}

interface Props {
  onToast: (text: string, kind?: "info" | "success" | "error", durationMs?: number) => void;
  mcpStatus: McpStatus | null;
  chrome: ChromeMini | null;
  onOpenMcp: () => void;
  onToggleMcp: () => Promise<void>;
  onOpenChrome: (visible: boolean) => Promise<void>;
  onRefreshChrome?: () => void;
  fontSize: "small" | "medium" | "large";
  onFontSizeChange: (v: "small" | "medium" | "large") => void;
  theme: "light" | "muse" | "issuemeter" | "dark";
  onThemeChange: (v: "light" | "muse" | "issuemeter" | "dark") => void;
  onOpenUrl: (url: string) => Promise<void>;
  droppedFiles: string[];
  onConsumeDroppedFiles: () => void;
}

const DEFAULT_ACCENT = "#e8624a";

const ACCENT_COLORS = [
  DEFAULT_ACCENT,
  "#f59e0b",
  "#ec4899",
  "#8b5cf6",
  "#6366f1",
  "#0ea5e9",
  "#10b981",
  "#14b8a6",
];

const CATEGORY_LABEL: Record<string, string> = {
  her: "Her · 감성",
  companion: "일상 · 동반자",
  character: "캐릭터",
  expert: "전문가 · 지식",
  custom: "내 프리셋",
};

const QUICK_STARTERS = [
  { label: "👁️ 지금 내 화면 봐줘", text: "지금 내 PC 화면 같이 보면서 얘기해 줘!", screen: true, mcp: false },
  { label: "🎬 팟플 재생 확인", text: "지금 팟플레이어에서 내가 뭘 보고 있는지 확인해 줘", screen: false, mcp: true },
  { label: "💻 PC 상태 체크", text: "내 PC CPU, 메모리, 디스크 용량 상태 가볍게 체크해 줘", screen: false, mcp: true },
  { label: "📋 자막 큐 보기", text: "냥자막 작업 큐 상태랑 Gemini 사용량 알려줘", screen: false, mcp: true },
];

const IMG_EXTS = new Set(["png", "jpg", "jpeg", "webp", "gif", "bmp"]);

function formatTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  return d.toLocaleTimeString("ko-KR", { hour: "2-digit", minute: "2-digit" });
}

function hasBatchim(word: string): boolean {
  const trimmed = word.trim();
  if (!trimmed) return false;
  const code = trimmed.charCodeAt(trimmed.length - 1);
  if (code >= 0xac00 && code <= 0xd7a3) {
    return (code - 0xac00) % 28 !== 0;
  }
  return false;
}

function josa(word: string, withBatchim: string, withoutBatchim: string): string {
  return `${word}${hasBatchim(word) ? withBatchim : withoutBatchim}`;
}

function cleanTextForSpeech(text: string): string {
  return text
    .replace(/```svg[\s\S]*?```/gi, " ")
    .replace(/<svg[\s\S]*?<\/svg>/gi, " ")
    .replace(/\s*\[장면:[^\]]*\]\s*/g, " ")
    .replace(/```[\s\S]*?```/g, " 코드 블록 ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, "$1")
    .replace(/https?:\/\/\S+/g, "링크")
    .replace(/\s*\|\|\s*/g, " ")
    // 취소선(~~)만 풀고, TTS 억양을 살리는 물결표(~)·느낌표(!/!!)·말줄임표(...)·물음표(?/?!)는 보존
    .replace(/~~([^~]+)~~/g, "$1")
    .replace(/[*_#>|]/g, "")
    .replace(/\(([가-힣][^()\n]{1,90}(?:며|면서|웃|미소|한숨|속삭|끄덕|바라|고개|눈|손|작게|조용히|살짝|잠시|피식|씩|후후|흐음)[^()\n]{0,20})\)/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * 카톡식 티키타카 말풍선 쪼개기:
 * - 짧은 대화형 응답이 빈 줄(\n\n)이나 '||'로 2~4토막 나뉘어 있을 때만 개별 말풍선으로 분리한다.
 * - 코드 블록·표·제목·목록·긴 설명글은 그대로 1개 말풍선으로 유지해 가독성을 보호한다.
 */
function splitTikitakaBubbles(rawContent: string, allowMulti: boolean): string[] {
  const content = stripSceneTag(rawContent);
  if (!allowMulti) return [content];
  const trimmed = content.trim();
  if (!trimmed) return [content];
  if (
    trimmed.includes("```") ||
    /(^|\n)\s*#{1,3}\s+/.test(trimmed) ||
    /(^|\n)\s*([-*]|\d+\.)\s+/.test(trimmed) ||
    /\|[^\n]+\|\s*\n\s*\|?[-: ]+\|/.test(trimmed)
  ) {
    return [content];
  }
  const parts = trimmed
    .split(/\s*\|\|\s*|\r?\n\s*\r?\n+/)
    .map((s) => s.trim())
    .filter(Boolean);
  if (parts.length < 2 || parts.length > 4) return [content];
  if (trimmed.length > 380 || parts.some((p) => p.length > 160)) return [content];
  return parts;
}

function recommendedReplyLength(category?: string): string {
  return category === "expert" ? "short" : "tikitaka";
}

function splitIntoSpeechChunks(text: string): string[] {
  const cleaned = cleanTextForSpeech(text);
  if (!cleaned) return [];
  const rawParts = cleaned
    .split(/(?<=[.!?。！？])\s+|\n+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const chunks: string[] = [];
  let buf = "";
  for (const part of rawParts) {
    if (!buf) {
      buf = part;
    } else if (buf.length + part.length + 1 <= 110) {
      buf += " " + part;
    } else {
      chunks.push(buf);
      buf = part;
    }
  }
  if (buf) chunks.push(buf);
  return chunks.length > 0 ? chunks : [cleaned];
}

function parseToolCalls(raw: string | null): ToolCallRecord[] {
  if (!raw) return [];
  try {
    const arr = JSON.parse(raw);
    return Array.isArray(arr) ? arr : [];
  } catch {
    return [];
  }
}

export function PersonaChatView({
  onToast,
  mcpStatus,
  chrome,
  onOpenMcp,
  onToggleMcp,
  onOpenChrome,
  onRefreshChrome,
  fontSize,
  onFontSizeChange,
  theme,
  onThemeChange,
  onOpenUrl,
  droppedFiles,
  onConsumeDroppedFiles,
}: Props) {
  const [sessions, setSessions] = useState<PersonaSession[]>([]);
  const [presets, setPresets] = useState<PersonaPreset[]>([]);
  const [voices, setVoices] = useState<VoiceOption[]>([]);
  const [memories, setMemories] = useState<PersonaMemory[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [messages, setMessages] = useState<PersonaMessage[]>([]);
  const [imageMap, setImageMap] = useState<Record<string, string>>({});
  const [failedImagePaths, setFailedImagePaths] = useState<Record<string, boolean>>({});
  const [input, setInput] = useState("");
  const [editingFromId, setEditingFromId] = useState<number | null>(null);
  const [requestImage, setRequestImage] = useState(false);
  const [mcpOverride, setMcpOverride] = useState<boolean | null>(null); // null = 세션 mcp_mode 따름
  const [shareScreen, setShareScreen] = useState(false);
  const [autoVoice, setAutoVoice] = useState(false);
  const [listening, setListening] = useState(false);
  const [speakingMsgId, setSpeakingMsgId] = useState<number | null>(null);
  // Muse 릴리 목소리 온디맨드 버튼 (프로토타입)
  const [museVoiceEnabled, setMuseVoiceEnabled] = useState<boolean>(() => {
    try { return window.localStorage.getItem("nyangsub_muse_voice") !== "off"; } catch { return true; }
  });
  const [museVoiceState, setMuseVoiceState] = useState<Record<number, "loading" | "playing" | "error">>({});
  // 꾹 눌린 상태로 고정되는 토글: 켜면 이후 답장이 자동으로 릴리 목소리+자막으로 재생된다.
  const [museVoiceAuto, setMuseVoiceAuto] = useState<boolean>(() => {
    try { return window.localStorage.getItem("nyangsub_muse_voice_auto") === "on"; } catch { return false; }
  });
  // 자막 동시 표시: 재생 중인 메시지의 글자를 음성에 맞춰 한 글자씩 드러낸다.
  const [museSubtitle, setMuseSubtitle] = useState<{ msgId: number; shown: number } | null>(null);
  const museVoiceAutoRef = useRef(museVoiceAuto);
  museVoiceAutoRef.current = museVoiceAuto;
  const museVoiceEnabledRef = useRef(museVoiceEnabled);
  museVoiceEnabledRef.current = museVoiceEnabled;
  const [attachedImagePath, setAttachedImagePath] = useState<string | null>(null);
  const [attachedImagePreview, setAttachedImagePreview] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [sendingSessionId, setSendingSessionId] = useState<string | null>(null);
  const sendingRef = useRef(false); // [fix] 이중 전송 동기 가드 (state는 같은 틱에 두 번 통과 가능)
  const [pendingQueue, setPendingQueue] = useState<PendingQueuedTurn[]>([]);
  const pendingQueueRef = useRef<PendingQueuedTurn[]>([]);
  const sessionsRef = useRef<PersonaSession[]>([]);
  useEffect(() => {
    sessionsRef.current = sessions;
  }, [sessions]);
  const [stream, setStream] = useState<PersonaStreamPayload | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const [inspectorTab, setInspectorTab] = useState<"persona" | "engine" | "memory">("persona");
  const [gureumiExpanded, setGureumiExpanded] = useState(false);
  const [composerToolsOpen, setComposerToolsOpen] = useState(false);
  const [resizingSide, setResizingSide] = useState<"drawer" | "inspector" | null>(null);
  const [drawerWidth, setDrawerWidth] = useState<number>(() => {
    try {
      const v = Number(window.localStorage.getItem("nyangsub_persona_drawer_w"));
      return Number.isFinite(v) && v >= 190 && v <= 420 ? v : 240;
    } catch {
      return 240;
    }
  });
  const [inspectorWidth, setInspectorWidth] = useState<number>(() => {
    try {
      const v = Number(window.localStorage.getItem("nyangsub_persona_insp_w"));
      return Number.isFinite(v) && v >= 260 && v <= 520 ? v : 330;
    } catch {
      return 330;
    }
  });
  const shellRef = useRef<HTMLDivElement | null>(null);
  const composerToolsTimerRef = useRef<number | null>(null);
  const editNameInputRef = useRef<HTMLInputElement | null>(null);

  const openComposerTools = useCallback(() => {
    if (composerToolsTimerRef.current !== null) {
      window.clearTimeout(composerToolsTimerRef.current);
      composerToolsTimerRef.current = null;
    }
    setComposerToolsOpen(true);
  }, []);

  const scheduleCloseComposerTools = useCallback(() => {
    if (composerToolsTimerRef.current !== null) {
      window.clearTimeout(composerToolsTimerRef.current);
    }
    composerToolsTimerRef.current = window.setTimeout(() => {
      composerToolsTimerRef.current = null;
      setComposerToolsOpen(false);
    }, 180);
  }, []);

  useEffect(() => {
    return () => {
      if (composerToolsTimerRef.current !== null) {
        window.clearTimeout(composerToolsTimerRef.current);
      }
    };
  }, []);

  const startResize = useCallback(
    (side: "drawer" | "inspector", e: React.MouseEvent) => {
      e.preventDefault();
      const startX = e.clientX;
      const startW = side === "drawer" ? drawerWidth : inspectorWidth;
      const otherW = side === "drawer" ? (inspectorOpen ? inspectorWidth : 0) : drawerWidth;
      setResizingSide(side);
      const prevCursor = document.body.style.cursor;
      const prevSelect = document.body.style.userSelect;
      document.body.style.cursor = "col-resize";
      document.body.style.userSelect = "none";

      let lastW = startW;
      const onMove = (ev: MouseEvent) => {
        const shellW = shellRef.current?.clientWidth ?? window.innerWidth;
        const delta = side === "drawer" ? ev.clientX - startX : startX - ev.clientX;
        const minW = side === "drawer" ? 190 : 260;
        const hardMax = side === "drawer" ? 420 : 520;
        const maxByShell = Math.max(minW, shellW - otherW - 320);
        const nextW = Math.round(Math.min(Math.min(hardMax, maxByShell), Math.max(minW, startW + delta)));
        lastW = nextW;
        if (side === "drawer") setDrawerWidth(nextW);
        else setInspectorWidth(nextW);
      };
      const onUp = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        document.body.style.cursor = prevCursor;
        document.body.style.userSelect = prevSelect;
        setResizingSide(null);
        try {
          window.localStorage.setItem(
            side === "drawer" ? "nyangsub_persona_drawer_w" : "nyangsub_persona_insp_w",
            String(lastW)
          );
        } catch {}
      };
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [drawerWidth, inspectorWidth, inspectorOpen]
  );
  const [sessionSearch, setSessionSearch] = useState("");
  const [armedDeleteId, setArmedDeleteId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [presetCat, setPresetCat] = useState<string>("all");
  const [customOpen, setCustomOpen] = useState(false);
  const [customName, setCustomName] = useState("");
  const [customTagline, setCustomTagline] = useState("");
  const [customPrompt, setCustomPrompt] = useState("");
  const [customGreeting, setCustomGreeting] = useState("");
  const [customVoice, setCustomVoice] = useState("ko-KR-SunHiNeural");
  const [customColor, setCustomColor] = useState(DEFAULT_ACCENT);
  const [customStyle, setCustomStyle] = useState("her");
  const [lightboxSrc, setLightboxSrc] = useState<string | null>(null);

  // 우측 페르소나 편집 초안
  const [editTitle, setEditTitle] = useState("");
  const [editName, setEditName] = useState("");
  const [editPrompt, setEditPrompt] = useState("");
  const [editStyle, setEditStyle] = useState("her");
  const [editLength, setEditLength] = useState("tikitaka");
  const [revealState, setRevealState] = useState<{
    msgId: number;
    visible: number;
    total: number;
  } | null>(null);
  const [editColor, setEditColor] = useState(DEFAULT_ACCENT);
  const [editVoice, setEditVoice] = useState("ko-KR-SunHiNeural");
  const [voicePickerOpen, setVoicePickerOpen] = useState(false);
  const [voiceTestId, setVoiceTestId] = useState<string | null>(null);
  const [editRate, setEditRate] = useState("+4%");
  const [editSpeed, setEditSpeed] = useState("fast");
  const [editMcpMode, setEditMcpMode] = useState("auto");
  const [editAutoAllow, setEditAutoAllow] = useState(true);
  const [savingSettings, setSavingSettings] = useState(false);

  // 장기 기억 추가 입력
  const [newMemText, setNewMemText] = useState("");
  const [newMemScope, setNewMemScope] = useState<"global" | "session">("global");
  const [newMemCat, setNewMemCat] = useState("fact");

  // 사용자 호칭(닉네임) & 사람 목소리 TTS 설정 (미설정 시 전면 UI에서 TTS 숨김)
  const [userNickname, setUserNickname] = useState("");
  const [ttsCfg, setTtsCfg] = useState<{
    has_gemini_keys: boolean;
    key_count: number;
    gemini_model: string;
    allow_ms_fallback: boolean;
  }>({
    has_gemini_keys: false,
    key_count: 0,
    gemini_model: "gemini-2.5-flash-preview-tts",
    allow_ms_fallback: true,
  });
  const [ttsKeysInput, setTtsKeysInput] = useState("");

  const listEndRef = useRef<HTMLDivElement | null>(null);
  const messagesScrollRef = useRef<HTMLDivElement | null>(null);
  // [fix] 사용자가 아래쪽에 붙어 있을 때만 자동 스크롤한다 (위로 올려 읽는 중이면 방해 금지)
  const stickToBottomRef = useRef(true);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const pendingSendAfterComposeRef = useRef(false);
  const streamBubbleCountRef = useRef(0);
  const recognitionRef = useRef<any>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const ttsReqIdRef = useRef(0);
  const museVoiceLoadingRef = useRef(false);
  const museVoiceOwnerRef = useRef(0); // 로딩 플래그 소유 요청 id (정지 후 새 요청과 경합 방지) // 릴리 목소리 중복 클릭 방지 (전역)
  // 재생/로딩 중 새 요청이 오면 버리지 않고 최신 1건을 대기시켰다가 이어서 재생 (씹힘 방지)
  const museVoicePendingRef = useRef<Array<{ text: string; msgId: number; subtitle?: boolean; dataUrl?: string | null }>>([]);
  const museSubtitleTimerRef = useRef<number | null>(null);
  const activeIdRef = useRef<string | null>(null);
  const prevDraftSessionRef = useRef<string | null>(null);
  const DRAFTS_STORAGE_KEY = "nyangsub_persona_drafts_v1";
  function loadPersonaDrafts(): Record<string, string> {
    try {
      const raw = window.localStorage.getItem(DRAFTS_STORAGE_KEY);
      if (!raw) return {};
      const parsed = JSON.parse(raw) as Record<string, string>;
      return parsed && typeof parsed === "object" ? parsed : {};
    } catch {
      return {};
    }
  }
  function savePersonaDrafts() {
    try {
      window.localStorage.setItem(DRAFTS_STORAGE_KEY, JSON.stringify(draftsRef.current));
    } catch {}
  }
  const draftsRef = useRef<Record<string, string>>(loadPersonaDrafts());
  const inputRef = useRef<string>("");
  const imageMapRef = useRef<Record<string, string>>({});

  useEffect(() => {
    activeIdRef.current = activeId;
  }, [activeId]);
  useEffect(() => {
    inputRef.current = input;
    if (activeId) {
      draftsRef.current[activeId] = input;
      savePersonaDrafts();
    }
  }, [input, activeId]);
  useEffect(() => {
    imageMapRef.current = imageMap;
  }, [imageMap]);

  const activeSession = useMemo(
    () => sessions.find((s) => s.id === activeId) ?? null,
    [sessions, activeId]
  );

  // 활성 세션 변경 시 우측 편집 초안 동기화
  useEffect(() => {
    if (!activeSession) return;
    setEditTitle(cleanSessionTitle(activeSession.title, activeSession.persona_name));
    setEditName(activeSession.persona_name);
    setEditPrompt(activeSession.persona_prompt);
    setEditStyle(activeSession.speech_style || "her");
    setEditLength(activeSession.reply_length || "short");
    setEditColor(activeSession.accent_color || DEFAULT_ACCENT);
    setEditVoice(activeSession.voice || "ko-KR-SunHiNeural");
    setEditRate(activeSession.voice_rate || "+4%");
    setEditSpeed(activeSession.model_speed || "fast");
    setEditMcpMode(activeSession.mcp_mode || "auto");
    setEditAutoAllow(activeSession.auto_allow_mcp);
    setMcpOverride(null);
    setEditingFromId(null);
  }, [activeSession]);

  // 삭제 2단계 확인 3.5초 자동 해제
  useEffect(() => {
    if (!armedDeleteId) return;
    const t = window.setTimeout(() => setArmedDeleteId(null), 3500);
    return () => window.clearTimeout(t);
  }, [armedDeleteId]);

  // Textarea 자동 높이 조절
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(140, Math.max(38, el.scrollHeight))}px`;
  }, [input]);

  // 드래그&드롭으로 들어온 이미지 첨부 수용
  useEffect(() => {
    if (!droppedFiles || droppedFiles.length === 0) return;
    const imgPath = droppedFiles.find((p) => {
      const ext = p.split(".").pop()?.toLowerCase() ?? "";
      return IMG_EXTS.has(ext);
    });
    onConsumeDroppedFiles();
    if (!imgPath) {
      onToast("페르소나 채팅에는 이미지 파일(png/jpg/webp/gif)을 끌어다 놓아 주세요.", "info");
      return;
    }
    void (async () => {
      try {
        const preview = await invoke<string>("persona_read_image", { path: imgPath });
        setAttachedImagePath(imgPath);
        setAttachedImagePreview(preview);
        onToast("이미지가 채팅 입력창에 첨부되었습니다.", "success", 2500);
      } catch (e) {
        onToast(`이미지 첨부 실패: ${String(e)}`, "error");
      }
    })();
  }, [droppedFiles, onConsumeDroppedFiles, onToast]);

  function stopSpeaking(keepPending = false) {
    ttsReqIdRef.current += 1;
    if (audioRef.current) {
      try {
        audioRef.current.pause();
        audioRef.current.src = "";
      } catch {
        // ignore
      }
      audioRef.current = null;
    }
    if ("speechSynthesis" in window) {
      window.speechSynthesis.cancel();
    }
    setSpeakingMsgId(null);
    setMuseVoiceState({});
    if (!keepPending) museVoicePendingRef.current = [];
    // 로딩 중 정지해도 다음 요청이 막히지 않게 플래그를 푼다.
    // (기존에는 백엔드 응답이 올 때까지 최대 150초간 새 요청이 대기열에만 쌓였다.)
    museVoiceLoadingRef.current = false;
    museVoiceOwnerRef.current = 0;
    if (museSubtitleTimerRef.current !== null) {
      window.clearInterval(museSubtitleTimerRef.current);
      museSubtitleTimerRef.current = null;
    }
    setMuseSubtitle(null);
  }

  // [fix] 화면 간 음성 중재: 3D 방이 말을 시작하면 이 화면 음성도 멈춘다.
  useEffect(() => {
    registerVoiceOwner("persona-chat", stopSpeaking);
    return () => unregisterVoiceOwner("persona-chat");
    // stopSpeaking 은 ref/세터만 쓰므로 최초 렌더 클로저로 충분하다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 1순위: Gemini AI 사람 목소리(무료 키 1회 호출) → 2순위: MS Neural TTS (edge_tts) 폴백
  // 로컬 OS 기계음(speechSynthesis)은 사용하지 않는다.
  async function speakText(text: string, msgId?: number, voiceOverride?: string, rateOverride?: string) {
    if (msgId !== undefined && speakingMsgId === msgId) {
      stopSpeaking();
      return;
    }
    stopSpeaking();
    const cleaned = cleanTextForSpeech(text);
    if (!cleaned) return;
    claimVoice("persona-chat"); // 3D 방 음성이 재생 중이면 먼저 멈춘다
    const reqId = ++ttsReqIdRef.current;
    if (msgId !== undefined) setSpeakingMsgId(msgId);

    const voice = voiceOverride ?? activeSession?.voice ?? "ko-KR-SunHiNeural";
    const rate = rateOverride ?? activeSession?.voice_rate ?? "+4%";
    const speechStyle = activeSession?.speech_style ?? "her";
    const personaName = activeSession?.persona_name ?? "";

    // Gemini 무료 키가 있으면 일일 한도(RPD) 절약을 위해 1회 통째로 호출,
    // MS Neural 폴백 단독 사용 시에만 문장 분할 파이프라인 사용
    // [fix] 긴 답은 한 번에 합성하면 실패하기 쉬워 문장 분할 (짧은 답은 기존처럼 1회 호출)
    const chunks =
      ttsCfg.has_gemini_keys && cleaned.length <= 1800 ? [cleaned] : splitIntoSpeechChunks(cleaned);
    const synth = (chunk: string) =>
      invoke<{ data_url: string; engine: string }>("persona_synthesize_speech", {
        text: chunk,
        voice,
        rate,
        speechStyle,
        personaName,
      });

    try {
      let nextPromise: Promise<{ data_url: string; engine: string }> | null = synth(chunks[0]);
      for (let i = 0; i < chunks.length; i++) {
        if (ttsReqIdRef.current !== reqId) return;
        const res = await nextPromise!;
        if (ttsReqIdRef.current !== reqId) return;
        nextPromise = i + 1 < chunks.length ? synth(chunks[i + 1]) : null;

        await new Promise<void>((resolve, reject) => {
          const audio = new Audio(res.data_url);
          audioRef.current = audio;
          audio.onended = () => resolve();
          audio.onerror = () => reject(new Error("audio playback error"));
          // 다른 화면 음성 시작(중재 버스)으로 pause 되어도 대기 Promise 가 풀리게 한다.
          audio.onpause = () => resolve();
          audio.play().catch(reject);
        });
      }
      if (ttsReqIdRef.current === reqId) {
        audioRef.current = null;
        setSpeakingMsgId(null);
      }
    } catch (e) {
      if (ttsReqIdRef.current !== reqId) return;
      setSpeakingMsgId(null);
      onToast("음성 합성에 실패했어요.", "error", 3000);
    }
  }


  function toggleMuseVoiceAuto() {
    setMuseVoiceAuto((v) => {
      const next = !v;
      try { window.localStorage.setItem("nyangsub_muse_voice_auto", next ? "on" : "off"); } catch {}
      if (next) {
        try { window.localStorage.setItem("nyangsub_muse_voice", "on"); } catch {}
        setMuseVoiceEnabled(true);
      } else {
        // 고정 해제 시 재생/자막을 멈추고 글자를 한 번에 다 보여준다.
        stopSpeaking();
      }
      return next;
    });
  }

  // 목소리 테스트: 앱에 포함된 공통 샘플을 바로 재생한다 (생성 대기 없음).
  async function testVoice(v: VoiceOption) {
    const url = voiceSampleUrl(v.id);
    if (!url) {
      onToast("이 목소리의 샘플이 아직 없어요.", "error", 2500);
      return;
    }
    setVoiceTestId(v.id);
    try {
      stopSpeaking(true);
      const audio = new Audio(url);
      audioRef.current = audio;
      await new Promise<void>((resolve) => {
        audio.onended = () => resolve();
        audio.onerror = () => resolve();
        audio.onpause = () => resolve();
        audio.play().catch(() => resolve());
      });
      if (audioRef.current === audio) audioRef.current = null;
    } finally {
      setVoiceTestId(null);
    }
  }

  function chooseVoice(id: string) {
    setEditVoice(id);
    void saveSessionSettings({ voice: id }, true);
    const v = voices.find((x) => x.id === id);
    onToast(`목소리를 ${v?.label ?? id}(으)로 바꿨어요.`, "success", 2500);
  }

  async function speakMuseVoice(text: string, msgId: number, subtitle = false, preloadedDataUrl?: string | null, voiceOverride?: string) {
    if (museVoiceState[msgId] === "playing") {
      stopSpeaking();
      return;
    }
    if (museVoiceState[msgId] === "loading" && museVoiceLoadingRef.current) return;
    if (museVoiceLoadingRef.current) {
      // 다른 메시지 로딩/재생 중이면 버리지 않고 큐에 대기 (덮어쓰면 중간 턴 음성이 사라진다)
      if (!museVoicePendingRef.current.some((q) => q.msgId === msgId)) {
        museVoicePendingRef.current.push({ text, msgId, subtitle, dataUrl: preloadedDataUrl });
      }
      // 대기 중에도 전체 글이 먼저 보이지 않게 자막 숨김부터 건다.
      if (subtitle) setMuseSubtitle({ msgId, shown: 0 });
      setMuseVoiceState({ [msgId]: "loading" });
      return;
    }
    stopSpeaking(true); // 큐에 쌓인 다음 턴 음성은 지우지 않는다
    // 긴 답장은 문장 단위 조각으로 나눠 순서대로 요청·재생한다.
    // (통째로 요청하면 생성/폴링 타임아웃에 걸려 오류가 났다.)
    // 한 턴 처리: 답장과 함께 온 음성이 있으면 릴리 목소리 채팅에 요청하지 않고 바로 재생한다.
    const displayText = stripSceneTag(text);
    const chunks = preloadedDataUrl
      ? [{ text: displayText, start: 0, end: displayText.length, cleaned: cleanTextForSpeech(displayText) }]
      : splitSpeechChunks(displayText)
          .map((c) => ({ ...c, cleaned: cleanTextForSpeech(c.text) }))
          .filter((c) => c.cleaned.length > 0);
    if (chunks.length === 0) return;
    claimVoice("persona-chat"); // 3D 방 음성이 재생 중이면 먼저 멈춘다
    const reqId = ++ttsReqIdRef.current;
    museVoiceLoadingRef.current = true;
    museVoiceOwnerRef.current = reqId;
    setMuseVoiceState({ [msgId]: "loading" });
    // 자막 모드: 음성이 준비되는 동안 글자를 숨겼다가 재생과 동시에 드러낸다.
    setMuseSubtitle(subtitle ? { msgId, shown: 0 } : null);

    type MuseRes = {
      status: string;
      data_url: string | null;
      engine: string;
      elapsed_ms: number;
      cached: boolean;
      message: string;
    };
    const fetchChunkOnce = (cleaned: string): Promise<MuseRes> =>
      Promise.race([
        invoke<MuseRes>("persona_muse_voice", {
          text: cleaned,
          personaName: activeSession?.persona_name ?? "",
          voice: voiceOverride ?? activeSession?.voice ?? "",
        }),
        new Promise<never>((_, reject) =>
          setTimeout(
            () => reject(new Error("음성 요청 시간 초과 — 다음 조각으로 넘어갑니다")),
            museVoiceTimeoutMs(cleaned) + 10_000,
          ),
        ),
      ]);
    const fetchChunk = async (cleaned: string): Promise<MuseRes> => {
      let res = await fetchChunkOnce(cleaned);
      // 앞선 긴 요청이 전용 Chrome을 잡고 있으면 잠시 뒤 재시도한다.
      for (let attempt = 0; attempt < 4; attempt++) {
        if (res.status === "ok" || !res.message.includes("다른 작업 중")) break;
        await new Promise((r) => setTimeout(r, 5000));
        if (ttsReqIdRef.current !== reqId) break;
        res = await fetchChunkOnce(cleaned);
      }
      return res;
    };

    let playedAny = false;
    let lastError = "";
    try {
      // 다음 조각은 현재 조각 재생 중에 미리 받아 끊김을 줄인다.
      let nextFetch: Promise<MuseRes> | null = preloadedDataUrl
        ? Promise.resolve({ status: "ok", data_url: preloadedDataUrl, engine: "muse_one_turn", elapsed_ms: 0, cached: false, message: "" })
        : fetchChunk(chunks[0].cleaned);
      nextFetch.catch(() => {});
      for (let i = 0; i < chunks.length; i++) {
        const chunk = chunks[i];
        let res: MuseRes;
        try {
          res = await nextFetch!;
        } catch (e) {
          // 실패한 조각은 건너뛰고 다음 문장으로 넘어간다.
          lastError = String(e);
          nextFetch = !preloadedDataUrl && i + 1 < chunks.length ? fetchChunk(chunks[i + 1].cleaned) : null;
        nextFetch?.catch(() => {});
          nextFetch?.catch(() => {});
          if (subtitle) setMuseSubtitle({ msgId, shown: chunk.end });
          continue;
        }
        nextFetch = !preloadedDataUrl && i + 1 < chunks.length ? fetchChunk(chunks[i + 1].cleaned) : null;
        if (ttsReqIdRef.current !== reqId) return;
        if (res.status === "login_required") {
          setMuseSubtitle(null);
          setMuseVoiceState({ [msgId]: "error" });
          onToast(res.message, "info", 6000);
          return;
        }
        if (res.status !== "ok" || !res.data_url) {
          lastError = res.message || "릴리 목소리를 받지 못했어요.";
          if (subtitle) setMuseSubtitle({ msgId, shown: chunk.end });
          continue;
        }
        playedAny = true;
        setMuseVoiceState({ [msgId]: "playing" });
        await new Promise<void>((resolve) => {
          const audio = new Audio(res.data_url!);
          audioRef.current = audio;
          let done = false;
          const span = Math.max(1, chunk.end - chunk.start);
          const startedAt = performance.now();
          if (subtitle) {
            // 자막은 이 조각 구간 안에서 음성 진행에 맞춰 드러낸다.
            museSubtitleTimerRef.current = window.setInterval(() => {
              const dur = audio.duration;
              const ratio =
                Number.isFinite(dur) && dur > 0
                  ? audio.currentTime / dur
                  : (performance.now() - startedAt) / 1000 / Math.max(1, span * 0.18);
              setMuseSubtitle({
                msgId,
                shown: Math.min(
                  chunk.end,
                  chunk.start + Math.max(1, Math.ceil(ratio * span)),
                ),
              });
            }, 50);
          }
          const finish = () => {
            if (done) return;
            done = true;
            if (museSubtitleTimerRef.current !== null) {
              window.clearInterval(museSubtitleTimerRef.current);
              museSubtitleTimerRef.current = null;
            }
            if (subtitle) setMuseSubtitle({ msgId, shown: chunk.end });
            resolve();
          };
          audio.onended = finish;
          audio.onerror = finish;
          // stopSpeaking()의 pause로도 풀려야 다음 대기 요청이 막히지 않는다.
          audio.onpause = finish;
          audio.play().catch(finish);
        });
        if (ttsReqIdRef.current !== reqId) return;
      }
      setMuseSubtitle(null);
      if (ttsReqIdRef.current === reqId) {
        audioRef.current = null;
        if (playedAny) {
          setMuseVoiceState({});
        } else {
          setMuseVoiceState({ [msgId]: "error" });
          if (lastError) console.warn("[muse-voice]", lastError);
          onToast("릴리 목소리를 받지 못했어요.", "error", 3000);
        }
      }
    } catch (e) {
      if (ttsReqIdRef.current !== reqId) return;
      setMuseSubtitle(null);
      setMuseVoiceState({ [msgId]: "error" });
      onToast("릴리 목소리를 받지 못했어요.", "error", 3000);
    } finally {
      // 정지 후 새 요청이 이미 시작했으면 그쪽 상태를 건드리지 않는다.
      if (museVoiceOwnerRef.current === reqId) {
        museVoiceLoadingRef.current = false;
        museVoiceOwnerRef.current = 0;
        // 어떤 경로로 끝나도 로딩(⏳)이 남지 않게 한다.
        setMuseVoiceState((prev) =>
          prev[msgId] === "loading" ? { [msgId]: "error" } : prev,
        );
        // 재생/로딩 중에 들어온 다음 요청이 있으면 이어서 재생한다 (씹힘 방지).
        const pending = museVoicePendingRef.current.shift();
        if (pending && pending.msgId !== msgId) {
          void speakMuseVoice(pending.text, pending.msgId, pending.subtitle, pending.dataUrl);
        }
      }
    }
  }

  function toggleVoiceInput() {
    if (listening) {
      try {
        recognitionRef.current?.stop();
      } catch {}
      setListening(false);
      return;
    }
    const SpeechRec =
      (window as any).SpeechRecognition || (window as any).webkitSpeechRecognition;
    if (!SpeechRec) {
      onToast("현재 WebView 환경에서 브라우저 음성 인식이 비활성 상태입니다.", "info");
      return;
    }
    const rec = new SpeechRec();
    rec.lang = "ko-KR";
    rec.interimResults = true;
    rec.continuous = false;
    const baseInput = input.trim();

    rec.onresult = (event: any) => {
      let transcript = "";
      for (let i = 0; i < event.results.length; i++) {
        transcript += event.results[i][0].transcript;
      }
      setInput(baseInput ? `${baseInput} ${transcript}` : transcript);
    };
    rec.onerror = (event: any) => {
      setListening(false);
      if (event?.error && event.error !== "aborted" && event.error !== "no-speech") {
        onToast(`음성 인식 오류: ${event.error}`, "error");
      }
    };
    rec.onend = () => setListening(false);

    recognitionRef.current = rec;
    setListening(true);
    try {
      rec.start();
    } catch (e) {
      setListening(false);
      onToast(`음성 인식 시작 실패: ${String(e)}`, "error");
    }
  }

  const refreshSessions = useCallback(
    async (selectId?: string) => {
      try {
        const list = await invoke<PersonaSession[]>("persona_list_sessions");
        setSessions(list);
        if (selectId) {
          setActiveId(selectId);
        } else if (!activeIdRef.current && list.length > 0) {
          setActiveId(list[0].id);
        }
      } catch (e) {
        onToast(`세션 목록 로드 실패: ${String(e)}`, "error");
      }
    },
    [onToast]
  );

  const loadPresets = useCallback(async () => {
    try {
      setPresets(await invoke<PersonaPreset[]>("persona_list_presets"));
    } catch {}
  }, []);

  const loadMemories = useCallback(async (sid?: string | null) => {
    try {
      setMemories(
        await invoke<PersonaMemory[]>("persona_list_memories", {
          scope: sid ?? null,
        })
      );
    } catch {}
  }, []);

  const loadMessages = useCallback(
    async (sid: string) => {
      try {
        const msgs = filterSystemMemoMessages(
          await invoke<PersonaMessage[]>("persona_list_messages", { sessionId: sid }),
        );
        if (activeIdRef.current && activeIdRef.current !== sid) return;
        setMessages(msgs);
        // 이미지 캐시 상한(40장) 유지해 장기 사용 시 메모리 누적 방지
        const needed = msgs
          .map((m) => m.image_path)
          .filter((p): p is string => Boolean(p) && !imageMapRef.current[p!]);
        for (const p of needed) {
          invoke<string>("persona_read_image", { path: p })
            .then((dataUrl) => {
              setImageMap((prev) => {
                const keys = Object.keys(prev);
                const next = { ...prev, [p]: dataUrl };
                if (keys.length > 40) {
                  delete next[keys[0]];
                }
                return next;
              });
            })
            .catch(() => {});
        }
      } catch (e) {
        onToast(`대화 불러오기 실패: ${String(e)}`, "error");
      }
    },
    [onToast]
  );

  // 초기 로드 + 실시간 스트리밍 이벤트 구독
  useEffect(() => {
    void refreshSessions();
    void loadPresets();
    invoke<VoiceOption[]>("persona_list_voices")
      .then(setVoices)
      .catch(() => {});
    invoke<string>("persona_user_name_get")
      .then(setUserNickname)
      .catch(() => {});
    invoke<typeof ttsCfg>("persona_tts_config_get")
      .then(setTtsCfg)
      .catch(() => {});

    let unlistenStream: (() => void) | undefined;
    listen<PersonaStreamPayload>("persona-stream", (ev) => {
      const payload = ev.payload;
      if (payload.session_id !== activeIdRef.current) return;
      if (payload.phase === "done" || payload.phase === "error" || payload.phase === "canceled") {
        setStream(null);
        // [fix] 탭 전환/재마운트로 sending 상태가 초기화돼도, 백엔드에서 도착한 최종 답장이
        // 화면에서 누락되지 않도록 완료 이벤트에서 DB 를 다시 읽는다 (MCP 장시간 실행 대비).
        void loadMessages(payload.session_id);
        void refreshSessions(payload.session_id);
      } else {
        if (payload.partial_text) {
          const liveParts = splitTikitakaBubbles(payload.partial_text, true);
          if (liveParts.length > streamBubbleCountRef.current) {
            streamBubbleCountRef.current = liveParts.length;
          }
        }
        setStream(payload);
      }
    })
      .then((u) => {
        unlistenStream = u;
      })
      .catch(() => {});

    return () => {
      unlistenStream?.();
      stopSpeaking();
      try {
        recognitionRef.current?.stop();
      } catch {}
    };
  }, [refreshSessions, loadPresets, loadMessages]);

  // 세션 선택 시 메시지/기억 로드 + 세션별 입력 초안 보존 + 전용 탭 백그라운드 프리워밍
  useEffect(() => {
    stopSpeaking(); // [fix] 세션 전환 시 이전 세션 TTS 중단
    const prevId = prevDraftSessionRef.current;
    if (prevId && prevId !== activeId) {
      draftsRef.current[prevId] = inputRef.current;
      savePersonaDrafts();
    }
    prevDraftSessionRef.current = activeId;

    setStream(null);
    setRevealState(null);
    streamBubbleCountRef.current = 0;
    setInput(activeId ? (draftsRef.current[activeId] ?? "") : "");
    setEditingFromId(null);
    setRequestImage(false);
    setShareScreen(false);
    setAttachedImagePath(null);
    setAttachedImagePreview(null);
    if (activeId) {
      void loadMessages(activeId);
      void loadMemories(activeId);
    } else {
      setMessages([]);
      void loadMemories(null);
    }
    // [fix] 페르소나 화면 진입 즉시 전용 Chrome 을 잠수함으로 예열한다 (세션이 아직 없어도).
    //   새 대화를 만들기 전에 브라우저 기동 시간을 미리 겹쳐 첫 전송 지연을 줄인다.
    void invoke("persona_warm_session", { sessionId: activeId ?? null })
      .then(() => {
        onRefreshChrome?.();
      })
      .catch(() => {});
  }, [activeId, loadMessages, loadMemories]);

  // 스크롤 자동 추적 (새 메시지 / 스트리밍 중)
  // [fix] 세션을 다시 열거나 처음 진입하면 긴 대화 전체가 렌더된 뒤 smooth 스크롤이
  //   맨 위에서 맨 아래까지 훑고 내려가 "주루룩" 보였다 → 세션 전환 직후의 첫 스크롤은
  //   애니메이션 없이 즉시 마지막 페이지로 점프하고, 이후 새 메시지/스트리밍만 기존 동작 유지.
  const jumpToEndRef = useRef(true);
  function scrollChatToEnd(behavior: ScrollBehavior = "auto") {
    const el = messagesScrollRef.current;
    if (el) {
      el.scrollTo({ top: el.scrollHeight, behavior });
    } else {
      listEndRef.current?.scrollIntoView({ behavior, block: "end" });
    }
  }
  function handleMessagesScroll() {
    const el = messagesScrollRef.current;
    if (!el) return;
    stickToBottomRef.current =
      el.scrollHeight - el.scrollTop - el.clientHeight < 140;
  }
  useEffect(() => {
    jumpToEndRef.current = true;
    stickToBottomRef.current = true;
  }, [activeId]);
  useEffect(() => {
    const last = messages[messages.length - 1];
    // 세션 진입 점프와 내가 막 보낸 메시지는 강제, 그 외에는 아래쪽에 붙어 있을 때만 따라간다.
    const force = jumpToEndRef.current || (sending && last?.role === "user");
    if (!force && !stickToBottomRef.current) return;
    if (force) stickToBottomRef.current = true;
    // [fix] 자막 진행(museSubtitle.shown)과 멀티 말풍선 등장(revealState)도 의존성에 넣어
    //   긴 답장이 페이지를 넘어 자막으로 드러날 때 계속 아래로 따라간다.
    const instant = force || !!stream || !!museSubtitle;
    const raf = window.requestAnimationFrame(() =>
      scrollChatToEnd(instant ? "auto" : "smooth"),
    );
    if (jumpToEndRef.current && messages.length > 0) {
      jumpToEndRef.current = false;
    }
    return () => window.cancelAnimationFrame(raf);
  }, [
    messages,
    sending,
    stream?.partial_text,
    museSubtitle?.msgId,
    museSubtitle?.shown,
    revealState?.visible,
  ]);

  // 멀티 말풍선 순차 "톡, 톡" 등장 타이머 (새 답장이 한꺼번에 도착했을 때 자연스러운 카톡 호흡 부여)
  useEffect(() => {
    if (!revealState || revealState.visible >= revealState.total) return;
    const t = window.setTimeout(() => {
      setRevealState((cur) => {
        if (!cur) return null;
        const next = cur.visible + 1;
        return next >= cur.total ? null : { ...cur, visible: next };
      });
    }, 360);
    return () => window.clearTimeout(t);
  }, [revealState]);

  async function startSessionFromPreset(p: PersonaPreset) {
    try {
      const created = await invoke<PersonaSession>("persona_create_session", {
        title: josa(p.name.trim(), "과의 대화", "와의 대화"),
        personaName: p.name,
        personaPrompt: p.prompt,
        voice: p.voice,
        voiceRate: p.voice_rate,
        accentColor: p.accent_color,
        speechStyle: p.speech_style,
        replyLength: recommendedReplyLength(p.category),
        modelSpeed: "fast",
        mcpMode: "auto",
        greeting: p.greeting || null,
        engine: p.engine || "gemini",
      });
      setCreating(false);
      setCustomOpen(false);
      await refreshSessions(created.id);
      await loadMessages(created.id);
      // 최초 방 개설: 백그라운드로 구글 세션/뮤즈 사이드 채팅을 체크해 없으면 미리 만들고,
      // 페르소나가 첫인사로 먼저 말을 걸며 말소리도 낸다.
      const boot = invoke("persona_bootstrap_session", { sessionId: created.id }).catch(() => {});
      if (p.greeting?.trim()) {
        // 첫인사 음성은 앱 캐시에 저장해 두고, 목소리 버튼/고정 토글이 켜진 경우에만 재생한다.
        // 저장된 음성이 있으면 바로 재생되고, 없으면 생성 후 저장된다.
        const greet = p.greeting.trim();
        if ((p.engine || "gemini") === "muse") {
          const voiceOn = museVoiceEnabledRef.current || museVoiceAutoRef.current;
          void boot.then(() =>
            voiceOn
              ? speakMuseVoice(greet, 0, false)
              : invoke("persona_muse_voice", { text: greet, personaName: p.name, voice: p.voice }).catch(() => {})
          );
        } else if (autoVoice || museVoiceAutoRef.current) {
          void speakText(greet, undefined, p.voice, p.voice_rate);
        } else {
          // 소리 없이 캐시만 미리 채워 둔다.
          void invoke("persona_synthesize_speech", {
            text: greet,
            voice: p.voice,
            rate: p.voice_rate,
            speechStyle: p.speech_style,
            personaName: p.name,
          }).catch(() => {});
        }
      }
    } catch (e) {
      onToast(`대화방 생성 실패: ${String(e)}`, "error");
    }
  }

  async function createCustomPresetAndStart() {
    if (!customName.trim() || !customPrompt.trim()) return;
    try {
      const saved = await invoke<PersonaPreset>("persona_save_preset", {
        preset: {
          id: "",
          name: customName.trim(),
          tagline: customTagline.trim() || "직접 만든 맞춤 페르소나",
          category: "custom",
          prompt: customPrompt.trim(),
          greeting: customGreeting.trim(),
          voice: customVoice,
          voice_rate: "+4%",
          accent_color: customColor,
          speech_style: customStyle,
          is_builtin: false,
          created_at: "",
          updated_at: "",
          engine: "gemini",
        },
      });
      await loadPresets();
      setCustomName("");
      setCustomTagline("");
      setCustomPrompt("");
      setCustomGreeting("");
      await startSessionFromPreset(saved);
      onToast(`'${saved.name}' 프리셋을 저장하고 대화를 시작했습니다.`, "success");
    } catch (e) {
      onToast(`페르소나 저장 실패: ${String(e)}`, "error");
    }
  }

  async function removeSession(sid: string) {
    if ((sending || sendingRef.current) && sendingSessionId === sid) {
      onToast("현재 답변 생성 중인 대화방은 삭제할 수 없습니다.", "info");
      return;
    }
    try {
      await invoke("persona_delete_session", { sessionId: sid });
      setArmedDeleteId(null);
      pendingQueueRef.current = pendingQueueRef.current.filter((q) => q.sessionId !== sid);
      setPendingQueue([...pendingQueueRef.current]);
      const next = sessions.filter((s) => s.id !== sid);
      setSessions(next);
      if (activeId === sid) {
        setActiveId(next[0]?.id ?? null);
      }
      onToast("대화방을 삭제했습니다.", "info", 2500);
    } catch (e) {
      onToast(`삭제 실패: ${String(e)}`, "error");
    }
  }

  async function saveSessionSettings(patchOverride?: Record<string, unknown>, quiet = false) {
    if (!activeSession) return;
    setSavingSettings(true);
    try {
      const patch = patchOverride ?? {
        title: editTitle,
        persona_name: editName,
        persona_prompt: editPrompt,
        speech_style: editStyle,
        reply_length: editLength,
        accent_color: editColor,
        voice: editVoice,
        voice_rate: editRate,
        model_speed: editSpeed,
        mcp_mode: editMcpMode,
        auto_allow_mcp: editAutoAllow,
      };
      const updated = await invoke<PersonaSession>("persona_update_session", {
        sessionId: activeSession.id,
        patch,
      });
      setSessions((prev) => prev.map((s) => (s.id === updated.id ? updated : s)));
      if (!quiet) onToast("페르소나 설정이 즉시 반영되었습니다.", "success", 2500);
    } catch (e) {
      onToast(`설정 저장 실패: ${String(e)}`, "error");
    } finally {
      setSavingSettings(false);
    }
  }

  async function swapPersonaMidChat(presetId: string) {
    if (sending || sendingRef.current) {
      onToast("전송 중에는 페르소나를 바꿀 수 없습니다.", "info");
      return;
    }
    const p = presets.find((x) => x.id === presetId);
    if (!p || !activeSession) return;
    await saveSessionSettings(
      {
        persona_name: p.name,
        persona_prompt: p.prompt,
        voice: p.voice,
        voice_rate: p.voice_rate,
        accent_color: p.accent_color,
        speech_style: p.speech_style,
        reply_length: recommendedReplyLength(p.category),
        clear_chat_url: true,
        engine: p.engine || "gemini",
      },
      true
    );
    onToast(`페르소나를 '${p.name}'(으)로 갈아입혔습니다. 다음 대화부터 새 성격과 기억이 이어집니다.`, "success");
  }

  async function saveCurrentAsPreset() {
    if (!activeSession || !editName.trim() || !editPrompt.trim()) return;
    try {
      await invoke("persona_save_preset", {
        preset: {
          id: "",
          name: editName.trim(),
          tagline: `${editStyle} · 직접 튜닝한 페르소나`,
          category: "custom",
          prompt: editPrompt.trim(),
          greeting: activeSession.greeting ?? "",
          voice: editVoice,
          voice_rate: editRate,
          accent_color: editColor,
          speech_style: editStyle,
          is_builtin: false,
          created_at: "",
          updated_at: "",
          engine: "gemini",
        },
      });
      await loadPresets();
      onToast(`'${editName.trim()}'을(를) 내 프리셋으로 저장했습니다.`, "success");
    } catch (e) {
      onToast(`프리셋 저장 실패: ${String(e)}`, "error");
    }
  }

  async function handleCompressSession() {
    if (!activeSession || sending) return;
    try {
      const updated = await invoke<PersonaSession>("persona_compress_session", {
        sessionId: activeSession.id,
      });
      setSessions((prev) => prev.map((s) => (s.id === updated.id ? updated : s)));
      await loadMemories(activeSession.id);
      onToast("핵심 대화를 장기 기억에 저장하고 새 세션으로 가볍게 초기화했습니다.", "success");
    } catch (e) {
      onToast(`압축 실패: ${String(e)}`, "error");
    }
  }

  async function handleAddMemory() {
    if (!newMemText.trim()) return;
    const scope = newMemScope === "session" && activeSession ? activeSession.id : "global";
    try {
      await invoke("persona_add_memory", {
        scope,
        category: newMemCat,
        content: newMemText.trim(),
        importance: 4,
      });
      setNewMemText("");
      await loadMemories(activeSession?.id ?? null);
      onToast("장기 기억을 저장했습니다.", "success", 2200);
    } catch (e) {
      onToast(`기억 저장 실패: ${String(e)}`, "error");
    }
  }

  async function handleDeleteMemory(id: number) {
    try {
      await invoke("persona_delete_memory", { id });
      setMemories((prev) => prev.filter((m) => m.id !== id));
    } catch (e) {
      onToast(`기억 삭제 실패: ${String(e)}`, "error");
    }
  }

  async function handlePickImage() {
    if (sending) return;
    try {
      const picked = await open({
        multiple: false,
        title: "페르소나에게 보낼 이미지 선택",
        filters: [{ name: "이미지", extensions: ["png", "jpg", "jpeg", "webp", "gif"] }],
      });
      if (!picked || typeof picked !== "string") return;
      const preview = await invoke<string>("persona_read_image", { path: picked });
      setAttachedImagePath(picked);
      setAttachedImagePreview(preview);
    } catch (e) {
      onToast(`이미지 첨부 실패: ${String(e)}`, "error");
    }
  }

  async function handleQuickCaptureAttach() {
    if (sending) return;
    try {
      const cap = await invoke<{ path: string; data_url: string; width: number; height: number }>(
        "persona_capture_screen_preview",
        { activeWindow: false }
      );
      setAttachedImagePath(cap.path);
      setAttachedImagePreview(cap.data_url);
      onToast(`화면 캡처 완료 (${cap.width}×${cap.height}) — 바로 질문해 보세요!`, "success", 2800);
    } catch (e) {
      onToast(`화면 캡처 실패: ${String(e)}`, "error");
    }
  }

  async function runQuickPcTool(toolName: string, args: Record<string, unknown>, label: string) {
    try {
      const res = await invoke<any>("mcp_run_pc_tool", { toolName, args });
      const text = res?.content?.[0]?.text ?? "";
      const isErr = Boolean(res?.isError);
      if (isErr) {
        onToast(`${label} 실패: ${text}`, "error");
      } else {
        onToast(`${label} 완료`, "success", 2500);
        if (toolName === "pc_system_info" && text) {
          try {
            const j = JSON.parse(text);
            onToast(
              `💻 CPU ${j.cpu_pct ?? "?"}% · RAM ${j.ram_used_gb}/${j.ram_total_gb}GB · 가동 ${j.uptime_hours}h`,
              "info",
              5500
            );
          } catch {}
        }
      }
    } catch (e) {
      onToast(`${label} 오류: ${String(e)}`, "error");
    }
  }

  function handlePaste(e: React.ClipboardEvent<HTMLTextAreaElement>) {
    const items = e.clipboardData?.items;
    if (!items) return;
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      if (item.type.startsWith("image/")) {
        const blob = item.getAsFile();
        if (!blob) continue;
        e.preventDefault();
        const reader = new FileReader();
        reader.onload = async () => {
          const dataUrl = typeof reader.result === "string" ? reader.result : "";
          if (!dataUrl) return;
          try {
            const savedPath = await invoke<string>("persona_save_clipboard_image", { dataUrl });
            setAttachedImagePath(savedPath);
            setAttachedImagePreview(dataUrl);
            onToast("클립보드 이미지가 첨부되었습니다.", "success", 2200);
          } catch (err) {
            onToast(`클립보드 이미지 저장 실패: ${String(err)}`, "error");
          }
        };
        reader.readAsDataURL(blob);
        break;
      }
    }
  }

  function clearAttachedImage() {
    setAttachedImagePath(null);
    setAttachedImagePreview(null);
  }

  async function handleCancelTurn() {
    const cancelSid = sendingSessionId ?? stream?.session_id ?? activeSession?.id;
    if (!cancelSid || (!sending && stream === null)) return;
    try {
      await invoke("persona_cancel_turn", { sessionId: cancelSid });
      onToast("응답 생성을 중지했습니다.", "info", 2200);
    } catch {}
  }

  function removeQueuedTurn(qid: number) {
    pendingQueueRef.current = pendingQueueRef.current.filter((item) => item.id !== qid);
    setPendingQueue([...pendingQueueRef.current]);
  }

  function recallQueuedTurn(item: PendingQueuedTurn) {
    removeQueuedTurn(item.id);
    if (activeIdRef.current === item.sessionId) {
      setInput((cur) => (cur.trim() ? `${item.text}\n${cur}` : item.text));
      if (item.attachedImagePath) {
        setAttachedImagePath(item.attachedImagePath);
        if (item.attachedImagePreview) setAttachedImagePreview(item.attachedImagePreview);
      }
      if (item.requestImage) setRequestImage(true);
      if (item.shareScreen) setShareScreen(true);
      if (item.editTargetId !== null) setEditingFromId(item.editTargetId);
      window.setTimeout(() => textareaRef.current?.focus(), 20);
    }
  }

  async function sendTurn(
    overrideText?: string,
    opts?: { shareScreen?: boolean; forceMcp?: boolean | null; requestImage?: boolean },
    queuedItem?: PendingQueuedTurn
  ) {
    const targetSessionId = queuedItem?.sessionId ?? activeSession?.id;
    if (!targetSessionId) return;

    const rawText = (queuedItem ? queuedItem.text : overrideText ?? input).trim();
    const wantScreen = queuedItem ? queuedItem.shareScreen : opts?.shareScreen ?? shareScreen;
    const wantImg = queuedItem ? queuedItem.requestImage : opts?.requestImage ?? requestImage;
    const sendImgPath = queuedItem ? queuedItem.attachedImagePath : attachedImagePath;
    const sendImgPreview = queuedItem ? queuedItem.attachedImagePreview : attachedImagePreview;
    const effectiveMcpParam = queuedItem
      ? queuedItem.forceMcp
      : opts?.forceMcp !== undefined
      ? opts.forceMcp
      : mcpOverride;
    const editTargetId = queuedItem ? queuedItem.editTargetId : editingFromId;

    if (!rawText && !sendImgPath && !wantScreen && !wantImg) return;
    const text =
      rawText ||
      (wantScreen
        ? "지금 내 PC 화면 같이 보면서 얘기해 줘"
        : wantImg
        ? "분위기 있는 이미지 1장 그려줘"
        : "이 이미지 봐줘");

    // 사만다가 작업 중일 때는 입력을 막지 않고 예약 대기열(FIFO)에 쌓아두고 완료 즉시 자동 전송
    if (!queuedItem && (sending || sendingRef.current)) {
      const nextQueued: PendingQueuedTurn = {
        id: Date.now() + Math.floor(Math.random() * 1000),
        sessionId: targetSessionId,
        text,
        requestImage: wantImg,
        shareScreen: wantScreen,
        forceMcp: effectiveMcpParam,
        attachedImagePath: sendImgPath,
        attachedImagePreview: sendImgPreview,
        editTargetId,
      };
      pendingQueueRef.current = [...pendingQueueRef.current, nextQueued];
      setPendingQueue(pendingQueueRef.current);
      if (overrideText === undefined) {
        draftsRef.current[targetSessionId] = "";
        savePersonaDrafts();
        setInput("");
      }
      setEditingFromId(null);
      setRequestImage(false);
      setShareScreen(false);
      clearAttachedImage();
      onToast("작업이 끝나면 바로 이어서 전송합니다.", "info", 1800);
      window.setTimeout(() => textareaRef.current?.focus(), 10);
      return;
    }

    if (sendingRef.current) return;

    if (!queuedItem && listening) {
      try {
        recognitionRef.current?.stop();
      } catch {}
      setListening(false);
    }

    const prevInputBackup = !queuedItem && overrideText === undefined ? input : "";

    const tempId = -Date.now();
    const optimisticUser: PersonaMessage = {
      id: tempId,
      session_id: targetSessionId,
      role: "user",
      content: text,
      image_path: sendImgPath,
      image_tag: sendImgPath ? "user-upload" : wantScreen ? "screen-share" : null,
      tool_calls_json: null,
      created_at: new Date().toISOString(),
    };
    if (sendImgPath && sendImgPreview) {
      setImageMap((prev) => ({ ...prev, [sendImgPath]: sendImgPreview }));
    }
    if (activeIdRef.current === targetSessionId) {
      setMessages((prev) => {
        const base = editTargetId !== null ? prev.filter((m) => m.id < editTargetId) : prev;
        return [...base, optimisticUser];
      });
    }
    if (!queuedItem) {
      if (overrideText === undefined) {
        draftsRef.current[targetSessionId] = "";
        savePersonaDrafts();
        setInput("");
      }
      setEditingFromId(null);
      setRequestImage(false);
      setShareScreen(false);
      clearAttachedImage();
    }
    sendingRef.current = true;
    setSending(true);
    setSendingSessionId(targetSessionId);
    setRevealState(null);
    streamBubbleCountRef.current = 0;
    setStream({
      session_id: targetSessionId,
      phase: "warming",
      partial_text: "",
      status_label: "연결 준비 중…",
      tool_calls: [],
      elapsed_ms: 0,
    });

    try {
      if (editTargetId !== null) {
        await invoke("persona_delete_messages_from", {
          sessionId: targetSessionId,
          fromId: editTargetId,
        });
        // 삭제된 과거 턴이 Gemini 웹 스레드 문맥에 남지 않도록 chat_url 초기화 (DB 히스토리로 깨끗이 복원)
        const resetSess = await invoke<PersonaSession>("persona_update_session", {
          sessionId: targetSessionId,
          patch: { clear_chat_url: true },
        });
        setSessions((prev) => prev.map((s) => (s.id === resetSess.id ? resetSess : s)));
      }
      const res = await invoke<PersonaTurnResult>("persona_send_message", {
        sessionId: targetSessionId,
        text,
        requestImage: wantImg,
        useMcp: effectiveMcpParam,
        userImagePath: sendImgPath,
        shareScreen: wantScreen,
      });
      if (res.assistant_message.image_path) {
        invoke<string>("persona_read_image", { path: res.assistant_message.image_path })
          .then((dataUrl) => {
            setImageMap((prev) => ({
              ...prev,
              [res.assistant_message.image_path!]: dataUrl,
            }));
          })
          .catch(() => {});
      }
      const targetSession = sessionsRef.current.find((s) => s.id === targetSessionId);
      const allowMulti =
        targetSession?.reply_length === "tikitaka" || targetSession?.reply_length === "short";
      const splitParts = splitTikitakaBubbles(res.assistant_message.content, allowMulti);
      const alreadyShown = Math.max(1, streamBubbleCountRef.current);
      // 고정 ON: 메시지가 화면에 올라오기 전에 자막 숨김(shown=0)을 먼저 건다.
      // (loadMessages 뒤에 숨기면 전체 글이 잠깐 보였다 사라지는 깜빡임이 생긴다.)
      const subtitleMode =
        museVoiceEnabledRef.current &&
        museVoiceAutoRef.current &&
        !!cleanTextForSpeech(res.assistant_message.content);
      if (subtitleMode) {
        setRevealState(null);
        setMuseSubtitle({ msgId: res.assistant_message.id, shown: 0 });
      }
      if (!subtitleMode && activeIdRef.current === targetSessionId && splitParts.length > alreadyShown) {
        setRevealState({
          msgId: res.assistant_message.id,
          visible: alreadyShown,
          total: splitParts.length,
        });
      }
      if (activeIdRef.current === targetSessionId) {
        await loadMessages(targetSessionId);
      }
      await refreshSessions(activeIdRef.current ?? targetSessionId);
      if (res.used_mcp && activeIdRef.current === targetSessionId) {
        void loadMemories(targetSessionId);
      }
      if (subtitleMode) {
        // 고정 토글 ON: 릴리 목소리와 글자 자막이 동시에 나온다.
        void speakMuseVoice(res.assistant_message.content, res.assistant_message.id, true, res.voice_data_url);
      } else if (ttsCfg.has_gemini_keys && autoVoice && res.assistant_message.content) {
        void speakText(res.assistant_message.content, res.assistant_message.id);
      }
    } catch (e) {
      const errMsg = String(e);
      if (!errMsg.includes("취소")) {
        onToast(`전송 오류: ${errMsg}`, "error", 6500);
        // 실패 시 사용자가 쓴 입력문(또는 빠른 칩/예약 요청)을 되살려 손실을 방지!
        const restoreText = queuedItem ? queuedItem.text : overrideText !== undefined ? text : prevInputBackup;
        if (restoreText) {
          draftsRef.current[targetSessionId] = restoreText;
          savePersonaDrafts();
          if (activeIdRef.current === targetSessionId) {
            setInput((cur) => (cur.trim() ? cur : restoreText));
          }
        }
        // [fix] 실패 시 첨부 이미지·화면공유·이미지생성 플래그도 복원
        if (activeIdRef.current === targetSessionId) {
          if (sendImgPath) {
            setAttachedImagePath(sendImgPath);
            if (sendImgPreview) setAttachedImagePreview(sendImgPreview);
          }
          if (wantImg) setRequestImage(true);
          if (wantScreen) setShareScreen(true);
        }
      }
      if (activeIdRef.current === targetSessionId) {
        await loadMessages(targetSessionId);
      }
    } finally {
      sendingRef.current = false;
      setSending(false);
      setSendingSessionId(null);
      setStream(null);
      // 전용 Chrome이 잠수함으로 자동 기동됐으면 헤더 칩 상태를 갱신한다.
      onRefreshChrome?.();
      // 대기열에 예약된 다음 메시지가 있으면 즉시 이어서 자동 전송
      if (pendingQueueRef.current.length > 0) {
        const [nextItem, ...rest] = pendingQueueRef.current;
        pendingQueueRef.current = rest;
        setPendingQueue(rest);
        window.setTimeout(() => {
          void sendTurn(undefined, undefined, nextItem);
        }, 80);
      } else {
        window.setTimeout(() => textareaRef.current?.focus(), 30);
      }
    }
  }

  async function handleRegenerate(assistantMsg: PersonaMessage) {
    if (!activeSession || sending) return;
    const idx = messages.findIndex((m) => m.id === assistantMsg.id);
    if (idx <= 0) return;
    const prevUser = [...messages.slice(0, idx)].reverse().find((m) => m.role === "user");
    if (!prevUser) return;
    try {
      await invoke("persona_delete_messages_from", {
        sessionId: activeSession.id,
        fromId: prevUser.id,
      });
      // 재생성 시 삭제된 이전 답변이 Gemini 웹 문맥에 남지 않도록 chat_url 초기화
      const resetSess = await invoke<PersonaSession>("persona_update_session", {
        sessionId: activeSession.id,
        patch: { clear_chat_url: true },
      });
      setSessions((prev) => prev.map((s) => (s.id === resetSess.id ? resetSess : s)));
      await loadMessages(activeSession.id);
      await sendTurn(prevUser.content);
    } catch (e) {
      onToast(`재생성 실패: ${String(e)}`, "error");
    }
  }

  async function handleEditAndResend(userMsg: PersonaMessage) {
    if (!activeSession || sending) return;
    setEditingFromId(userMsg.id);
    setInput(userMsg.content);
    textareaRef.current?.focus();
  }

  async function handleDeleteSingleMessage(msgId: number) {
    if (!activeSession || sending || msgId < 0) return;
    try {
      await invoke("persona_delete_message", { msgId });
      setMessages((prev) => prev.filter((m) => m.id !== msgId));
    } catch (e) {
      onToast(`메시지 삭제 실패: ${String(e)}`, "error");
    }
  }

  function handleCopyMessage(text: string, label = "메시지") {
    void navigator.clipboard
      .writeText(text)
      .then(() => onToast(`${label} 복사됨`, "success", 2000))
      .catch(() => onToast("복사 실패", "error"));
  }

  const filteredSessions = useMemo(() => {
    const rank = (s: PersonaSession) =>
      s.persona_name === "찐여친" ? 0 : s.persona_name === "찐여친(뮤즈)" ? 1 : 2;
    const ordered = [...sessions].sort((a, b) => rank(a) - rank(b));
    const q = sessionSearch.trim().toLowerCase();
    if (!q) return ordered;
    return ordered.filter(
      (s) =>
        cleanSessionTitle(s.title, s.persona_name).toLowerCase().includes(q) ||
        s.persona_name.toLowerCase().includes(q) ||
        s.persona_prompt.toLowerCase().includes(q)
    );
  }, [sessions, sessionSearch]);

  const filteredPresets = useMemo(() => {
    if (presetCat === "all") return presets;
    return presets.filter((p) => p.category === presetCat);
  }, [presets, presetCat]);

  const accent = activeSession?.accent_color || DEFAULT_ACCENT;
  // MCP 3단 순환 상태: 자동(null) / 켜기(true) / 끄기(false) 를 색·배지로 명확히 구분
  const mcpState: "auto" | "on" | "off" =
    mcpOverride === true ? "on" : mcpOverride === false ? "off" : "auto";
  const mcpStateLabel =
    mcpState === "auto"
      ? `자동 (세션 설정: ${activeSession?.mcp_mode === "off" ? "끔" : activeSession?.mcp_mode === "on" ? "항상" : "auto"})`
      : mcpState === "on"
      ? "강제 켜기"
      : "끄기";
  const mcpNextLabel = mcpState === "auto" ? "끄기" : mcpState === "off" ? "켜기" : "자동";

  const isCurrentSending =
    (sending && sendingSessionId === activeSession?.id) ||
    (stream !== null && stream.session_id === activeSession?.id);

  const activeQueue = useMemo(
    () => (activeSession ? pendingQueue.filter((q) => q.sessionId === activeSession.id) : []),
    [pendingQueue, activeSession]
  );

  const lastAssistantId = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i--) {
      if (messages[i].role === "assistant" && messages[i].image_tag !== "greeting") {
        return messages[i].id;
      }
    }
    return null;
  }, [messages]);

  return (
    <div
      ref={shellRef}
      className={`persona-shell ${resizingSide ? "is-resizing" : ""}`}
      style={{ ["--her-accent" as any]: accent } as React.CSSProperties}
    >
      {/* 좌측 대화 목록 & 프리셋 사이드바 (항상 상시 표시) */}
      <aside className="persona-drawer" style={{ width: drawerWidth }}>
          <div className="persona-rail-head">
            <div className="persona-search-pill">
              <svg className="persona-search-ico" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <circle cx="11" cy="11" r="7" />
                <path d="m20 20-3.5-3.5" />
              </svg>
              <input
                className="persona-search-input"
                placeholder="대화방 · 페르소나 검색…"
                value={sessionSearch}
                onChange={(e) => setSessionSearch(e.target.value)}
              />
              {sessionSearch && (
                <button
                  type="button"
                  className="persona-search-clear"
                  onClick={() => setSessionSearch("")}
                  title="검색어 지우기"
                >
                  ×
                </button>
              )}
            </div>
            <button
              type="button"
              className={`persona-circle-btn halo-btn ${creating ? "active" : ""}`}
              onClick={() => setCreating((v) => !v)}
              title={creating ? "선택 닫기" : "새 페르소나 대화"}
              aria-label={creating ? "선택 닫기" : "새 페르소나 대화"}
            >
              {creating ? "×" : "+"}
            </button>
          </div>

          {creating && (
            <div className="persona-picker">
              <div className="persona-picker-label">누구와 이야기할까요? ({presets.length}명)</div>
              <div className="persona-cat-tabs">
                {(["all", "her", "companion", "character", "expert", "custom"] as const).map(
                  (c) => (
                    <button
                      key={c}
                      type="button"
                      className={`persona-cat-tab ${presetCat === c ? "active" : ""}`}
                      onClick={() => setPresetCat(c)}
                    >
                      {c === "all" ? "전체" : CATEGORY_LABEL[c]}
                    </button>
                  )
                )}
              </div>

              <div className="persona-preset-scroll">
                {filteredPresets.map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    className="persona-preset-btn"
                    onClick={() => void startSessionFromPreset(p)}
                  >
                    <div className="persona-preset-row">
                      <span
                        className="persona-color-dot"
                        style={{ background: p.accent_color || DEFAULT_ACCENT }}
                      />
                      <span className="persona-preset-name">{p.name}</span>
                      {!p.is_builtin && (
                        <span
                          className="persona-preset-del"
                          title="커스텀 프리셋 삭제"
                          onClick={(e) => {
                            e.stopPropagation();
                            void invoke("persona_delete_preset", { id: p.id }).then(() =>
                              loadPresets()
                            );
                          }}
                        >
                          ×
                        </span>
                      )}
                    </div>
                    <span className="persona-preset-tag">{p.tagline}</span>
                  </button>
                ))}
              </div>

              <button
                type="button"
                className="persona-preset-btn custom"
                onClick={() => setCustomOpen((v) => !v)}
              >
                <span className="persona-preset-name">+ 직접 페르소나 만들기 (영구 저장)</span>
                <span className="persona-preset-tag">이름 · 성격 · 첫인사 · 보이스 맞춤 설정</span>
              </button>

              {customOpen && (
                <div className="persona-custom-box">
                  <input
                    className="input"
                    placeholder="페르소나 이름 (예: 에이미)"
                    value={customName}
                    onChange={(e) => setCustomName(e.target.value)}
                  />
                  <input
                    className="input"
                    placeholder="한 줄 소개 (선택)"
                    value={customTagline}
                    onChange={(e) => setCustomTagline(e.target.value)}
                  />
                  <textarea
                    className="input persona-custom-ta"
                    placeholder="성격/말투/관계 설정 (자세할수록 몰입감 상승)"
                    value={customPrompt}
                    onChange={(e) => setCustomPrompt(e.target.value)}
                  />
                  <input
                    className="input"
                    placeholder="첫인사 대사 (선택 · 새 방 열 때 먼저 건넬 말)"
                    value={customGreeting}
                    onChange={(e) => setCustomGreeting(e.target.value)}
                  />
                  <div className="persona-mini-row">
                    <select
                      className="select"
                      style={{ flex: 1 }}
                      value={customStyle}
                      onChange={(e) => setCustomStyle(e.target.value)}
                    >
                      <option value="her">Her 감성</option>
                      <option value="casual">편한 반말</option>
                      <option value="polite">정중한 존댓말</option>
                      <option value="roleplay">롤플레이 (지문+대사)</option>
                      <option value="concise">간결·핵심</option>
                    </select>
                    <select
                      className="select"
                      style={{ flex: 1 }}
                      value={customVoice}
                      onChange={(e) => setCustomVoice(e.target.value)}
                    >
                      <optgroup label="여자 목소리">
                        {voices.filter((v) => v.gender === "F").map((v) => (
                          <option key={v.id} value={v.id}>
                            {v.label.split(" ")[0]} ({v.gender})
                          </option>
                        ))}
                      </optgroup>
                      <optgroup label="남자 목소리">
                        {voices.filter((v) => v.gender === "M").map((v) => (
                          <option key={v.id} value={v.id}>
                            {v.label.split(" ")[0]} ({v.gender})
                          </option>
                        ))}
                      </optgroup>
                    </select>
                  </div>
                  <div className="persona-swatch-row">
                    {ACCENT_COLORS.map((c) => (
                      <button
                        key={c}
                        type="button"
                        className={`persona-swatch ${customColor === c ? "active" : ""}`}
                        style={{ background: c }}
                        onClick={() => setCustomColor(c)}
                      />
                    ))}
                  </div>
                  <button
                    className="btn btn-primary"
                    disabled={!customName.trim() || !customPrompt.trim()}
                    onClick={() => void createCustomPresetAndStart()}
                  >
                    프리셋 저장 & 대화 시작
                  </button>
                </div>
              )}
            </div>
          )}

          <div className="persona-section-head">
            <span className="persona-section-label">페르소나 대화</span>
            <span className="persona-section-count">{sessions.length}</span>
          </div>
          <div className="persona-session-list">
            {filteredSessions.length === 0 ? (
              <div className="persona-empty-rail">
                {sessions.length === 0
                  ? "아직 대화가 없어요.\n위 [+ 새 대화]에서 페르소나를 골라보세요."
                  : "검색 결과가 없습니다."}
              </div>
            ) : (
              filteredSessions.map((s) => {
                const isRoomWorking =
                  (sending && sendingSessionId === s.id) || (stream !== null && stream.session_id === s.id);
                const roomQueued = pendingQueue.filter((q) => q.sessionId === s.id).length;
                return (
                <div
                  key={s.id}
                  className={`persona-session-item ${s.id === activeId ? "active" : ""}`}
                  onClick={() => {
                    setActiveId(s.id);
                  }}
                >
                  <div className="persona-session-top">
                    {s.pinned && <span title="상단 고정">📌</span>}
                    <span
                      className="persona-pill"
                      style={{
                        background: `${s.accent_color || DEFAULT_ACCENT}22`,
                        color: s.accent_color || "#d6503a",
                      }}
                    >
                      {s.persona_name}
                    </span>
                    {isRoomWorking ? (
                      <span className="persona-dot-working" title="답변 생성 · 작업 중" />
                    ) : (
                      s.chat_url && (
                        <span className="persona-dot-linked" title="Gemini 웹 세션 유지 중" />
                      )
                    )}
                    {roomQueued > 0 && (
                      <span className="persona-queue-count" title={`전송 대기 ${roomQueued}건`}>
                        ⏳ {roomQueued}
                      </span>
                    )}
                    <button
                      type="button"
                      className={`persona-del-btn ${armedDeleteId === s.id ? "armed" : ""}`}
                      title={armedDeleteId === s.id ? "한 번 더 누르면 영구 삭제" : "대화 삭제"}
                      onClick={(e) => {
                        e.stopPropagation();
                        if (armedDeleteId !== s.id) {
                          setArmedDeleteId(s.id);
                        } else {
                          void removeSession(s.id);
                        }
                      }}
                    >
                      {armedDeleteId === s.id ? "삭제?" : "×"}
                    </button>
                  </div>
                  <div className="persona-session-title">{cleanSessionTitle(s.title, s.persona_name)}</div>
                </div>
                );
              })
            )}
          </div>
          <PersonaSceneBox messages={messages} personaName={activeSession?.persona_name} aiSvgSrc={(() => { const last = messages[messages.length - 1]; return last && last.role === "assistant" && last.image_path && (last.image_path.toLowerCase().endsWith(".svg") || imageMap[last.image_path]?.startsWith("data:image/svg+xml")) && !failedImagePaths[last.image_path] ? imageMap[last.image_path] : undefined; })()} />
        </aside>
        <div
          className={`persona-resizer ${resizingSide === "drawer" ? "active" : ""}`}
          onMouseDown={(e) => startResize("drawer", e)}
          onDoubleClick={() => {
            setDrawerWidth(240);
            try { window.localStorage.setItem("nyangsub_persona_drawer_w", "240"); } catch {}
          }}
          title="드래그해 폭 조절 · 더블클릭 기본값"
          role="separator"
          aria-orientation="vertical"
        />

      {/* 메인 Her 감성 채팅 스테이지 */}
      <section className="persona-stage">
        {!activeSession ? (
          <div className="persona-welcome">
            <div className="her-orb large" />
            <h2>오늘 기분은 어때요?</h2>
            <p>
              추가 API 비용 없이 전용 Gemini 채널로 실시간 스트리밍 티키타카를 즐기세요.
              <br />
              화면 공유·음성 대화·장기 기억은 물론, MCP로 PC 제어와 냥자막 자막 작업까지 한 번에 처리합니다.
            </p>
            <div className="persona-welcome-actions">
              {presets.map((p) => (
                <button
                  key={p.id}
                  className="btn persona-welcome-btn"
                  onClick={() => void startSessionFromPreset(p)}
                >
                  <span
                    className="persona-color-dot"
                    style={{ background: p.accent_color || DEFAULT_ACCENT }}
                  />
                  <strong>{josa(p.name, "과", "와")}</strong> 시작하기
                </button>
              ))}
            </div>
          </div>
        ) : (
          <>
            <header className="persona-header">
              <div className="persona-header-left">
                <div
                  className={`her-orb ${isCurrentSending ? "thinking" : ""}`}
                  style={{
                    background: `radial-gradient(circle at 35% 35%, #ffffff88, ${accent} 62%, ${accent}dd)`,
                    boxShadow: `0 0 16px ${accent}66`,
                  }}
                />
                <div style={{ minWidth: 0 }}>
                  <div className="persona-header-name">
                    <span>{activeSession.persona_name}</span>
                    <span
                      className={`persona-status-dot ${activeSession.chat_url ? "on" : ""}`}
                      title={`연결: ${activeSession.chat_url ? "Gemini 세션 연결됨" : "새 세션"} · 속도: ${activeSession.model_speed === "deep" ? "깊음" : activeSession.model_speed === "current" ? "기본" : "빠름"} · MCP: ${mcpStatus?.running ? `가동 중 (${mcpStatus.tools_count}개 도구)` : "꺼짐"}`}
                    />
                  </div>
                  <div className="persona-header-sub">{cleanSessionTitle(activeSession.title, activeSession.persona_name)}</div>
                </div>
              </div>

              <div className="persona-header-actions">
                {/* 실시간 MCP / Chrome 상태 칩 */}
                <button
                  type="button"
                  className={`persona-status-chip ${mcpStatus?.running ? "on" : ""}`}
                  onClick={() => (mcpStatus?.running ? onOpenMcp() : void onToggleMcp())}
                  title={
                    mcpStatus?.running
                      ? `MCP 가동 중 (${mcpStatus.tools_count}개 도구 · CUA ${mcpStatus.cua_enabled ? "ON" : "OFF"}) — 클릭: 설정`
                      : "MCP 서버가 꺼져 있습니다 — 클릭해 바로 켜기"
                  }
                >
                  <span className={`status-dot ${mcpStatus?.running ? "on" : ""}`} />
                  {mcpStatus?.running
                    ? `MCP ${mcpStatus.tools_count}${mcpStatus.cua_enabled ? " · CUA" : ""}`
                    : "MCP 켜기"}
                </button>

                {(!chrome?.running || chrome.login === "login_required") && (
                  <button
                    type="button"
                    className="persona-status-chip warn"
                    onClick={() => void onOpenChrome(true)}
                    title="Chrome 로그인 창을 열어 Google 로그인을 완료하세요"
                  >
                    🔑 로그인 필요
                  </button>
                )}


                <button
                  className={`btn sm ${inspectorOpen ? "toggled" : ""}`}
                  onClick={() => setInspectorOpen((v) => !v)}
                  title="페르소나 편집 · 음성 · PC 서비스 · 장기 기억 패널"
                >
                  ⚙ 설정
                </button>
              </div>
            </header>

            <div className="persona-stage-body">
              <div className="persona-chat-col">
                <div
                  className="persona-messages"
                  ref={messagesScrollRef}
                  onScroll={handleMessagesScroll}
                  onLoadCapture={() => {
                    if (stickToBottomRef.current) scrollChatToEnd("auto");
                  }}
                >
                  {messages.length <= 1 && !sending && (
                    <div className="persona-quick-starters">
                      <button
                        type="button"
                        className="persona-starter-chip voice-pick-chip"
                        onClick={() => setVoicePickerOpen(true)}
                        title="첫 턴 시작 전에 목소리를 고르고 테스트로 들어보세요"
                      >
                        🎙️ 목소리 고르기 · {voices.find((v) => v.id === (activeSession.voice || editVoice))?.label ?? "기본 목소리"}
                      </button>
                      {QUICK_STARTERS.map((q) => (
                        <button
                          key={q.label}
                          type="button"
                          className="persona-starter-chip"
                          onClick={() =>
                            void sendTurn(q.text, {
                              shareScreen: q.screen,
                              forceMcp: q.mcp ? true : null,
                            })
                          }
                        >
                          {q.label}
                        </button>
                      ))}
                    </div>
                  )}

                  {messages.map((m, idx) => {
                    const tools = parseToolCalls(m.tool_calls_json);
                    const isUser = m.role === "user";
                    const prevMsg = idx > 0 ? messages[idx - 1] : null;
                    const showName = !isUser && (!prevMsg || prevMsg.role !== "assistant");
                    const isGroupStart = idx === 0 || !prevMsg || prevMsg.role !== m.role;
                    const allowMulti =
                      !isUser &&
                      (activeSession.reply_length === "tikitaka" ||
                        activeSession.reply_length === "short");
                    const allParts = splitTikitakaBubbles(m.content, allowMulti);
                    const isMulti = allParts.length > 1;
                    const visibleLimit =
                      revealState && revealState.msgId === m.id
                        ? revealState.visible
                        : allParts.length;
                    const subtitleShown =
                      museSubtitle && museSubtitle.msgId === m.id ? museSubtitle.shown : null;
                    const shownParts =
                      subtitleShown !== null
                        ? [stripSceneTag(m.content).slice(0, subtitleShown)]
                        : allParts.slice(0, visibleLimit);
                    const isRevealingMore =
                      revealState !== null &&
                      revealState.msgId === m.id &&
                      revealState.visible < revealState.total;
                    const hasImage = Boolean(
                      !isRevealingMore && m.image_path && imageMap[m.image_path] && !failedImagePaths[m.image_path],
                    );
                    const hasText = stripSceneTag(m.content).trim().length > 0 || subtitleShown !== null;
                    return (
                      <div
                        key={m.id}
                        className={`persona-msg-row ${isUser ? "user" : "assistant"}${isGroupStart ? " group-start" : ""}`}
                      >
                        {!isUser && (
                          <div className="persona-msg-avatar" aria-hidden="true">
                            <div
                              className="her-orb"
                              style={{
                                background: `radial-gradient(circle at 35% 35%, #ffffff88, ${accent} 62%, ${accent}dd)`,
                                boxShadow: `0 0 16px ${accent}66`,
                              }}
                            />
                          </div>
                        )}
                        <div className="persona-msg-col">
                          {showName && (
                            <div className="persona-msg-name">{activeSession.persona_name}</div>
                          )}
                          <div className={`persona-bubble-stack${isMulti ? " multi" : ""}`}>
                            {shownParts.map((partText, pIdx) => {
                              if (!hasText && hasImage) return null;
                              const isFirst = pIdx === 0;
                              return (
                                <div
                                  key={pIdx}
                                  className={`persona-bubble ${isUser ? "user" : "assistant"}${isMulti ? " multi-part" : ""}`}
                                >
                                  {isFirst && tools.length > 0 && (
                                    <details className="persona-tools-card">
                                      <summary>
                                        도구 {tools.length}건 실행됨 ·{" "}
                                        {tools.reduce((acc, t) => acc + (t.duration_ms || 0), 0)}ms
                                      </summary>
                                      <div className="persona-tools-list">
                                        {tools.map((t, tIdx) => (
                                          <div key={tIdx} className="persona-tool-row">
                                            <span className={t.ok ? "pt-ok" : "pt-err"}>
                                              {t.ok ? "✓" : "✗"} {t.name}
                                            </span>
                                            <span className="pt-ms">{t.duration_ms}ms</span>
                                            <div className="pt-prev">{t.preview}</div>
                                          </div>
                                        ))}
                                      </div>
                                    </details>
                                  )}

                                  {subtitleShown !== null && !partText ? (
                                    <TypingIndicator accent={accent} />
                                  ) : subtitleShown !== null ? (
                                    <div className="persona-subtitle-text">
                                      {partText}
                                      <span className="persona-subtitle-caret" aria-hidden="true" />
                                    </div>
                                  ) : (
                                    <PersonaMarkdown
                                      content={partText}
                                      role={m.role}
                                      onOpenUrl={(u) => void onOpenUrl(u)}
                                      onCopy={handleCopyMessage}
                                    />
                                  )}

                                </div>
                              );
                            })}
                            {isRevealingMore && (
                              <div className="persona-bubble assistant multi-part typing-mini">
                                <TypingIndicator accent={accent} />
                              </div>
                            )}
                          </div>
                          <div className="persona-msg-foot">
                            <span className="persona-msg-time">{formatTime(m.created_at)}</span>
                            <div className="persona-msg-actions">
                              {ttsCfg.has_gemini_keys && !isUser && m.content && (
                                <button
                                  type="button"
                                  className={`persona-speak-btn ${speakingMsgId === m.id ? "speaking" : ""}`}
                                  onClick={() => void speakText(m.content, m.id)}
                                  title={speakingMsgId === m.id ? "읽기 중지" : "Gemini AI 사람 목소리로 듣기"}
                                >
                                  {speakingMsgId === m.id ? "⏹" : "🔊"}
                                </button>
                              )}
                              {museVoiceEnabled && !isUser && m.content && (
                                <span className="muse-voice-pair">
                                <button
                                  type="button"
                                  className={`persona-speak-btn muse-voice ${museVoiceState[m.id] ?? ""}`}
                                  onClick={() => void speakMuseVoice(m.content, m.id)}
                                  title={
                                    museVoiceState[m.id] === "loading"
                                      ? "릴리 목소리 받는 중…"
                                      : museVoiceState[m.id] === "playing"
                                        ? "재생 중지"
                                        : "릴리 목소리로 듣기 (Muse, 잠깐 기다려요)"
                                  }
                                >
                                  {museVoiceState[m.id] === "loading"
                                    ? "⏳"
                                    : museVoiceState[m.id] === "playing"
                                      ? "⏹"
                                      : museVoiceState[m.id] === "error"
                                        ? "⚠️"
                                        : "🎙️"}
                                </button>
                                <button
                                  type="button"
                                  aria-pressed={museVoiceAuto}
                                  className={`persona-speak-btn muse-voice-latch ${museVoiceAuto ? "latched" : ""}`}
                                  onClick={toggleMuseVoiceAuto}
                                  title={
                                    museVoiceAuto
                                      ? "릴리 목소리 고정 해제 (이후 답장은 글자만)"
                                      : "꾹 눌러 고정: 이후 답장을 릴리 목소리+자막으로 자동 재생"
                                  }
                                >
                                  <span className="muse-voice-latch-dot" aria-hidden="true" />
                                  고정
                                </button>
                                </span>
                              )}
                              <button
                                type="button"
                                className="persona-mini-act"
                                onClick={() => handleCopyMessage(isUser ? m.content : stripSceneTag(m.content), "메시지")}
                                title="텍스트 복사"
                              >
                                📋
                              </button>
                              {!isUser && m.id === lastAssistantId && !sending && (
                                <button
                                  type="button"
                                  className="persona-mini-act"
                                  onClick={() => void handleRegenerate(m)}
                                  title="이 답장 다시 생성"
                                >
                                  🔄
                                </button>
                              )}
                              {isUser && !sending && m.id > 0 && (
                                <button
                                  type="button"
                                  className="persona-mini-act"
                                  onClick={() => void handleEditAndResend(m)}
                                  title="수정해서 다시 보내기"
                                >
                                  ✏️
                                </button>
                              )}
                              {!sending && m.id > 0 && (
                                <button
                                  type="button"
                                  className="persona-mini-act danger"
                                  onClick={() => void handleDeleteSingleMessage(m.id)}
                                  title="이 메시지 삭제"
                                >
                                  🗑️
                                </button>
                              )}
                            </div>
                          </div>
                          {hasImage && m.image_path && (
                            <div
                              className={`persona-bubble ${isUser ? "user" : "assistant"} persona-image-bubble`}
                            >
                              <img
                                src={imageMap[m.image_path]}
                                alt={m.image_tag ?? "persona-image"}
                                className="persona-msg-img"
                                onError={() => setFailedImagePaths((prev) => ({ ...prev, [m.image_path!]: true }))}
                                onClick={() => setLightboxSrc(imageMap[m.image_path!])}
                              />
                            </div>
                          )}
                        </div>
                      </div>
                    );
                  })}

                  {/* 실시간 스트리밍 말풍선 (현재 작업 중인 대화방에만 표시) */}
                  {isCurrentSending && (
                    <div className="persona-msg-row assistant group-start">
                      <div className="persona-msg-avatar" aria-hidden="true">
                        <div
                          className="her-orb"
                          style={{
                            background: `radial-gradient(circle at 35% 35%, #ffffff88, ${accent} 62%, ${accent}dd)`,
                            boxShadow: `0 0 16px ${accent}66`,
                          }}
                        />
                      </div>
                      <div className="persona-msg-col">
                        <div className="persona-msg-name">{activeSession.persona_name}</div>
                        {(() => {
                          const allowStreamMulti =
                            activeSession.reply_length === "tikitaka" ||
                            activeSession.reply_length === "short";
                          // 고정 ON: 음성과 자막이 동시에 나와야 하므로 스트리밍 글자는 숨긴다.
                          const hideStreamText = museVoiceEnabled && museVoiceAuto;
                          const liveText =
                            stream?.partial_text && !hideStreamText
                              ? stripSceneTag(stream.partial_text)
                              : "";
                          const liveParts = liveText
                            ? splitTikitakaBubbles(liveText, allowStreamMulti)
                            : [];
                          if (liveParts.length > 1) {
                            return (
                              <>
                                {stream && stream.tool_calls.length > 0 && (
                                  <div className="persona-live-tools">
                                    {stream.tool_calls.map((t, idx) => (
                                      <span key={idx} className={`persona-live-chip ${t.ok ? "ok" : "err"}`}>
                                        {t.ok ? "✓" : "⚠"} {t.name}
                                      </span>
                                    ))}
                                  </div>
                                )}
                                <div className="persona-bubble-stack multi">
                                  {liveParts.map((partText, pIdx) => (
                                    <div
                                      key={pIdx}
                                      className="persona-bubble assistant multi-part streaming"
                                    >
                                      <div className="persona-stream-body">
                                        <PersonaMarkdown
                                          content={partText}
                                          role="assistant"
                                          onOpenUrl={(u) => void onOpenUrl(u)}
                                          onCopy={handleCopyMessage}
                                        />
                                        {pIdx === liveParts.length - 1 && (
                                          <span className="persona-stream-caret" />
                                        )}
                                      </div>
                                    </div>
                                  ))}
                                </div>
                                <div className="persona-stream-foot">
                                  <span>{stream?.status_label || "응답 수신 중…"}</span>
                                </div>
                              </>
                            );
                          }
                          return (
                            <div className="persona-bubble assistant streaming">
                              {stream && stream.tool_calls.length > 0 && (
                                <div className="persona-live-tools">
                                  {stream.tool_calls.map((t, idx) => (
                                    <span key={idx} className={`persona-live-chip ${t.ok ? "ok" : "err"}`}>
                                      {t.ok ? "✓" : "⚠"} {t.name}
                                    </span>
                                  ))}
                                </div>
                              )}
                              {liveText ? (
                                <div className="persona-stream-body">
                                  <PersonaMarkdown
                                    content={liveText}
                                    role="assistant"
                                    onOpenUrl={(u) => void onOpenUrl(u)}
                                    onCopy={handleCopyMessage}
                                  />
                                  <span className="persona-stream-caret" />
                                </div>
                              ) : (
                                <div className="persona-typing-row">
                                  <TypingIndicator
                                    accent={accent}
                                    label={
                                      hideStreamText
                                        ? "답장을 릴리 목소리로 준비 중…"
                                        : stream?.status_label ||
                                          `${josa(activeSession.persona_name, "이", "가")} 답장 쓰는 중…`
                                    }
                                  />
                                </div>
                              )}
                              {liveText && (
                                <div className="persona-stream-foot">
                                  <span>{stream?.status_label || "응답 수신 중…"}</span>
                                </div>
                              )}
                            </div>
                          );
                        })()}
                      </div>
                    </div>
                  )}
                  <div ref={listEndRef} />
                </div>

                <div className="persona-composer-wrap">
                  {editingFromId !== null && (
                    <div className="persona-attach-bar">
                      <span className="persona-attach-name">
                        ✏️ 메시지 수정 중 (전송 시 이후 대화가 새 답장으로 교체됩니다)
                      </span>
                      <button
                        type="button"
                        className="persona-attach-clear"
                        onClick={() => {
                          setEditingFromId(null);
                          setInput("");
                        }}
                        title="수정 취소"
                      >
                        수정 취소
                      </button>
                    </div>
                  )}
                  {attachedImagePreview && (
                    <div className="persona-attach-bar">
                      <img
                        src={attachedImagePreview}
                        alt="첨부 미리보기"
                        className="persona-attach-thumb"
                        onClick={() => setLightboxSrc(attachedImagePreview)}
                      />
                      <span className="persona-attach-name">
                        {attachedImagePath?.split(/[\\/]/).pop() ?? "첨부 이미지"}
                      </span>
                      <button
                        type="button"
                        className="persona-attach-clear"
                        onClick={clearAttachedImage}
                        title="첨부 취소"
                      >
                        ×
                      </button>
                    </div>
                  )}
                  {(mcpOverride !== null || shareScreen || requestImage || (ttsCfg.has_gemini_keys && autoVoice)) && (
                    <div className="persona-active-modes">
                      {mcpOverride !== null && (
                        <button
                          type="button"
                          className={`persona-mode-chip ${mcpState === "on" ? "on" : "off"}`}
                          onClick={() => setMcpOverride(null)}
                          title="클릭하면 기본(자동)으로 복귀"
                        >
                          ⚡ MCP {mcpState === "on" ? "강제 켜짐" : "꺼짐"} ×
                        </button>
                      )}
                      {shareScreen && (
                        <button
                          type="button"
                          className="persona-mode-chip on"
                          onClick={() => setShareScreen(false)}
                          title="클릭해 화면 공유 해제"
                        >
                          👁️ 화면 공유 ×
                        </button>
                      )}
                      {requestImage && (
                        <button
                          type="button"
                          className="persona-mode-chip on"
                          onClick={() => setRequestImage(false)}
                          title="클릭해 그림 요청 해제"
                        >
                          🎨 그림 요청 ×
                        </button>
                      )}
                      {ttsCfg.has_gemini_keys && autoVoice && (
                        <button
                          type="button"
                          className="persona-mode-chip on"
                          onClick={() => {
                            stopSpeaking();
                            setAutoVoice(false);
                          }}
                          title="클릭해 자동 음성읽기 끄기"
                        >
                          🔊 자동 음성읽기 ×
                        </button>
                      )}
                    </div>
                  )}

                  {activeQueue.length > 0 && (
                    <div className="persona-queue-bar">
                      {activeQueue.map((item, idx) => (
                        <div key={item.id} className="persona-queue-chip">
                          <span className="persona-queue-tag">⏳ 대기 {idx + 1}</span>
                          <button
                            type="button"
                            className="persona-queue-text"
                            onClick={() => recallQueuedTurn(item)}
                            title="클릭하면 입력창으로 되돌려 수정"
                          >
                            {item.text}
                          </button>
                          <button
                            type="button"
                            className="persona-queue-del"
                            onClick={() => removeQueuedTurn(item.id)}
                            title="예약 전송 취소"
                            aria-label="예약 전송 취소"
                          >
                            ×
                          </button>
                        </div>
                      ))}
                    </div>
                  )}

                  <footer className="persona-composer">
                    <div
                      className="persona-plus-anchor"
                      onMouseEnter={openComposerTools}
                      onMouseLeave={scheduleCloseComposerTools}
                    >
                      <button
                        type="button"
                        tabIndex={-1}
                        onMouseDown={(e) => e.preventDefault()}
                        className={`persona-plus-btn halo-btn ${composerToolsOpen ? "open" : ""} ${
                          mcpOverride === true || shareScreen || requestImage || attachedImagePath || autoVoice
                            ? "has-active"
                            : ""
                        }`}
                        onClick={() => setComposerToolsOpen((v) => !v)}
                        aria-label="도구 · 첨부 옵션"
                        aria-expanded={composerToolsOpen}
                      >
                        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                          <path d="M12 5v14" />
                          <path d="M5 12h14" />
                        </svg>
                        {(mcpOverride === true || shareScreen || requestImage || attachedImagePath || autoVoice) && (
                          <span className="persona-plus-dot" aria-hidden="true" />
                        )}
                      </button>

                      {composerToolsOpen && (
                        <div
                          className="persona-tool-popover"
                          onMouseEnter={openComposerTools}
                          onMouseLeave={scheduleCloseComposerTools}
                        >
                          <button
                            type="button"
                            className={`persona-tool-item ${mcpState === "on" ? "active" : ""}`}
                            onMouseDown={(e) => e.preventDefault()}
                            onClick={() => {
                              setMcpOverride((cur) => {
                                if (activeSession.mcp_mode === "off") {
                                  return cur === true ? null : true;
                                }
                                if (cur === null) return false;
                                if (cur === false) return true;
                                return null;
                              });
                            }}
                            title={`MCP: ${mcpStateLabel} · 클릭 → ${mcpNextLabel}`}
                          >
                            <span className="persona-tool-ico">⚡</span>
                            <span className="persona-tool-txt">MCP PC 도구</span>
                            <span className={`persona-tool-pill mcp-${mcpState}`}>
                              {mcpState === "auto" ? "자동" : mcpState === "on" ? "강제 ON" : "꺼짐"}
                            </span>
                          </button>

                          <button
                            type="button"
                            className={`persona-tool-item ${shareScreen ? "active" : ""}`}
                            onMouseDown={(e) => e.preventDefault()}
                            onClick={() => setShareScreen((v) => !v)}
                          >
                            <span className="persona-tool-ico">👁️</span>
                            <span className="persona-tool-txt">현재 PC 화면 공유</span>
                            <span className={`persona-tool-pill ${shareScreen ? "on" : ""}`}>
                              {shareScreen ? "ON" : "OFF"}
                            </span>
                          </button>

                          <button
                            type="button"
                            className={`persona-tool-item ${requestImage ? "active" : ""}`}
                            onMouseDown={(e) => e.preventDefault()}
                            onClick={() => setRequestImage((v) => !v)}
                          >
                            <span className="persona-tool-ico">🎨</span>
                            <span className="persona-tool-txt">분위기 이미지 요청</span>
                            <span className={`persona-tool-pill ${requestImage ? "on" : ""}`}>
                              {requestImage ? "ON" : "OFF"}
                            </span>
                          </button>

                          <button
                            type="button"
                            className={`persona-tool-item ${attachedImagePath ? "active" : ""}`}
                            onMouseDown={(e) => e.preventDefault()}
                            onClick={() => {
                              setComposerToolsOpen(false);
                              void handlePickImage();
                            }}
                          >
                            <span className="persona-tool-ico">🖼️</span>
                            <span className="persona-tool-txt">사진 파일 첨부</span>
                            <span className="persona-tool-hint">Ctrl+V</span>
                          </button>

                          {ttsCfg.has_gemini_keys && (
                            <button
                              type="button"
                              className={`persona-tool-item ${autoVoice ? "active" : ""}`}
                              onMouseDown={(e) => e.preventDefault()}
                              onClick={() => {
                                if (autoVoice) stopSpeaking();
                                setAutoVoice((v) => !v);
                              }}
                            >
                              <span className="persona-tool-ico">{autoVoice ? "🔊" : "🔇"}</span>
                              <span className="persona-tool-txt">답장 자동 음성읽기</span>
                              <span className={`persona-tool-pill ${autoVoice ? "on" : ""}`}>
                                {autoVoice ? "ON" : "OFF"}
                              </span>
                            </button>
                          )}
                          <button
                            type="button"
                            className={`persona-tool-item ${museVoiceEnabled ? "active" : ""}`}
                            onMouseDown={(e) => e.preventDefault()}
                            onClick={() => {
                              setMuseVoiceEnabled((v) => {
                                const next = !v;
                                try { window.localStorage.setItem("nyangsub_muse_voice", next ? "on" : "off"); } catch {}
                                return next;
                              });
                            }}
                          >
                            <span className="persona-tool-ico">🎙️</span>
                            <span className="persona-tool-txt">릴리 목소리 버튼 (Muse)</span>
                            <span className={`persona-tool-pill ${museVoiceEnabled ? "on" : ""}`}>
                              {museVoiceEnabled ? "ON" : "OFF"}
                            </span>
                          </button>
                          <button
                            type="button"
                            aria-pressed={museVoiceAuto}
                            className={`persona-tool-item ${museVoiceAuto ? "active" : ""}`}
                            onMouseDown={(e) => e.preventDefault()}
                            onClick={toggleMuseVoiceAuto}
                          >
                            <span className="persona-tool-ico">📌</span>
                            <span className="persona-tool-txt">릴리 목소리 고정 (자막 동시)</span>
                            <span className={`persona-tool-pill ${museVoiceAuto ? "on" : ""}`}>
                              {museVoiceAuto ? "ON" : "OFF"}
                            </span>
                          </button>
                        </div>
                      )}
                    </div>

                    <textarea
                      key={activeSession.id}
                      ref={textareaRef}
                      className="persona-input"
                      rows={1}
                      spellCheck={false}
                      placeholder={
                        sending
                          ? `${activeSession.persona_name} 작업 중… 미리 입력하고 Enter로 예약 전송`
                          : `${activeSession.persona_name}에게 메시지 보내기`
                      }
                      value={input}
                      onChange={(e) => setInput(e.target.value)}
                      onPaste={handlePaste}
                      onCompositionEnd={(e) => {
                        if (pendingSendAfterComposeRef.current) {
                          pendingSendAfterComposeRef.current = false;
                          const val = e.currentTarget.value;
                          window.setTimeout(() => {
                            if (val.trim() || attachedImagePath || shareScreen) {
                              setInput("");
                              void sendTurn(val);
                            }
                          }, 0);
                        }
                      }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && !e.shiftKey) {
                          e.preventDefault();
                          if (e.nativeEvent.isComposing || e.keyCode === 229) {
                            // 한글 IME 마지막 음절 조합 중 Enter: 조합 확정 직후 1회로 즉시 전송
                            pendingSendAfterComposeRef.current = true;
                            const fallbackVal = e.currentTarget.value;
                            window.setTimeout(() => {
                              if (pendingSendAfterComposeRef.current) {
                                pendingSendAfterComposeRef.current = false;
                                const latest = textareaRef.current?.value ?? fallbackVal;
                                if (latest.trim() || attachedImagePath || shareScreen || requestImage) {
                                  setInput("");
                                  void sendTurn(latest);
                                }
                              }
                            }, 40);
                          } else {
                            void sendTurn();
                          }
                        }
                      }}
                    />

                    <button
                      type="button"
                      tabIndex={-1}
                      onMouseDown={(e) => e.preventDefault()}
                      className={`persona-img-toggle persona-mic-btn halo-btn ${listening ? "listening" : ""}`}
                      onClick={toggleVoiceInput}
                      title="음성으로 말하기 (한국어)"
                      aria-label="음성 입력"
                    >
                      <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                        <rect x="9" y="2" width="6" height="12" rx="3" />
                        <path d="M5 10a7 7 0 0 0 14 0" />
                        <line x1="12" y1="19" x2="12" y2="22" />
                      </svg>
                    </button>

                    {isCurrentSending && (
                      <button
                        type="button"
                        className="btn danger persona-send-btn persona-stop-btn halo-btn"
                        onClick={() => void handleCancelTurn()}
                        title="현재 답변 생성 중단"
                      >
                        ⏹
                      </button>
                    )}

                    <button
                      type="button"
                      className="btn primary persona-send-btn halo-btn"
                      disabled={!input.trim() && !attachedImagePath && !shareScreen && !requestImage}
                      onClick={() => void sendTurn()}
                      title={sending ? "예약 전송 (작업 끝나면 바로 발송)" : "전송 (Enter)"}
                    >
                      ↑
                    </button>
                  </footer>
                </div>
              </div>

              {/* 우측 접이식 페르소나 · PC 서비스 · 장기 기억 설정 패널 */}
              {inspectorOpen && (
                <>
                  <div
                    className={`persona-resizer ${resizingSide === "inspector" ? "active" : ""}`}
                    onMouseDown={(e) => startResize("inspector", e)}
                    onDoubleClick={() => {
                      setInspectorWidth(330);
                      try { window.localStorage.setItem("nyangsub_persona_insp_w", "330"); } catch {}
                    }}
                    title="드래그해 폭 조절 · 더블클릭 기본값"
                    role="separator"
                    aria-orientation="vertical"
                  />
                  <aside className="persona-inspector" style={{ width: inspectorWidth }}>
                    {/* 구름이 상황 요약 — 기본 컴팩트(설정 공간 확보) / 클릭해 크게 보기 */}
                    <div className={`gureumi-card ${gureumiExpanded ? "expanded" : "compact"}`}>
                      <button
                        type="button"
                        className="persona-insp-close halo-btn"
                        onClick={() => setInspectorOpen(false)}
                        title="설정 패널 닫기"
                        aria-label="설정 패널 닫기"
                      >
                        ×
                      </button>

                      <div className="gureumi-head-row">
                        <div className="gureumi-avatar-wrap">
                          <img
                            className="gureumi-gif"
                            src="/gureumi.gif"
                            alt="구름이"
                            draggable={false}
                            onClick={() => setGureumiExpanded((v) => !v)}
                            title={gureumiExpanded ? "클릭해 컴팩트하게 접기" : "클릭해 구름이 크게 보기"}
                          />
                          <button
                            type="button"
                            className="gureumi-edit-badge halo-btn"
                            onClick={() => {
                              setInspectorTab("persona");
                              window.setTimeout(() => editNameInputRef.current?.focus(), 40);
                            }}
                            title="페르소나 이름·성격 편집"
                            aria-label="페르소나 편집"
                          >
                            <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                              <path d="M17 3a2.85 2.85 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z" />
                            </svg>
                          </button>
                        </div>

                        <div className="gureumi-meta">
                          <div className="gureumi-title-line">
                            <span className="gureumi-name">구름이</span>
                            <span className={`gureumi-conn ${mcpStatus?.running || activeSession.chat_url ? "on" : ""}`}>
                              <span className={`status-dot ${mcpStatus?.running || activeSession.chat_url ? "on" : ""}`} />
                              {mcpStatus?.running ? "연결됨" : activeSession.chat_url ? "대화 연결됨" : "대기 중"}
                            </span>
                          </div>
                          {!gureumiExpanded && (
                            <div className="gureumi-compact-sub">
                              {mcpStatus?.running ? `MCP ${mcpStatus.tools_count}${mcpStatus.cua_enabled ? " · CUA" : ""}` : "MCP 꺼짐"}
                              {" · "}
                              {chrome?.running ? "Chrome 실행중" : "Chrome 대기"}
                            </div>
                          )}
                        </div>

                        <button
                          type="button"
                          className="gureumi-toggle-btn"
                          onClick={() => setGureumiExpanded((v) => !v)}
                          title={gureumiExpanded ? "요약 접기 (설정 넓게 보기)" : "구름이 크게 보기"}
                          aria-label={gureumiExpanded ? "요약 접기" : "구름이 크게 보기"}
                        >
                          {gureumiExpanded ? "▴" : "▾"}
                        </button>
                      </div>

                      {gureumiExpanded && (
                        <div className="gureumi-summary">
                          <div>{mcpStatus?.running ? `MCP 켜짐 · 도구 ${mcpStatus.tools_count}개${mcpStatus.cua_enabled ? " · CUA" : ""}` : "MCP 꺼짐"}</div>
                          <div>
                            {chrome?.running
                              ? `Chrome · ${chrome.mode === "submarine" ? "잠수함" : chrome.mode === "shown" ? "표시" : chrome.mode === "hidden" ? "숨김" : chrome.mode ?? "켜짐"}${chrome.login === "logged_in" ? " · 로그인됨" : chrome.login === "login_required" ? " · 로그인 필요" : ""}`
                              : "Chrome 꺼짐 · 첫 대화 시 자동 기동"}
                          </div>
                          <div>
                            {activeSession.persona_name}와 대화 중 · 메시지 {messages.length}개 · 대화방 {sessions.length}개
                          </div>
                        </div>
                      )}
                    </div>

                    <div className="persona-insp-tabs-wrap">
                      <div className="persona-insp-tabs">
                        <button
                          type="button"
                          className={`persona-insp-tab ${inspectorTab === "persona" ? "active" : ""}`}
                          onClick={() => setInspectorTab("persona")}
                        >
                          🎭 입히기
                        </button>
                        <button
                          type="button"
                          className={`persona-insp-tab ${inspectorTab === "engine" ? "active" : ""}`}
                          onClick={() => setInspectorTab("engine")}
                        >
                          ⚡ PC·속도
                        </button>
                        <button
                          type="button"
                          className={`persona-insp-tab ${inspectorTab === "memory" ? "active" : ""}`}
                          onClick={() => setInspectorTab("memory")}
                        >
                          🧠 기억 ({memories.length})
                        </button>
                      </div>
                    </div>

                  <div className="persona-insp-body">
                    {inspectorTab === "persona" && (
                      <>
                        <div className="persona-field">
                          <label className="prop-label">화면 · 글자</label>
                          <div className="persona-mini-row">
                            <div className="persona-field" style={{ flex: 1 }}>
                              <label className="prop-label">글자 크기</label>
                              <select
                                className="select"
                                value={fontSize}
                                onChange={(e) =>
                                  onFontSizeChange(e.target.value as "small" | "medium" | "large")
                                }
                              >
                                <option value="small">작게 (14px)</option>
                                <option value="medium">기본 (15.5px)</option>
                                <option value="large">크게 (17px)</option>
                              </select>
                            </div>
                            <div className="persona-field" style={{ flex: 1 }}>
                              <label className="prop-label">배경</label>
                              <select
                                className="select"
                                value={theme}
                                onChange={(e) =>
                                  onThemeChange(
                                    e.target.value as "light" | "muse" | "issuemeter" | "dark"
                                  )
                                }
                              >
                                <option value="muse">뮤즈 (밝은 중립)</option>
                                <option value="light">기존 크림</option>
                                <option value="issuemeter">이슈미터</option>
                                <option value="dark">어둡게</option>
                              </select>
                            </div>
                          </div>
                        </div>
                        <div className="persona-field">
                          <label className="prop-label">내 호칭 / 닉네임 (비우면 호칭 없이 대화)</label>
                          <div className="persona-mini-row">
                            <input
                              className="input"
                              style={{ flex: 1 }}
                              placeholder="예: 비누 (미입력 시 임의 이름 호출 안 함)"
                              value={userNickname}
                              onChange={(e) => setUserNickname(e.target.value)}
                            />
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() => {
                                void invoke<string>("persona_user_name_set", { name: userNickname })
                                  .then((saved) => {
                                    setUserNickname(saved);
                                    onToast(
                                      saved
                                        ? `내 호칭을 '${saved}'(으)로 저장했습니다.`
                                        : "내 호칭을 비웠습니다.",
                                      "success",
                                      2200
                                    );
                                  })
                                  .catch((e) => onToast(`호칭 저장 실패: ${String(e)}`, "error"));
                              }}
                            >
                              저장
                            </button>
                          </div>
                        </div>

                        <div className="persona-field">
                          <label className="prop-label">대화 도중 다른 페르소나 갈아입히기</label>
                          <select
                            className="select"
                            defaultValue=""
                            onChange={(e) => {
                              if (e.target.value) {
                                void swapPersonaMidChat(e.target.value);
                                e.target.value = "";
                              }
                            }}
                          >
                            <option value="">프리셋 선택해 즉시 갈아입히기…</option>
                            {presets.map((p) => (
                              <option key={p.id} value={p.id}>
                                {p.name} — {p.tagline}
                              </option>
                            ))}
                          </select>
                        </div>

                        <div className="persona-field">
                          <label className="prop-label">대화방 제목</label>
                          <input
                            className="input"
                            value={editTitle}
                            onChange={(e) => setEditTitle(e.target.value)}
                          />
                        </div>

                        <div className="persona-field">
                          <label className="prop-label">페르소나 이름</label>
                          <input
                            ref={editNameInputRef}
                            className="input"
                            value={editName}
                            onChange={(e) => setEditName(e.target.value)}
                          />
                        </div>

                        <div className="persona-field">
                          <label className="prop-label">성격 · 말투 · 관계 프롬프트</label>
                          <textarea
                            className="input persona-prompt-ta"
                            value={editPrompt}
                            onChange={(e) => setEditPrompt(e.target.value)}
                          />
                        </div>

                        <div className="persona-mini-row">
                          <div className="persona-field" style={{ flex: 1 }}>
                            <label className="prop-label">대화 스타일</label>
                            <select
                              className="select"
                              value={editStyle}
                              onChange={(e) => setEditStyle(e.target.value)}
                            >
                              <option value="her">Her 감성 (기본)</option>
                              <option value="casual">편한 반말</option>
                              <option value="polite">정중한 존댓말</option>
                              <option value="roleplay">롤플레이 (지문+대사)</option>
                              <option value="concise">간결·핵심</option>
                            </select>
                          </div>
                          <div className="persona-field" style={{ flex: 1 }}>
                            <label className="prop-label">답변 호흡</label>
                            <select
                              className="select"
                              value={editLength}
                              onChange={(e) => setEditLength(e.target.value)}
                            >
                              <option value="tikitaka">티키타카 (카톡 1~2줄 · 추천)</option>
                              <option value="short">짧게 (2~3문장)</option>
                              <option value="medium">보통 (3~5문장)</option>
                              <option value="detailed">자세히</option>
                            </select>
                          </div>
                        </div>

                        <div className="persona-field">
                          <label className="prop-label">캐릭터 테마 색상</label>
                          <div className="persona-swatch-row">
                            {ACCENT_COLORS.map((c) => (
                              <button
                                key={c}
                                type="button"
                                className={`persona-swatch ${editColor === c ? "active" : ""}`}
                                style={{ background: c }}
                                onClick={() => setEditColor(c)}
                              />
                            ))}
                          </div>
                        </div>

                          <div className="persona-field">
                            <label className="prop-label">🎙️ 캐릭터 목소리 (뮤즈 · MS)</label>
                          <button
                            type="button"
                            className="btn sm"
                            style={{ marginBottom: 6 }}
                            onClick={() => setVoicePickerOpen(true)}
                          >
                            🎙️ 목소리 고르기 · 테스트 듣기
                          </button>
                            <select
                              className="select"
                              value={editVoice}
                              onChange={(e) => {
                                setEditVoice(e.target.value);
                                void saveSessionSettings({ voice: e.target.value }, true);
                              }}
                            >
                              <optgroup label="여자 목소리">
                                {voices.filter((v) => v.gender === "F").map((v) => (
                                  <option key={v.id} value={v.id}>
                                    {v.label} — {v.style}
                                  </option>
                                ))}
                              </optgroup>
                              <optgroup label="남자 목소리">
                                {voices.filter((v) => v.gender === "M").map((v) => (
                                  <option key={v.id} value={v.id}>
                                    {v.label} — {v.style}
                                  </option>
                                ))}
                              </optgroup>
                            </select>
                          </div>

                          <div className="persona-mini-row">
                            <select
                              className="select"
                              style={{ flex: 1 }}
                              value={editRate}
                              onChange={(e) => {
                                setEditRate(e.target.value);
                                void saveSessionSettings({ voice_rate: e.target.value }, true);
                              }}
                            >
                              <option value="-4%">속도 -4%</option>
                              <option value="+0%">속도 기본</option>
                              <option value="+3%">속도 +3%</option>
                              <option value="+4%">속도 +4%</option>
                              <option value="+5%">속도 +5%</option>
                              <option value="+6%">속도 +6%</option>
                              <option value="+10%">속도 +10%</option>
                              {!["-4%", "+0%", "+3%", "+4%", "+5%", "+6%", "+10%"].includes(editRate) &&
                                editRate && <option value={editRate}>속도 {editRate}</option>}
                            </select>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() =>
                                void speakText(
                                  `안녕, 나는 ${activeSession.persona_name}이야. 이 목소리 어때?`,
                                  undefined,
                                  editVoice,
                                  editRate
                                )
                              }
                            >
                              🔊 미리듣기
                            </button>
                          </div>

                        <div className="persona-mini-row">
                          <button
                            type="button"
                            className="btn primary"
                            style={{ flex: 1 }}
                            disabled={savingSettings}
                            onClick={() => void saveSessionSettings()}
                          >
                            {savingSettings ? "저장 중…" : "설정 적용"}
                          </button>
                          <button
                            type="button"
                            className="btn sm"
                            onClick={() =>
                              void saveSessionSettings({ pinned: !activeSession.pinned })
                            }
                            title="좌측 목록 상단 고정"
                          >
                            {activeSession.pinned ? "📌 고정됨" : "📌 고정"}
                          </button>
                        </div>

                        <button
                          type="button"
                          className="btn sm"
                          onClick={() => void saveCurrentAsPreset()}
                        >
                          💾 현재 설정을 내 프리셋으로 저장
                        </button>
                      </>
                    )}

                    {inspectorTab === "engine" && (
                      <>
                        <div className="persona-field">
                          <label className="prop-label">응답 속도 / 모델 선호 (추가 과금 0원)</label>
                          <select
                            className="select"
                            value={editSpeed}
                            onChange={(e) => {
                              setEditSpeed(e.target.value);
                              void saveSessionSettings({ model_speed: e.target.value }, true);
                            }}
                          >
                            <option value="fast">⚡ 빠른 채팅 (1번 모델 · 티키타카 최적)</option>
                            <option value="current">현재 Gemini 선택 유지</option>
                            <option value="deep">🧠 깊은 사고 (2번 모델 · 복잡한 작업)</option>
                          </select>
                        </div>

                        <div className="persona-field">
                          <label className="prop-label">MCP PC 서비스 연동 모드</label>
                          <select
                            className="select"
                            value={editMcpMode}
                            onChange={(e) => {
                              setEditMcpMode(e.target.value);
                              void saveSessionSettings({ mcp_mode: e.target.value }, true);
                            }}
                          >
                            <option value="auto">🤖 자동 의도 감지 (평소 빠르게 · PC 요청 시 MCP)</option>
                            <option value="on">⚡ 매 턴 항상 MCP 사용 (@mcpsrt)</option>
                            <option value="off">끄기 (순수 페르소나 채팅 전용)</option>
                          </select>
                        </div>

                        <label className="persona-check-row">
                          <input
                            type="checkbox"
                            checked={editAutoAllow}
                            onChange={(e) => {
                              setEditAutoAllow(e.target.checked);
                              void saveSessionSettings({ auto_allow_mcp: e.target.checked }, true);
                            }}
                          />
                          <span>Gemini 웹 MCP '항상 허용' 권한 카드 자동 승인 (MCP 도구 카드만 · 일반 권한 카드 제외)</span>
                        </label>

                        <div className="persona-divider" />

                        <details className="persona-tools-card">
                          <summary>
                            🎙️ 음성 설정 (선택 ·{" "}
                            {ttsCfg.has_gemini_keys
                              ? `Gemini 사람 목소리 ON · 키 ${ttsCfg.key_count}개`
                              : "미설정 시 전면 숨김"}
                            )
                          </summary>
                          <div
                            style={{
                              display: "flex",
                              flexDirection: "column",
                              gap: 8,
                              marginTop: 8,
                            }}
                          >
                            <div className="persona-mem-desc">
                              <b>1순위</b>: Gemini AI 사람 목소리 (결제카드 미연결 무료 AI Studio 키 전용 · 0원)
                              <br />
                              <b>2순위</b>: MS Neural TTS (<code>edge_tts</code>, 한도 초과 시 자동 폴백)
                            </div>

                            <div className="persona-field">
                              <label className="prop-label">
                                무료 AI Studio API 키 (줄바꿈/쉼표로 여러 개 로테이션)
                              </label>
                              <textarea
                                className="input"
                                rows={2}
                                style={{ fontFamily: "monospace", fontSize: 11.5 }}
                                placeholder={
                                  ttsCfg.has_gemini_keys
                                    ? `현재 ${ttsCfg.key_count}개 등록됨 — 새로 입력 후 [키 저장]으로 교체`
                                    : "AIzaSy... (결제 미연결 무료 키만 입력)"
                                }
                                value={ttsKeysInput}
                                onChange={(e) => setTtsKeysInput(e.target.value)}
                              />
                              <div className="persona-mini-row">
                                <button
                                  type="button"
                                  className="btn sm primary"
                                  disabled={!ttsKeysInput.trim()}
                                  onClick={() => {
                                    void invoke<typeof ttsCfg>("persona_tts_config_set", {
                                      keysText: ttsKeysInput,
                                    })
                                      .then((next) => {
                                        setTtsCfg(next);
                                        setTtsKeysInput("");
                                        onToast(
                                          next.has_gemini_keys
                                            ? `Gemini 사람 목소리 키 ${next.key_count}개 등록 완료 (전면 듣기 활성화)`
                                            : "유효한 API 키 형식이 아닙니다.",
                                          next.has_gemini_keys ? "success" : "error"
                                        );
                                      })
                                      .catch((e) => onToast(`키 저장 실패: ${String(e)}`, "error"));
                                  }}
                                >
                                  키 저장
                                </button>
                                {ttsCfg.has_gemini_keys && (
                                  <button
                                    type="button"
                                    className="btn sm danger"
                                    onClick={() => {
                                      stopSpeaking();
                                      setAutoVoice(false);
                                      void invoke<typeof ttsCfg>("persona_tts_config_set", {
                                        clearKeys: true,
                                      }).then((next) => {
                                        setTtsCfg(next);
                                        onToast("음성 키를 비우고 전면 TTS 버튼을 숨겼습니다.", "info");
                                      });
                                    }}
                                  >
                                    키 비우기 (숨김)
                                  </button>
                                )}
                              </div>
                            </div>

                            <div className="persona-field">
                              <label className="prop-label">Gemini 음성 모델</label>
                              <select
                                className="select"
                                value={ttsCfg.gemini_model}
                                onChange={(e) => {
                                  const m = e.target.value;
                                  void invoke<typeof ttsCfg>("persona_tts_config_set", {
                                    geminiModel: m,
                                  }).then(setTtsCfg);
                                }}
                              >
                                <option value="gemini-2.5-flash-preview-tts">
                                  gemini-2.5-flash-preview-tts (무료 티어 안정)
                                </option>
                                <option value="gemini-3.8-flash-tts">
                                  gemini-3.8-flash-tts (최신 감정 연기)
                                </option>
                                <option value="gemini-3.1-flash-tts-preview">
                                  gemini-3.1-flash-tts-preview
                                </option>
                              </select>
                            </div>

                            <label className="persona-check-row">
                              <input
                                type="checkbox"
                                checked={ttsCfg.allow_ms_fallback}
                                onChange={(e) => {
                                  void invoke<typeof ttsCfg>("persona_tts_config_set", {
                                    allowMsFallback: e.target.checked,
                                  }).then(setTtsCfg);
                                }}
                              />
                              <span>무료 한도(429) 초과 시 2순위 MS Neural TTS 자동 폴백</span>
                            </label>
                          </div>
                        </details>

                        <div className="persona-divider" />

                        <div className="persona-field">
                          <label className="prop-label">🖥️ PC 서비스 즉시 실행 (0ms 로컬)</label>
                          <div className="persona-pc-grid">
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() => void handleQuickCaptureAttach()}
                            >
                              👁️ 화면 캡처 첨부
                            </button>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() =>
                                void runQuickPcTool(
                                  "nyangsub_control",
                                  { action: "add_potplayer" },
                                  "팟플→자막큐 추가"
                                )
                              }
                            >
                              🎬 팟플→자막큐
                            </button>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() =>
                                void runQuickPcTool("pc_system_info", {}, "PC 상태 조회")
                              }
                            >
                              💻 PC 상태
                            </button>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() =>
                                void runQuickPcTool(
                                  "pc_media_control",
                                  { action: "play_pause" },
                                  "미디어 재생/일시정지"
                                )
                              }
                            >
                              ⏯ 재생/정지
                            </button>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() =>
                                void runQuickPcTool(
                                  "pc_media_control",
                                  { action: "volume_down", steps: 3 },
                                  "볼륨 낮춤"
                                )
                              }
                            >
                              🔉 볼륨 -
                            </button>
                            <button
                              type="button"
                              className="btn sm"
                              onClick={() =>
                                void runQuickPcTool(
                                  "pc_media_control",
                                  { action: "volume_up", steps: 3 },
                                  "볼륨 높임"
                                )
                              }
                            >
                              🔊 볼륨 +
                            </button>
                          </div>
                        </div>

                        {activeSession.chat_url && (
                          <button
                            type="button"
                            className="btn sm"
                            onClick={() => void onOpenUrl(activeSession.chat_url!)}
                          >
                            🌐 연결된 Gemini 웹 대화 열기
                          </button>
                        )}
                      </>
                    )}

                    {inspectorTab === "memory" && (
                      <>
                        <div className="persona-mem-desc">
                          여기 저장된 기억은 새 세션을 열거나 대화 링크가 바뀌어도 페르소나가 계속
                          기억합니다.
                        </div>
                        <div className="persona-field">
                          <div className="persona-mini-row">
                            <select
                              className="select"
                              style={{ flex: 1 }}
                              value={newMemScope}
                              onChange={(e) =>
                                setNewMemScope(e.target.value as "global" | "session")
                              }
                            >
                              <option value="global">모든 페르소나 공용</option>
                              <option value="session">이 대화방 전용</option>
                            </select>
                            <select
                              className="select"
                              style={{ flex: 1 }}
                              value={newMemCat}
                              onChange={(e) => setNewMemCat(e.target.value)}
                            >
                              <option value="fact">사실</option>
                              <option value="preference">취향</option>
                              <option value="project">작업·프로젝트</option>
                              <option value="schedule">일정·약속</option>
                            </select>
                          </div>
                          <div className="persona-mini-row">
                            <input
                              className="input"
                              style={{ flex: 1 }}
                              placeholder="기억할 내용 입력 (예: 아이스 아메리카노 좋아함)"
                              value={newMemText}
                              onChange={(e) => setNewMemText(e.target.value)}
                              onKeyDown={(e) => {
                                if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                                  e.preventDefault();
                                  void handleAddMemory();
                                }
                              }}
                            />
                            <button
                              type="button"
                              className="btn sm primary"
                              disabled={!newMemText.trim()}
                              onClick={() => void handleAddMemory()}
                            >
                              추가
                            </button>
                          </div>
                        </div>

                        <div className="persona-mem-list">
                          {memories.length === 0 ? (
                            <div className="persona-empty-rail">
                              저장된 장기 기억이 없습니다.
                              <br />
                              대화 중 &quot;이거 기억해줘&quot;라고 말하거나 위에서 직접 추가하세요.
                            </div>
                          ) : (
                            memories.map((mem) => (
                              <div key={mem.id} className="persona-mem-item">
                                <div className="persona-mem-top">
                                  <span className="persona-mem-badge">
                                    {mem.scope === "global" ? "공용" : "이 방"} ·{" "}
                                    {({
                                      fact: "사실",
                                      preference: "취향",
                                      project: "작업·프로젝트",
                                      schedule: "일정·약속",
                                      routine: "루틴",
                                      context: "맥락",
                                      relationship: "관계",
                                    } as Record<string, string>)[mem.category] ?? mem.category}
                                  </span>
                                  <button
                                    type="button"
                                    className="persona-mini-act danger"
                                    onClick={() => void handleDeleteMemory(mem.id)}
                                  >
                                    ×
                                  </button>
                                </div>
                                <div className="persona-mem-text">{mem.content}</div>
                              </div>
                            ))
                          )}
                        </div>

                        <button
                          type="button"
                          className="btn sm"
                          disabled={sending}
                          onClick={() => void handleCompressSession()}
                          title="최근 대화를 기억에 압축 저장하고 새 Gemini 웹 세션으로 속도를 회복합니다"
                        >
                          🗜️ 기억 압축 & 새 세션으로 가볍게 이어가기
                        </button>
                      </>
                    )}
                  </div>
                </aside>
                </>
              )}
            </div>
          </>
        )}
      </section>

      {voicePickerOpen && activeSession && (
        <div className="persona-voice-picker-backdrop" onClick={() => setVoicePickerOpen(false)}>
          <div className="persona-voice-picker" onClick={(e) => e.stopPropagation()}>
            <div className="persona-voice-picker-head">
              <b>🎙️ {activeSession.persona_name} 목소리 고르기</b>
              <button type="button" className="btn sm" onClick={() => setVoicePickerOpen(false)}>닫기</button>
            </div>
            <p className="persona-voice-picker-hint">▶ 테스트로 들어보고, 마음에 드는 목소리를 선택하세요. 선택하면 바로 저장돼요.</p>
            {(["F", "M"] as const).map((g) => (
              <div key={g}>
                <div className="persona-voice-picker-group">{g === "F" ? "여자 목소리" : "남자 목소리"}</div>
                {voices.filter((v) => v.gender === g).map((v) => {
                  const selected = (activeSession.voice || editVoice) === v.id;
                  return (
                    <div key={v.id} className={`persona-voice-row ${selected ? "selected" : ""}`}>
                      <div className="persona-voice-row-txt">
                        <b>{v.label}</b>
                        <span>{v.style}</span>
                      </div>
                      <button
                        type="button"
                        className="btn sm"
                        disabled={voiceTestId === v.id}
                        onClick={() => void testVoice(v)}
                      >
                        {voiceTestId === v.id ? "재생 중…" : "▶ 테스트"}
                      </button>
                      <button
                        type="button"
                        className={`btn sm ${selected ? "primary" : ""}`}
                        disabled={selected}
                        onClick={() => chooseVoice(v.id)}
                      >
                        {selected ? "선택됨" : "선택"}
                      </button>
                    </div>
                  );
                })}
              </div>
            ))}
          </div>
        </div>
      )}

      {lightboxSrc && (
        <div className="persona-lightbox" onClick={() => setLightboxSrc(null)}>
          <img src={lightboxSrc} onError={() => setLightboxSrc(null)} alt="확대 이미지" />
        </div>
      )}
    </div>
  );
}
