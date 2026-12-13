// 3D 방 채팅 — 페르소나 백엔드(persona_send_message / persona-stream) 재사용.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { PersonaSession, PersonaMessage } from "../PersonaChatView";
import { filterSystemMemoMessages } from "../memoFilter";

export type { PersonaSession, PersonaMessage };

interface PersonaTurnResult {
  user_message: PersonaMessage;
  assistant_message: PersonaMessage;
  chat_url: string | null;
  elapsed_ms: number;
  used_mcp: boolean;
}

interface PersonaStreamPayload {
  session_id: string;
  phase: string;
  partial_text: string;
  status_label: string;
  elapsed_ms: number;
}

export async function listSessions(): Promise<PersonaSession[]> {
  return invoke<PersonaSession[]>("persona_list_sessions");
}

/** 릴리 세션 우선 선택: 이름에 릴리 포함 > 첫 세션 */
export function pickLilySession(sessions: PersonaSession[]): PersonaSession | null {
  return (
    sessions.find((s) => s.persona_name.includes("릴리")) ??
    sessions.find((s) => s.title.includes("릴리")) ??
    sessions[0] ??
    null
  );
}

export async function loadRecentMessages(sessionId: string, limit = 30): Promise<PersonaMessage[]> {
  const msgs = filterSystemMemoMessages(
    await invoke<PersonaMessage[]>("persona_list_messages", { sessionId }),
  );
  return msgs.slice(-limit);
}

/** 진행 중인 페르소나 턴 취소 (같은 세션에 새 턴을 시작하기 전에 정리용). */
export async function cancelPersonaTurn(sessionId: string): Promise<boolean> {
  if (!sessionId) return false;
  return invoke<boolean>("persona_cancel_turn", { sessionId });
}

export async function sendToPersona(
  sessionId: string,
  text: string,
  onStream: (partial: string, statusLabel: string) => void,
  ephemeral = false,
): Promise<PersonaTurnResult> {
  let unlisten: UnlistenFn | null = null;
  try {
    unlisten = await listen<PersonaStreamPayload>("persona-stream", (ev) => {
      if (ev.payload.session_id !== sessionId) return;
      onStream(ev.payload.partial_text, ev.payload.status_label);
    });
    return await invoke<PersonaTurnResult>("persona_send_message", {
      sessionId,
      text,
      requestImage: false,
      useMcp: null,
      userImagePath: null,
      shareScreen: false,
      ephemeral,
    });
  } finally {
    unlisten?.();
  }
}
