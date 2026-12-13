
import { useState } from "react";

// 페르소나 채팅 라이브 장면 박스: 현재 대화 상황을 단순화한 SVG 애니메이션.
// 답장의 [장면:장소|행동|기분] 태그를 우선 읽고, 없으면 최근 대화 키워드로 추정한다.
export interface SceneMessage { role: string; content: string; image_path?: string | null; }
interface SceneState { place: string; action: string; mood: string; kind: string; }

const KIND_PATTERNS: [string, RegExp][] = [
  // 이동 표현은 거실보다 우선: "집으로 가"는 길이, 도착했을 때만 거실이다.
  ["street", /집으로\s*(가|걷|걸)|집에\s*(가|갈)|걸어서|걷는\s*중|걷자|걸어가|걸어\s*가|도로|가로등|길을\s*걷|길\s*걷|손\s*잡고\s*(걷|걸|가)/g],
  ["park-ride", /롯데월드|놀이공원|드롭|롤러코스터|회전목마/g],
  ["food-stall", /떡볶이|오뎅|분식|포장마차|길거리|노점/g],
  ["cafe", /커피샵|커피숍|카페|커피|라테|라떼|케이크/g],
  ["park", /공원|산책|벚꽃|나무|벤치/g],
  ["sea", /바다|해변|파도/g],
  ["rain", /비|우산/g],
  ["snow", /눈|추워|춥|겨울/g],
  ["room", /거실|소파|침대|티비|TV|집에\s*(도착|왔|들어)|집\s*안|방\s*안|집에서\s*(쉬|놀|먹|자)/g],
];

// 한 메시지 안에서 가장 뒤에 나온 장소 키워드가 이긴다 (이동 언급 우선).
function inferKind(text: string): string | null {
  let best: string | null = null;
  let bestPos = -1;
  for (const [kind, re] of KIND_PATTERNS) {
    re.lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = re.exec(text)) !== null) {
      if (m.index > bestPos) { bestPos = m.index; best = kind; }
    }
  }
  return best;
}

const SCENE_DEFAULTS: Record<string, SceneState> = {
  "park-ride": { place: "놀이공원", action: "데이트 중", mood: "신남", kind: "park-ride" },
  "food-stall": { place: "분식 가게", action: "먹는 중", mood: "따뜻함", kind: "food-stall" },
  cafe: { place: "카페", action: "커피 마시는 중", mood: "여유", kind: "cafe" },
  park: { place: "공원", action: "산책 중", mood: "상쾌함", kind: "park" },
  sea: { place: "바다", action: "바람 쐬는 중", mood: "시원함", kind: "sea" },
  rain: { place: "비 오는 거리", action: "우산 쓰고 걷는 중", mood: "촉촉함", kind: "rain" },
  snow: { place: "겨울 거리", action: "걷는 중", mood: "추움", kind: "snow" },
  street: { place: "집으로 가는 길", action: "손잡고 걷는 중", mood: "설렘", kind: "street" },
  room: { place: "거실", action: "쉬는 중", mood: "편안함", kind: "room" },
};

export function parseScene(messages: SceneMessage[]): SceneState {
  // 최신 메시지부터 거슬러 올라가며, 그 메시지의 장면 태그 > 장소 키워드 순으로 판정한다.
  // 옛 태그/키워드가 최신 이동 언급을 이기지 못하게 한다.
  for (let i = messages.length - 1; i >= 0; i--) {
    const content = messages[i].content;
    const m = content.match(/\[장면:([^|\]]+)\|([^|\]]+)\|([^\]]+)\]/);
    if (m) {
      const place = m[1].trim(), action = m[2].trim(), mood = m[3].trim();
      return { place, action, mood, kind: inferKind(place + action + mood) || "room" };
    }
    const kind = inferKind(content);
    if (kind) return SCENE_DEFAULTS[kind];
  }
  return SCENE_DEFAULTS.room;
}

export function stripSceneTag(text: string): string {
  return text
    .replace(/```svg[\s\S]*?```/gi, " ")
    .replace(/<svg[\s\S]*?<\/svg>/gi, " ")
    .replace(/\s*\[장면:[^\]]*\]\s*/g, " ")
    // 스트리밍 중 아직 닫히지 않은 장면 태그(및 태그 접두사)는 말풍선에 보이지 않게 제거
    .replace(/\s*\[장면:[^\]]*$/, "")
    .replace(/\s*\[(?:장|장면)?$/, "")
    .trim();
}

