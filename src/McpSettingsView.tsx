import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import {
  IconBroom,
  IconCheckCircle,
  IconCopy,
  IconEye,
  IconEyeOff,
  IconFolderOpen,
  IconGlobe,
  IconRefresh,
  IconServer,
  IconShield,
} from "./Icons";

export interface McpConfig {
  enabled: boolean;
  auto_start: boolean;
  close_to_tray: boolean;
  mode: "tunnel" | "tailscale" | "https" | "http" | string;
  port: number;
  workspace: string;
  auth_token: string;
  custom_domain: string;
  cert_path: string;
  key_path: string;
  cua_enabled: boolean;
  tailscale_port: number;
}

export interface McpStatus {
  running: boolean;
  external_owner: boolean;
  scheme: string;
  port: number;
  mode: string;
  tunnel_running: boolean;
  tunnel_url: string;
  tailscale_funnel_running: boolean;
  tailscale_funnel_url: string;
  public_mcp_url: string;
  public_sse_url: string;
  local_mcp_url: string;
  cua_enabled: boolean;
  cua_available: boolean;
  cua_tools_count: number;
  base_tools_count?: number;
  tools_count: number;
  cloudflared_available: boolean;
  last_error: string | null;
}

interface TailscaleIssue {
  code: string;
  title: string;
  detail: string;
  action_label: string;
  action_type: "install" | "up" | "open_url" | "switch_port" | string;
  action_url: string | null;
  suggested_port: number | null;
}

interface TailscaleDiag {
  installed: boolean;
  exe_path: string;
  running: boolean;
  backend_state: string;
  auth_url: string;
  dns_name: string;
  node_id: string;
  magic_dns_enabled: boolean;
  https_cert_enabled: boolean;
  funnel_active: boolean;
  funnel_url: string;
  port_8443_conflict: string | null;
  port_10000_conflict: string | null;
  recommended_port: number;
  ready: boolean;
  issues: TailscaleIssue[];
}

interface Props {
  status: McpStatus | null;
  busy: boolean;
  onToggle: () => Promise<void>;
  onRefreshStatus: () => Promise<void>;
  onOpenUrl: (url: string) => Promise<void>;
  onCopy: (text: string, label: string) => Promise<void>;
  showToast: (text: string, kind?: "info" | "success" | "error", durationMs?: number) => void;
}

export default function McpSettingsView({
  status,
  busy,
  onToggle,
  onRefreshStatus,
  onOpenUrl,
  onCopy,
  showToast,
}: Props) {
  const [cfg, setCfg] = useState<McpConfig | null>(null);
  const [saving, setSaving] = useState(false);
  const [cuaBusy, setCuaBusy] = useState(false);
  const [showToken, setShowToken] = useState(false);
  const [logs, setLogs] = useState<string[]>([]);
  const [cfDownloading, setCfDownloading] = useState(false);
  const [tsDiag, setTsDiag] = useState<TailscaleDiag | null>(null);
  const [tsBusy, setTsBusy] = useState(false);
  const [tsInstalling, setTsInstalling] = useState(false);

  const loadConfig = useCallback(async () => {
    try {
      setCfg(await invoke<McpConfig>("mcp_get_config"));
    } catch (e) {
      showToast(`MCP 설정 조회 실패: ${String(e)}`, "error");
    }
  }, [showToast]);

  const loadLogs = useCallback(async () => {
    try {
      setLogs(await invoke<string[]>("mcp_logs"));
    } catch {
      /* 무시 */
    }
  }, []);

  useEffect(() => {
    void loadConfig();
    void loadLogs();
    void onRefreshStatus();
    const timer = window.setInterval(() => void loadLogs(), 4000);
    return () => window.clearInterval(timer);
  }, [loadConfig, loadLogs, onRefreshStatus]);

  const saveConfig = useCallback(
    async (nextCfg?: McpConfig) => {
      const target = nextCfg ?? cfg;
      if (!target) return;
      setSaving(true);
      try {
        await invoke<McpStatus>("mcp_save_config", { cfg: target });
        await loadConfig();
        await onRefreshStatus();
        await loadLogs();
        showToast(
          status?.running && !status.external_owner
            ? "MCP 설정이 저장되어 서버에 즉시 반영되었습니다."
            : "MCP 설정이 저장되었습니다.",
          "success"
        );
      } catch (e) {
        showToast(`MCP 설정 저장 실패: ${String(e)}`, "error");
        // 백엔드가 이전 설정으로 롤백했으므로 화면도 실제 저장값으로 다시 맞춘다
        await loadConfig();
        await onRefreshStatus();
      } finally {
        setSaving(false);
      }
    },
    [cfg, loadConfig, loadLogs, onRefreshStatus, showToast, status?.running, status?.external_owner]
  );

  const pickWorkspace = useCallback(async () => {
    const sel = await open({ directory: true, multiple: false, title: "MCP 작업 루트 폴더 선택" });
    if (typeof sel === "string" && cfg) {
      setCfg({ ...cfg, workspace: sel });
    }
  }, [cfg]);

  const pickCertFile = useCallback(
    async (field: "cert_path" | "key_path") => {
      const sel = await open({
        multiple: false,
        title: field === "cert_path" ? "SSL 인증서 파일 (.pem / .crt / .cer)" : "SSL 개인키 파일 (.key / .pem)",
        filters: [{ name: "SSL", extensions: ["pem", "crt", "cer", "key"] }],
      });
      if (typeof sel === "string" && cfg) {
        setCfg({ ...cfg, [field]: sel });
      }
    },
    [cfg]
  );

  const autoDetectCert = useCallback(async () => {
    if (!cfg) return;
    try {
      const hit = await invoke<[string, string] | null>("mcp_auto_detect_cert", {
        domain: cfg.custom_domain,
        workspace: cfg.workspace,
      });
      if (!hit) {
        showToast("작업 폴더 내 certs/acme 또는 acme_sync/ssl 에서 일치하는 인증서를 찾지 못했습니다.", "info");
        return;
      }
      setCfg({ ...cfg, cert_path: hit[0], key_path: hit[1] });
      showToast("로컬 SSL 인증서/키 쌍을 자동으로 찾았습니다. [설정 저장]을 눌러 반영하세요.", "success");
    } catch (e) {
      showToast(`인증서 탐색 실패: ${String(e)}`, "error");
    }
  }, [cfg, showToast]);

  const regenToken = useCallback(
    async (clear: boolean) => {
      try {
        const tok = await invoke<string>("mcp_regenerate_token", { clear });
        setCfg((prev) => (prev ? { ...prev, auth_token: tok } : prev));
        await onRefreshStatus();
        showToast(clear ? "보안 토큰을 제거했습니다." : "새 보안 토큰이 발급되었습니다.", "success");
      } catch (e) {
        showToast(`토큰 변경 실패: ${String(e)}`, "error");
      }
    },
    [onRefreshStatus, showToast]
  );

  const toggleCua = useCallback(
    async (next: boolean) => {
      setCuaBusy(true);
      try {
        await invoke<McpStatus>("mcp_toggle_cua", { enabled: next });
        setCfg((prev) => (prev ? { ...prev, cua_enabled: next } : prev));
        await onRefreshStatus();
        await loadLogs();
        showToast(
          next ? "CUA GUI 제어 권한이 활성화(ON)되었습니다." : "CUA GUI 제어 권한이 회수(OFF)되었습니다.",
          "success"
        );
      } catch (e) {
        showToast(`CUA 전환 실패: ${String(e)}`, "error");
      } finally {
        setCuaBusy(false);
      }
    },
    [loadLogs, onRefreshStatus, showToast]
  );

  const ensureCloudflared = useCallback(async () => {
    setCfDownloading(true);
    showToast("cloudflared.exe 를 공식 릴리즈에서 다운로드 중입니다…", "info", 12000);
    try {
      const p = await invoke<string>("mcp_ensure_cloudflared");
      await onRefreshStatus();
      showToast(`cloudflared 준비 완료: ${p}`, "success");
    } catch (e) {
      showToast(`cloudflared 다운로드 실패: ${String(e)}`, "error");
    } finally {
      setCfDownloading(false);
    }
  }, [onRefreshStatus, showToast]);

  const addFirewallRule = useCallback(async () => {
    const port = cfg?.port ?? 8780;
    try {
      const msg = await invoke<string>("mcp_add_firewall_rule", { port });
      showToast(msg, "info");
    } catch (e) {
      showToast(`방화벽 규칙 등록 실패: ${String(e)}`, "error");
    }
  }, [cfg?.port, showToast]);

  const runTailscaleDiag = useCallback(
    async (port?: number) => {
      setTsBusy(true);
      try {
        const d = await invoke<TailscaleDiag>("mcp_tailscale_diagnose", {
          funnelPort: port ?? cfg?.tailscale_port ?? 8443,
          mcpPort: cfg?.port ?? 8780,
        });
        setTsDiag(d);
      } catch (e) {
        showToast(`Tailscale 상태 진단 실패: ${String(e)}`, "error");
      } finally {
        setTsBusy(false);
      }
    },
    [cfg?.tailscale_port, cfg?.port, showToast]
  );

  useEffect(() => {
    if (cfg?.mode === "tailscale") {
      void runTailscaleDiag(cfg.tailscale_port);
    }
  }, [cfg?.mode, cfg?.tailscale_port, runTailscaleDiag]);

  const handleTailscaleAction = useCallback(
    async (issue: TailscaleIssue) => {
      if (issue.action_type === "install") {
        setTsInstalling(true);
        showToast("Tailscale 설치를 시작합니다… (winget)", "info", 10000);
        try {
          const msg = await invoke<string>("mcp_tailscale_install");
          showToast(msg, "success");
          await runTailscaleDiag();
        } catch (e) {
          showToast(`설치 실패: ${String(e)} — 공식 다운로드 페이지를 엽니다.`, "error");
          if (issue.action_url) await onOpenUrl(issue.action_url);
        } finally {
          setTsInstalling(false);
        }
        return;
      }
      if (issue.action_type === "up") {
        setTsBusy(true);
        try {
          const d = await invoke<TailscaleDiag>("mcp_tailscale_up", {
            mcpPort: cfg?.port ?? 8780,
            funnelPort: cfg?.tailscale_port ?? 8443,
          });
          setTsDiag(d);
          if (d.auth_url) {
            showToast("브라우저에서 Tailscale 로그인을 완료하세요.", "info", 8000);
            await onOpenUrl(d.auth_url);
          } else {
            showToast("Tailscale 로그인/연결이 확인되었습니다.", "success");
          }
        } catch (e) {
          showToast(`Tailscale 연결 실패: ${String(e)}`, "error");
        } finally {
          setTsBusy(false);
        }
        return;
      }
      if (issue.action_type === "open_url" && issue.action_url) {
        await onOpenUrl(issue.action_url);
        showToast("브라우저에서 설정/승인 완료 후 [다시 점검]을 눌러주세요.", "info", 6000);
        return;
      }
      if (issue.action_type === "switch_port" && issue.suggested_port && cfg) {
        const next = { ...cfg, tailscale_port: issue.suggested_port };
        setCfg(next);
        await saveConfig(next);
        await runTailscaleDiag(issue.suggested_port);
      }
    },
    [cfg, onOpenUrl, runTailscaleDiag, saveConfig, showToast]
  );

  const clearLogs = useCallback(async () => {
    try {
      await invoke("mcp_clear_logs");
      setLogs([]);
    } catch {
      /* 무시 */
    }
  }, []);

  const mcpUrl = status?.public_mcp_url || status?.local_mcp_url || "";
  const sseUrl = status?.public_sse_url || "";
  const activeToken = (() => {
    const t = cfg?.auth_token?.trim();
    if (t) return t;
    const m = mcpUrl.match(/[?&]token=([^&#]+)/);
    return m ? decodeURIComponent(m[1]) : "";
  })();
  const claudeJson = JSON.stringify(
    {
      mcpServers: {
        mcpsrt: {
          url: sseUrl || mcpUrl,
        },
      },
    },
    null,
    2
  );

  const dashboardUrl = (() => {
    if (!status?.running) return "";
    const tok = cfg?.auth_token?.trim();
    const qs = tok ? `/?token=${encodeURIComponent(tok)}` : "/";
    if (status.tailscale_funnel_running && status.tailscale_funnel_url) {
      return `${status.tailscale_funnel_url}${qs}`;
    }
    if (status.tunnel_running && status.tunnel_url) return `${status.tunnel_url}${qs}`;
    if (status.scheme === "https" && cfg?.custom_domain?.trim()) {
      return `https://${cfg.custom_domain.trim()}:${status.port}${qs}`;
    }
    return `${status.scheme}://localhost:${status.port}${qs}`;
  })();

  const running = Boolean(status?.running);
  const externalOwner = Boolean(status?.external_owner);

  return (
    <>
      <div className="view-header">
        <div className="view-header-top">
          <h1 className="view-title">웹쫀쿠mcp (웹 antigravity + cua봇)</h1>
          <span className="view-subtitle">
            냥자막 실행 중 내장 웹쫀쿠mcp (웹 antigravity + cua봇) 서버를 유지해 Google Tasks / Gemini Spark에서 PC를 원격 관리합니다
          </span>
        </div>
      </div>

      <div className="page-scroll">
        {/* 1. 마스터 제어 및 연결 URL */}
        <div className="card">
          <div className="card-head">
            <IconServer size={16} />
            <span>웹쫀쿠mcp (웹 antigravity + cua봇) 상태 및 원클릭 제어</span>
            <span
              className={`chip ${
                running ? (externalOwner ? "chip-held_quota" : "chip-harvested") : "chip-canceled"
              }`}
            >
              {running
                ? externalOwner
                  ? `외부 실행 중 (${status?.scheme.toUpperCase()} :${status?.port})`
                  : `가동 중 · ${
                      status?.tailscale_funnel_running
                        ? "Tailscale Funnel"
                        : status?.tunnel_running
                          ? "Cloudflare 터널"
                          : status?.scheme === "https"
                            ? "고정 HTTPS"
                            : "로컬 HTTP"
                    } (:${status?.port})`
                : "꺼짐"}
            </span>
            <label className="mcp-switch" style={{ marginLeft: "auto" }} title="MCP 서버 켜기/끄기">
              <input
                type="checkbox"
                checked={running && !externalOwner}
                disabled={busy || externalOwner}
                onChange={() => void onToggle()}
              />
              <span className="mcp-switch-slider" />
              <span className="mcp-switch-label">
                {busy ? "전환 중…" : running && !externalOwner ? "ON" : "OFF"}
              </span>
            </label>
          </div>

          <div className="card-desc">
            {externalOwner
              ? "같은 포트에 이미 외부 MCP 서버(예: korea.srt.py)가 실행 중입니다. 포트를 변경하거나 외부 서버를 종료한 뒤 켜세요."
              : running
                ? `웹쫀쿠mcp가 활성화되었습니다 (${status?.tools_count ?? 25}개 도구: 기본 ${
                    status?.base_tools_count ?? Math.max(0, (status?.tools_count ?? 25) - (status?.cua_tools_count ?? 0))
                  }개${
                    status?.cua_enabled ? ` + CUA GUI ${status.cua_tools_count}개` : ""
                  }). 아래 /mcp URL을 Google Tasks 맞춤 연결된 앱에 등록하세요.`
                : "부가 기능으로 기본 꺼져 있습니다. 상단 타이틀바의 [MCP] 버튼이나 위 스위치로 언제든 켜고 끌 수 있습니다."}
          </div>

          <div
            style={{
              marginTop: 10,
              padding: "10px 12px",
              borderRadius: 8,
              background: "rgba(128, 128, 128, 0.08)",
              fontSize: 12.5,
              lineHeight: 1.6,
            }}
          >
            <div style={{ fontWeight: 600, marginBottom: 4 }}>
              웹쫀쿠mcp (웹 antigravity + cua봇)를 설정하면 할 수 있는 작업
            </div>
            <ul style={{ margin: 0, paddingLeft: 18 }}>
              <li>
                <b>파일·코드 탐색 및 편집</b>: PC의 폴더·파일 목록 조회, 키워드 검색(grep), 코드·문서 생성 및 정밀 수정
              </li>
              <li>
                <b>터미널 명령 &amp; Git 제어</b>: PowerShell/CMD 명령 실행, 빌드·테스트 자동화 및 Git 상태·커밋·푸시
              </li>
              <li>
                <b>냥자막 상태 및 로그 점검</b>: 자막 번역 앱의 환경설정, 최신 디버그 로그 및 작업 상태 실시간 확인
              </li>
              <li>
                <b>외부 AI·모바일 원격 연결</b>: Cloudflare Tunnel / Tailscale Funnel / 고정 HTTPS로 Google Tasks·Gemini Spark에서 안전하게 접속 (OAuth 2.1 + Bearer 인증)
              </li>
              <li>
                <b>화면·창 GUI 자동화 (CUA 옵션)</b>: CUA 권한 활성화 시 실행 중인 앱 창 확인, 화면 캡처, 마우스 클릭·키보드 입력까지 원격 제어
              </li>
            </ul>
          </div>

          {status?.last_error && (() => {
            const tsMatch = status.last_error.match(/https:\/\/login\.tailscale\.com\/\S+/);
            return (
              <div
                className="mcp-error-banner"
                style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}
              >
                <span style={{ flex: 1 }}>⚠️ {status.last_error}</span>
                {tsMatch && (
                  <button className="btn sm primary" onClick={() => void onOpenUrl(tsMatch[0])}>
                    <IconGlobe size={13} /> Tailscale 승인 페이지 열기
                  </button>
                )}
              </div>
            );
          })()}

          {running && mcpUrl && (
            <div className="mcp-url-box">
              <div className="prop-label">✨ Google Tasks / Gemini Spark 맞춤 앱 URL (/mcp)</div>
              <div className="mcp-url-row">
                <code className="mcp-url-code">{mcpUrl}</code>
                <button className="btn sm primary" onClick={() => void onCopy(mcpUrl, "Google Tasks MCP URL")}>
                  <IconCopy size={13} /> URL 복사
                </button>
              </div>
              <div className="card-row" style={{ marginTop: 6 }}>
                {activeToken && (
                  <button
                    className="btn sm"
                    onClick={() => void onCopy(activeToken, "보안 토큰 (Bearer)")}
                  >
                    <IconCopy size={13} /> 보안 토큰 복사
                  </button>
                )}
                <button
                  className="btn sm"
                  onClick={() => void onCopy(claudeJson, "Claude/Cursor JSON 설정")}
                >
                  <IconCopy size={13} /> Claude/Cursor JSON 복사
                </button>
                {sseUrl && (
                  <button className="btn sm" onClick={() => void onCopy(sseUrl, "SSE URL")}>
                    <IconCopy size={13} /> SSE URL 복사
                  </button>
                )}
                {dashboardUrl && (
                  <button className="btn sm" onClick={() => void onOpenUrl(dashboardUrl)}>
                    <IconGlobe size={13} /> 웹 대시보드 열기
                  </button>
                )}
                <button className="btn sm" onClick={() => void onRefreshStatus()}>
                  <IconRefresh size={13} /> 상태 새로고침
                </button>
              </div>
            </div>
          )}
        </div>

        {cfg && (
          <>
            {/* 2. 접속 방식 및 서버 설정 */}
            <div className="card">
              <div className="card-head">
                <IconGlobe size={15} />
                <span>접속 방식 및 서버 설정</span>
              </div>

              <div className="mcp-form-grid">
                <label className="mcp-field">
                  <span className="prop-label">외부 접속 모드</span>
                  <select
                    className="select"
                    value={cfg.mode}
                    onChange={(e) => setCfg({ ...cfg, mode: e.target.value })}
                  >
                    <option value="tunnel">☁️ Cloudflare Quick Tunnel (포트포워딩 불필요 · 간편)</option>
                    <option value="tailscale">🔗 Tailscale Funnel (포트포워딩 불필요 · 영구 고정 HTTPS)</option>
                    <option value="https">🔐 고정 HTTPS 직결 (고정 도메인 + SSL 인증서 · URL 고정)</option>
                    <option value="http">💻 로컬 HTTP 전용 (이 PC 내부 테스트용)</option>
                  </select>
                </label>

                <label className="mcp-field">
                  <span className="prop-label">서버 포트 (기본 8780)</span>
                  <input
                    className="input"
                    type="number"
                    min={1024}
                    max={65535}
                    value={cfg.port}
                    onChange={(e) =>
                      setCfg({ ...cfg, port: Math.max(1, Math.min(65535, Number(e.target.value) || 8780)) })
                    }
                  />
                </label>
              </div>

              <div className="mcp-field">
                <span className="prop-label">AI 작업 루트 폴더 (상대 경로 기준 폴더)</span>
                <div className="card-row">
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={cfg.workspace}
                    onChange={(e) => setCfg({ ...cfg, workspace: e.target.value })}
                    placeholder="예: C:\srt"
                  />
                  <button className="btn" onClick={() => void pickWorkspace()}>
                    <IconFolderOpen size={13} /> 찾아보기
                  </button>
                </div>
              </div>

              {cfg.mode === "tunnel" && (
                <div className="mcp-subbox">
                  <div className="card-row">
                    <span className="prop-label">cloudflared 엔진</span>
                    <span className={`chip ${status?.cloudflared_available ? "chip-harvested" : "chip-held_quota"}`}>
                      {status?.cloudflared_available ? "준비됨" : "미설치 (켜면 자동 다운로드)"}
                    </span>
                    {!status?.cloudflared_available && (
                      <button
                        className="btn sm"
                        disabled={cfDownloading}
                        onClick={() => void ensureCloudflared()}
                      >
                        {cfDownloading ? "다운로드 중…" : "지금 다운로드"}
                      </button>
                    )}
                  </div>
                  <div className="card-desc">
                    공유기 포트포워딩이나 도메인 없이 즉시 <code>https://*.trycloudflare.com/mcp</code> 주소를 발급합니다.
                    (재시작 시 임시 주소가 바뀌므로 영구 고정 주소가 필요하면 <b>Tailscale Funnel</b> 또는 <b>고정 HTTPS 직결</b> 모드를 사용하세요.)
                  </div>
                </div>
              )}

              {cfg.mode === "tailscale" && (
                <div className="mcp-subbox">
                  <div className="card-row" style={{ flexWrap: "wrap", gap: 6 }}>
                    <span className="prop-label">Tailscale Funnel 상태</span>
                    {tsDiag ? (
                      <>
                        <span className={`chip ${tsDiag.installed ? "chip-harvested" : "chip-canceled"}`}>
                          {tsDiag.installed ? "설치됨" : "미설치"}
                        </span>
                        {tsDiag.installed && (
                          <span className={`chip ${tsDiag.running ? "chip-harvested" : "chip-held_quota"}`}>
                            {tsDiag.running ? "연결됨" : `미연결 (${tsDiag.backend_state || "대기"})`}
                          </span>
                        )}
                        {tsDiag.running && (
                          <span
                            className={`chip ${
                              tsDiag.magic_dns_enabled && tsDiag.https_cert_enabled
                                ? "chip-harvested"
                                : "chip-held_quota"
                            }`}
                          >
                            {tsDiag.magic_dns_enabled && tsDiag.https_cert_enabled
                              ? "MagicDNS · HTTPS ON"
                              : "DNS/HTTPS 설정 필요"}
                          </span>
                        )}
                        <span className={`chip ${tsDiag.ready ? "chip-harvested" : "chip-held_quota"}`}>
                          {tsDiag.ready ? "준비 완료" : `설정 필요 (${tsDiag.issues.length}건)`}
                        </span>
                      </>
                    ) : (
                      <span className="chip chip-held_quota">{tsBusy ? "점검 중…" : "대기"}</span>
                    )}
                    <button
                      className="btn sm"
                      style={{ marginLeft: "auto" }}
                      disabled={tsBusy || tsInstalling}
                      onClick={() => void runTailscaleDiag()}
                    >
                      <IconRefresh size={13} /> {tsBusy ? "점검 중…" : "다시 점검"}
                    </button>
                  </div>

                  <div className="mcp-form-grid" style={{ marginTop: 8 }}>
                    <label className="mcp-field">
                      <span className="prop-label">Funnel 외부 HTTPS 포트 (Tailscale 지원 포트)</span>
                      <select
                        className="select"
                        value={cfg.tailscale_port === 10000 ? 10000 : 8443}
                        onChange={(e) =>
                          setCfg({ ...cfg, tailscale_port: Number(e.target.value) === 10000 ? 10000 : 8443 })
                        }
                      >
                        <option value={8443}>
                          8443 (기본){tsDiag?.port_8443_conflict ? " ⚠️ 사용 중" : ""}
                        </option>
                        <option value={10000}>
                          10000 (대체 포트 — 8443 충돌 시){tsDiag?.port_10000_conflict ? " ⚠️ 사용 중" : ""}
                        </option>
                      </select>
                    </label>

                    <div className="mcp-field">
                      <span className="prop-label">예상 영구 고정 MCP 주소</span>
                      <div className="card-row">
                        <code
                          className="mcp-url-code"
                          style={{ flex: 1, padding: "6px 8px", fontSize: 12 }}
                        >
                          {tsDiag?.dns_name
                            ? `https://${tsDiag.dns_name}:${cfg.tailscale_port === 10000 ? 10000 : 8443}/mcp`
                            : "Tailscale 연결 후 자동 확인됩니다"}
                        </code>
                      </div>
                    </div>
                  </div>

                  {tsDiag && tsDiag.issues.length > 0 && (
                    <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 8 }}>
                      {tsDiag.issues.map((issue) => (
                        <div
                          key={issue.code}
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 10,
                            padding: "8px 10px",
                            borderRadius: 8,
                            border: "1px solid rgba(245, 158, 11, 0.35)",
                            background: "rgba(245, 158, 11, 0.08)",
                          }}
                        >
                          <div style={{ flex: 1 }}>
                            <div style={{ fontWeight: 600, fontSize: 13 }}>⚠️ {issue.title}</div>
                            <div className="card-desc" style={{ marginTop: 2 }}>
                              {issue.detail}
                            </div>
                          </div>
                          <button
                            className="btn sm primary"
                            disabled={tsBusy || tsInstalling}
                            onClick={() => void handleTailscaleAction(issue)}
                          >
                            {tsInstalling && issue.action_type === "install"
                              ? "설치 중…"
                              : issue.action_label}
                          </button>
                        </div>
                      ))}
                    </div>
                  )}

                  <div className="card-desc" style={{ marginTop: 8 }}>
                    공유기 포트포워딩이나 별도 도메인 구매 없이 <code>https://내PC.tail*.ts.net/mcp</code> 영구 고정 주소를 사용합니다.
                    최초 1회 Tailscale 로그인 및 Funnel 승인만 완료하면 재시작해도 주소가 바뀌지 않습니다.
                  </div>
                </div>
              )}

              {cfg.mode === "https" && (
                <div className="mcp-subbox">
                  <div className="mcp-field">
                    <span className="prop-label">고정 도메인 (예: my-pc.example.com)</span>
                    <div className="card-row">
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        value={cfg.custom_domain}
                        onChange={(e) => setCfg({ ...cfg, custom_domain: e.target.value })}
                        placeholder="도메인 입력 (https://<도메인>:<포트>/mcp)"
                      />
                      <button className="btn sm" onClick={() => void autoDetectCert()}>
                        인증서 자동탐색
                      </button>
                      <button className="btn sm" onClick={() => void addFirewallRule()}>
                        방화벽 포트 허용
                      </button>
                    </div>
                  </div>

                  <div className="mcp-field">
                    <span className="prop-label">SSL 인증서 파일 (.pem / .crt / .cer — Let&apos;s Encrypt 등 공인 인증서)</span>
                    <div className="card-row">
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        value={cfg.cert_path}
                        onChange={(e) => setCfg({ ...cfg, cert_path: e.target.value })}
                        placeholder="인증서 전체 경로"
                      />
                      <button className="btn sm" onClick={() => void pickCertFile("cert_path")}>
                        찾아보기
                      </button>
                    </div>
                  </div>

                  <div className="mcp-field">
                    <span className="prop-label">SSL 개인키 파일 (.key / .pem)</span>
                    <div className="card-row">
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        value={cfg.key_path}
                        onChange={(e) => setCfg({ ...cfg, key_path: e.target.value })}
                        placeholder="개인키 전체 경로"
                      />
                      <button className="btn sm" onClick={() => void pickCertFile("key_path")}>
                        찾아보기
                      </button>
                    </div>
                  </div>
                </div>
              )}

              <div className="card-row">
                <button className="btn primary" disabled={saving || busy} onClick={() => void saveConfig()}>
                  <IconCheckCircle size={13} /> {saving ? "저장 중…" : "설정 저장"}
                </button>
                <span className="view-subtitle">
                  {running && !externalOwner
                    ? "저장 시 실행 중인 MCP 서버에 즉시 재시작 반영됩니다"
                    : "저장 후 상단 또는 위 스위치로 MCP 서버를 켜세요"}
                </span>
              </div>
            </div>

            {/* 3. 보안 토큰 · CUA 권한 · 유지 옵션 */}
            <div className="tools-grid">
              <div className="card">
                <div className="card-head">
                  <IconShield size={15} />
                  <span>보안 인증 토큰 &amp; CUA GUI 권한</span>
                </div>

                <div className="mcp-field">
                  <span className="prop-label">Bearer API 토큰 (외부 접속 보호 · OAuth 승인 비밀번호)</span>
                  <div className="card-row">
                    <input
                      className="input"
                      style={{ flex: 1, fontFamily: '"Cascadia Code", Consolas, monospace' }}
                      type={showToken ? "text" : "password"}
                      value={cfg.auth_token}
                      onChange={(e) => setCfg({ ...cfg, auth_token: e.target.value })}
                      placeholder="비어있으면 외부 모드 시작 시 자동 생성"
                    />
                    <button
                      className="btn sm"
                      onClick={() => setShowToken((v) => !v)}
                      title={showToken ? "토큰 숨기기" : "토큰 보기"}
                    >
                      {showToken ? <IconEyeOff size={13} /> : <IconEye size={13} />}
                    </button>
                  </div>
                  <div className="card-row" style={{ marginTop: 6 }}>
                    <button className="btn sm" onClick={() => void regenToken(false)}>
                      랜덤 재발급
                    </button>
                    <button
                      className="btn sm"
                      disabled={!cfg.auth_token.trim()}
                      onClick={() => void onCopy(cfg.auth_token, "보안 토큰")}
                    >
                      <IconCopy size={13} /> 복사
                    </button>
                    <button
                      className="btn sm danger"
                      disabled={!cfg.auth_token.trim()}
                      onClick={() => void regenToken(true)}
                    >
                      토큰 제거
                    </button>
                  </div>
                </div>

                <div className="mcp-toggle-row">
                  <div>
                    <div className="mcp-toggle-title">
                      CUA GUI 제어 권한 (cua-driver.exe)
                      <span
                        className={`chip ${status?.cua_available ? "chip-harvested" : "chip-canceled"}`}
                        style={{ marginLeft: 8 }}
                      >
                        {status?.cua_available ? "감지됨" : "미설치"}
                      </span>
                    </div>
                    <div className="card-desc">
                      켜면 원격 AI가 화면·창·마우스·키보드 제어 도구까지 사용할 수 있습니다 (기본 OFF, 재시작 없이 즉시 전환).
                    </div>
                  </div>
                  <label className="mcp-switch">
                    <input
                      type="checkbox"
                      checked={cfg.cua_enabled}
                      disabled={cuaBusy || (!cfg.cua_enabled && !status?.cua_available)}
                      onChange={(e) => void toggleCua(e.target.checked)}
                    />
                    <span className="mcp-switch-slider" />
                  </label>
                </div>
              </div>

              <div className="card">
                <div className="card-head">
                  <IconRefresh size={15} />
                  <span>상시 유지 옵션</span>
                </div>

                <div className="mcp-toggle-row">
                  <div>
                    <div className="mcp-toggle-title">냥자막 실행 시 MCP 자동 시작</div>
                    <div className="card-desc">
                      직전에 MCP 서버가 켜져 있었다면, 냥자막을 다시 실행할 때 자동으로 MCP 서버를 복원합니다.
                    </div>
                  </div>
                  <label className="mcp-switch">
                    <input
                      type="checkbox"
                      checked={cfg.auto_start}
                      onChange={(e) => {
                        const next = { ...cfg, auto_start: e.target.checked };
                        setCfg(next);
                        void saveConfig(next);
                      }}
                    />
                    <span className="mcp-switch-slider" />
                  </label>
                </div>

                <div className="mcp-toggle-row">
                  <div>
                    <div className="mcp-toggle-title">창 닫기(X) 시 트레이로 숨겨 MCP 유지</div>
                    <div className="card-desc">
                      MCP 서버가 켜져 있을 때 창을 닫아도 앱이 종료되지 않고 시스템 트레이에 상주합니다.
                      완전 종료는 트레이 아이콘 우클릭 메뉴에서 할 수 있습니다.
                    </div>
                  </div>
                  <label className="mcp-switch">
                    <input
                      type="checkbox"
                      checked={cfg.close_to_tray}
                      onChange={(e) => {
                        const next = { ...cfg, close_to_tray: e.target.checked };
                        setCfg(next);
                        void saveConfig(next);
                      }}
                    />
                    <span className="mcp-switch-slider" />
                  </label>
                </div>
              </div>
            </div>
          </>
        )}

        {/* 4. 실시간 Tool Call 로그 */}
        <div className="card">
          <div className="card-head">
            <span>실시간 MCP 서버 · Tool Call 로그 ({logs.length}건)</span>
            <div className="card-row" style={{ marginLeft: "auto" }}>
              <button className="btn sm" onClick={() => void loadLogs()}>
                <IconRefresh size={13} /> 새로고침
              </button>
              <button className="btn sm danger" onClick={() => void clearLogs()} disabled={logs.length === 0}>
                <IconBroom size={13} /> 비우기
              </button>
            </div>
          </div>
          {logs.length > 0 ? (
            <pre className="skill-pre" style={{ maxHeight: 240 }}>
              {logs.slice(-60).join("\n")}
            </pre>
          ) : (
            <div className="card-desc">
              아직 기록된 MCP 로그가 없습니다. 서버를 켜고 AI 클라이언트가 도구를 호출하면 여기에 실시간으로 표시됩니다.
            </div>
          )}
        </div>
      </div>
    </>
  );
}