// AI가 직접 그린 SVG 장면: 마지막 답장(assistant)에 svg 코드블록이나
// raw svg가 있으면 그걸 우선 재생한다. 다음 일반 턴에는 분기 장면으로 돌아간다.
export function extractAiSvg(messages: SceneMessage[]): string | null {
  const last = messages[messages.length - 1];
  if (!last || last.role !== "assistant") return null;
  const fenced = last.content.match(/```svg\s*([\s\S]*?)```/i);
  if (fenced && fenced[1].includes("<svg")) return fenced[1].trim();
  const raw = last.content.match(/<svg[\s\S]*?<\/svg>/i);
  return raw ? raw[0] : null;
}

// SVG 안 스크립트는 실행하지 않는다: 위험 요소를 제거한 뒤 img data URL로
// 렌더링하므로 스크립트/외부 리소스가 차단되고 CSS·SMIL 애니메이션만 재생된다.
export function sanitizeSvgToDataUrl(svg: string): string | null {
  if (!svg || svg.length > 200000) return null;
  try {
    const doc = new DOMParser().parseFromString(svg, "image/svg+xml");
    const rootEl = doc.documentElement;
    if (!rootEl || rootEl.tagName.toLowerCase() !== "svg") return null;
    if (doc.querySelector("parsererror")) return null;
    const banned = ["script", "foreignobject", "iframe", "object", "embed", "link", "meta", "base", "form", "input", "audio", "video"];
    for (const el of Array.from(doc.querySelectorAll("*"))) {
      if (banned.includes(el.tagName.toLowerCase())) { el.remove(); continue; }
      for (const attr of Array.from(el.attributes)) {
        const name = attr.name.toLowerCase();
        const value = attr.value.trim();
        if (name.startsWith("on")) { el.removeAttribute(attr.name); continue; }
        if ((name === "href" || name === "xlink:href") && !value.startsWith("#")) {
          el.removeAttribute(attr.name); continue;
        }
        if (name === "style" && /url\s*\(|javascript:|expression\s*\(/i.test(value)) {
          el.removeAttribute(attr.name);
        }
      }
      if (el.tagName.toLowerCase() === "style" && /@import|url\s*\(|javascript:/i.test(el.textContent || "")) {
        el.remove();
      }
    }
    if (!rootEl.getAttribute("xmlns")) rootEl.setAttribute("xmlns", "http://www.w3.org/2000/svg");
    if (!rootEl.getAttribute("viewBox")) rootEl.setAttribute("viewBox", "0 0 200 200");
    rootEl.setAttribute("width", "100%");
    rootEl.setAttribute("height", "100%");
    const clean = new XMLSerializer().serializeToString(rootEl);
    return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(clean);
  } catch {
    return null;
  }
}


function Character({ x, hair, coat, flip, girl }: { x: number; hair: string; coat: string; flip?: boolean; girl?: boolean }) {
  return (
    <g className="scene-char" transform={`translate(${x} 138) ${flip ? "scale(-1 1)" : ""}`}>
      {girl && <rect x="-15" y="-60" width="30" height="58" rx="14" fill={hair} />}
      <rect x="-11" y="-34" width="22" height="38" rx="9" fill={coat} />
      <circle cx="0" cy="-46" r="13" fill="#ffd9c2" />
      {girl ? (<>
        <path d="M-13 -45 a13 13 0 0 1 26 0 q-6 -7 -13 -7 q-7 0 -13 7 z" fill={hair} />
        <rect x="-15" y="-52" width="5" height="36" rx="2.5" fill={hair} />
        <rect x="10" y="-52" width="5" height="36" rx="2.5" fill={hair} />
      </>) : (
        <path d="M-13 -44 a13 13 0 0 1 26 0 l0 -2 q-13 -8 -26 0 z" fill={hair} />
      )}
      <circle cx="-4.5" cy="-45" r="1.7" fill="#333" />
      <circle cx="4.5" cy="-45" r="1.7" fill="#333" />
      <path d="M-4 -38 q4 3.5 8 0" stroke="#c25b4a" strokeWidth="1.8" fill="none" strokeLinecap="round" />
      <circle cx="-9" cy="-40" r="3" fill="#ffb3a0" opacity="0.8" />
      <circle cx="9" cy="-40" r="3" fill="#ffb3a0" opacity="0.8" />
      <rect x="-10" y="2" width="7" height="16" rx="3" fill="#4a4a5a" />
      <rect x="3" y="2" width="7" height="16" rx="3" fill="#4a4a5a" />
    </g>
  );
}

export function PersonaSceneBox({ messages, personaName, aiSvgSrc }: { messages: SceneMessage[]; personaName?: string; aiSvgSrc?: string }) {
  const s = parseScene(messages);
  const aiSvg = extractAiSvg(messages);
  const [failedAiSrc, setFailedAiSrc] = useState<string | null>(null);
  const rawAiSrc = (aiSvg ? sanitizeSvgToDataUrl(aiSvg) : null) || aiSvgSrc || null;
  const aiSrc = rawAiSrc && rawAiSrc !== failedAiSrc ? rawAiSrc : null;
  if (aiSrc) {
    return (
      <div className="persona-scene-box" title={`${s.place} · ${s.action} · ${s.mood}`}>
        <img src={aiSrc} onError={() => setFailedAiSrc(aiSrc)} alt={`${s.place}에서 ${s.action}`} className="persona-scene-svg" />
        <div className="persona-scene-ai-badge">✨ 직접 그린 장면</div>
        <div className="persona-scene-caption">
          <strong>{s.place}</strong>
          <span>{s.action} · {s.mood}{personaName ? ` · ${personaName}` : ""}</span>
        </div>
      </div>
    );
  }
  const sky = s.kind === "room" ? "#f7e8d8" : s.kind === "rain" ? "#b8c6d4" : s.kind === "snow" ? "#dbe9f5" : "#bfe6f7";
  return (
    <div className="persona-scene-box" title={`${s.place} · ${s.action} · ${s.mood}`}>
      <svg viewBox="0 0 200 200" className="persona-scene-svg" role="img" aria-label={`${s.place}에서 ${s.action}`}>
        <rect width="200" height="200" fill={sky} />
        {s.kind === "park-ride" && (<g>
          <circle cx="168" cy="34" r="15" fill="#ffd93d" className="scene-sun" />
          <path d="M18 138 L34 62 L50 138 Z" fill="#e8a2c0" /><path d="M140 138 L158 48 L176 138 Z" fill="#a2c8e8" />
          <rect x="30" y="52" width="8" height="14" fill="#d6503a" /><rect x="154" y="38" width="8" height="14" fill="#d6503a" />
          <g className="scene-wheel"><circle cx="100" cy="66" r="34" fill="none" stroke="#7a6fd0" strokeWidth="3" />
            {[0,60,120,180,240,300].map((a) => <circle key={a} cx={100 + 34 * Math.cos(a * Math.PI / 180)} cy={66 + 34 * Math.sin(a * Math.PI / 180)} r="5" fill="#ffb3d9" />)}
          </g><path d="M100 100 L84 138 M100 100 L116 138" stroke="#7a6fd0" strokeWidth="3" />
        </g>)}
        {s.kind === "food-stall" && (<g>
          <rect x="22" y="66" width="156" height="10" rx="4" fill="#d6503a" />
          <path d="M22 66 L100 40 L178 66 Z" fill="#f2a65a" />
          <rect x="30" y="118" width="140" height="22" rx="4" fill="#8a5a3b" />
          <ellipse cx="70" cy="116" rx="24" ry="7" fill="#e4572e" /><ellipse cx="128" cy="116" rx="24" ry="7" fill="#f2c14e" />
          {[58, 74, 118, 136].map((x, i) => <path key={x} className="scene-steam" style={{ animationDelay: `${i * 0.45}s` }} d={`M${x} 104 q-5 -10 0 -18 q5 -8 0 -16`} stroke="#ffffff" strokeWidth="3.5" fill="none" strokeLinecap="round" opacity="0.85" />)}
        </g>)}
        {s.kind === "cafe" && (<g>
          <rect x="24" y="34" width="152" height="76" rx="8" fill="#fff4e0" stroke="#c9a06a" strokeWidth="3" />
          <path d="M100 34 V110 M24 72 H176" stroke="#c9a06a" strokeWidth="3" />
          <circle cx="62" cy="52" r="9" fill="#ffd93d" className="scene-sun" />
          <rect x="52" y="124" width="96" height="8" rx="4" fill="#8a5a3b" />
          <path d="M86 112 h16 v10 h-16 z" fill="#ffffff" stroke="#999" /><path d="M94 104 q-4 -7 0 -12" className="scene-steam" stroke="#bbb" strokeWidth="3" fill="none" strokeLinecap="round" />
        </g>)}
        {(s.kind === "park" || s.kind === "snow" || s.kind === "rain") && (<g>
          <circle cx="166" cy="32" r="14" fill="#ffd93d" className="scene-sun" opacity={s.kind === "park" ? 1 : 0.35} />
          {[34, 164].map((x) => <g key={x} className="scene-tree"><rect x={x - 3} y="96" width="6" height="42" fill="#8a5a3b" /><circle cx={x} cy="80" r="24" fill={s.kind === "snow" ? "#cfe6d8" : "#7bc47f"} /><circle cx={x - 14} cy="94" r="15" fill={s.kind === "snow" ? "#e2f0e8" : "#95d19a"} /></g>)}
          {s.kind === "snow" && [30, 70, 110, 150, 185, 50, 130].map((x, i) => <circle key={x} className="scene-snow" style={{ animationDelay: `${i * 0.5}s` }} cx={x} cy="8" r="3" fill="#ffffff" />)}
          {s.kind === "rain" && [30, 65, 100, 135, 170].map((x, i) => <line key={x} className="scene-rain" style={{ animationDelay: `${i * 0.28}s` }} x1={x} y1="6" x2={x - 5} y2="22" stroke="#6fa8c9" strokeWidth="2.5" strokeLinecap="round" />)}
        </g>)}
        {s.kind === "sea" && (<g>
          <circle cx="166" cy="32" r="15" fill="#ffd93d" className="scene-sun" />
          <path className="scene-wave" d="M0 118 q25 -12 50 0 t50 0 t50 0 t50 0 V200 H0 Z" fill="#5db9dd" opacity="0.85" />
          <path className="scene-wave2" d="M0 134 q25 -10 50 0 t50 0 t50 0 t50 0 V200 H0 Z" fill="#3d9bc4" opacity="0.8" />
        </g>)}
        {s.kind === "street" && (<g>
          <circle cx="168" cy="30" r="13" fill="#ffd93d" className="scene-sun" />
          <rect x="8" y="58" width="34" height="80" fill="#c9b8d9" /><rect x="158" y="48" width="36" height="90" fill="#b8c9d9" />
          {[16,28].map((x) => [68,86,104].map((y) => <rect key={`${x}-${y}`} x={x} y={y} width="8" height="10" fill="#fff3b0" />))}
          {[166,180].map((x) => [60,80,100].map((y) => <rect key={`${x}-${y}`} x={x} y={y} width="8" height="10" fill="#fff3b0" />))}
          {[52,148].map((x) => <g key={x}><rect x={x-2} y="66" width="4" height="72" fill="#5a5a72" /><circle cx={x} cy="60" r="8" fill="#ffe58a" className="scene-sun" /></g>)}
          <path d="M58 200 L88 138 H112 L142 200 Z" fill="#8d8d99" />
          <path d="M100 142 V152 M100 160 V174 M100 184 V198" stroke="#ffffff" strokeWidth="4" strokeLinecap="round" strokeDasharray="2 3" />
        </g>)}
        {s.kind === "room" && (<g>
          <rect x="128" y="26" width="52" height="58" rx="6" fill="#cfeaf7" stroke="#b08968" strokeWidth="4" />
          <circle cx="166" cy="42" r="8" fill="#ffd93d" className="scene-sun" />
          <rect x="18" y="112" width="104" height="30" rx="12" fill="#e8a2b8" />
          <rect x="12" y="96" width="116" height="26" rx="12" fill="#f2bfd2" />
          <rect x="30" y="44" width="44" height="30" rx="4" fill="#5a5a72" /><rect x="34" y="48" width="36" height="22" fill="#9fd8ef" />
        </g>)}
        <rect y="156" width="200" height="44" fill={s.kind === "room" ? "#d9b48f" : s.kind === "street" ? "#b9b9c4" : s.kind === "snow" ? "#f4f9fc" : "#a8d8a8"} />
        <Character x={76} hair="#5a3a2a" coat="#f2a7bb" girl />
        <Character x={124} hair="#2e2e3a" coat="#7aa7d9" flip />
        <text className="scene-heart" x="96" y="76" fontSize="15" fill="#ef6f9c">♥</text>
        <rect x="0" y="172" width="200" height="28" fill="rgba(0,0,0,0.42)" />
        <text x="100" y="184" textAnchor="middle" fontSize="11.5" fontWeight="700" fill="#ffffff">{s.place}</text>
        <text x="100" y="196" textAnchor="middle" fontSize="10" fill="#ffe3ee">{s.action} · {s.mood}{personaName ? ` · ${personaName}` : ""}</text>
      </svg>
    </div>
  );
}
