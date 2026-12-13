// 3D 방 탭 — 거실 + 릴리 + 하단 채팅 + 릴리 목소리.
// 모듈 분리: room3d/room.ts(씬) · lily.ts(모델) · chat.ts(페르소나 백엔드) · voice.ts(음성)
import { useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { buildRoom, type RoomScene, type TimeOfDay } from "./room3d/room";
import { buildPark, buildCafe } from "./room3d/scenes";
import { buildLily, OUTFITS } from "./room3d/lily";
import { LilyVoice, cleanTextForSpeech } from "./room3d/voice";
import { registerVoiceOwner, unregisterVoiceOwner } from "./voiceBus";
import { cleanSessionTitle } from "./memoFilter";
import { TypingIndicator } from "./TypingIndicator";
import { stripSceneTag } from "./PersonaSceneBox";
import {
  listSessions,
  pickLilySession,
  loadRecentMessages,
  cancelPersonaTurn,
  sendToPersona,
  type PersonaSession,
  type PersonaMessage,
} from "./room3d/chat";

interface Props {
  onToast: (text: string, kind?: "info" | "success" | "error", durationMs?: number) => void;
  active: boolean;
}

const GREETINGS = [
  "왔어? 기다리고 있었어!",
  "안녕! 오늘은 뭐 하고 놀까?",
  "헤헤, 간지러워.",
  "방 구경할래? 창밖 날씨 좋다.",
];

// ---- 원룸 행동 ----
type ActionAnim = "dance"|"lie"|"sit"|"sweep"|"read"|"exercise"|"wave"|"cook"|"wash"|"brush"|"stretch"|"yoga"|"game"|"type"|"phone"|"drink"|"eat"|"water"|"open"|"fold"|"change"|"laundry"|"study"|"pet";
interface RoomAction { id: string; label: string; emoji: string; spot: [number, number]; face: number; dur: number; anim: ActionAnim; prop?: string; line: (name: string) => string; }
const ACTIONS: RoomAction[] = [
  { id:"dance", label:"춤추기", emoji:"💃", spot:[0.2,2.2], face:0, dur:8000, anim:"dance", line:()=>"음악에 맞춰 춤추는 중! 신나!" },
  { id:"sleep", label:"자기", emoji:"😴", spot:[-4.25,3.0], face:Math.PI/2, dur:10000, anim:"lie", line:()=>"졸려… 침대에서 잠깐 잘게. 쿨쿨…" },
  { id:"tv", label:"티비보기", emoji:"📺", spot:[1.6,-4.05], face:0, dur:9000, anim:"sit", line:()=>"소파에 앉아서 티비 보는 중이야." },
  { id:"clean", label:"청소하기", emoji:"🧹", spot:[-2.2,1.8], face:0.6, dur:9000, anim:"sweep", prop:"broom", line:()=>"방 청소 중! 먼지야 물러가라." },
  { id:"read", label:"독서하기", emoji:"📖", spot:[-5.6,-0.6], face:Math.PI/2, dur:9000, anim:"read", prop:"book", line:()=>"책장 앞에서 책 읽는 중이야." },
  { id:"exercise", label:"운동하기", emoji:"🏃", spot:[-1.8,2.6], face:0, dur:8000, anim:"exercise", line:()=>"제자리 뛰기! 운동 중이야." },
  { id:"greet", label:"인사하기", emoji:"👋", spot:[0.2,1.9], face:0, dur:4000, anim:"wave", line:(n)=>`안녕! 나 ${n}야. 반가워!` },
  { id:"sit", label:"앉기", emoji:"🪑", spot:[4.9,2.75], face:0, dur:7000, anim:"sit", line:()=>"식탁 의자에 앉아서 쉬는 중이야." },
  { id:"cook", label:"요리하기", emoji:"🍳", spot:[5.55,2.55], face:Math.PI/2, dur:9000, anim:"cook", prop:"pan", line:()=>"인덕션에서 요리 중! 맛있게 돼라." },
  { id:"dish", label:"설거지", emoji:"🍽️", spot:[5.55,3.85], face:Math.PI/2, dur:8000, anim:"wash", line:()=>"싱크대에서 설거지 중이야. 뽀드득!" },
  { id:"laundry", label:"빨래 개기", emoji:"👕", spot:[-4.2,3.4], face:-0.5, dur:8000, anim:"laundry", prop:"clothes", line:()=>"침대 옆에서 빨래 개는 중이야." },
  { id:"wash", label:"세수하기", emoji:"🧼", spot:[5.55,3.85], face:Math.PI/2, dur:7000, anim:"wash", prop:"towel", line:()=>"세수 중! 얼굴이 개운해져." },
  { id:"brush", label:"양치하기", emoji:"🪥", spot:[5.55,3.85], face:Math.PI/2, dur:7000, anim:"brush", prop:"brush", line:()=>"양치 중이야. 치카치카!" },
  { id:"stretch", label:"스트레칭", emoji:"🤸", spot:[-2.6,2.4], face:0, dur:8000, anim:"stretch", line:()=>"스트레칭 중! 몸이 쭉쭉 늘어나." },
  { id:"yoga", label:"요가", emoji:"🧘", spot:[-1.9,1.3], face:0, dur:9000, anim:"yoga", line:()=>"러그 위에서 요가 중이야. 마음이 차분해져." },
  { id:"game", label:"게임하기", emoji:"🎮", spot:[1.6,-4.05], face:0, dur:9000, anim:"game", prop:"pad", line:()=>"소파에서 게임 중! 이번 판은 이긴다!" },
  { id:"computer", label:"컴퓨터하기", emoji:"💻", spot:[5.45,-3.35], face:Math.PI, dur:9000, anim:"type", line:()=>"책상에서 컴퓨터 하는 중이야. 타닥타닥." },
  { id:"study", label:"공부하기", emoji:"✏️", spot:[5.45,-3.35], face:Math.PI, dur:9000, anim:"study", prop:"notebook", line:()=>"책상에서 공부 중이야. 노트에 필기 중!" },
  { id:"petdog", label:"강아지 쓰다듬기", emoji:"🐶", spot:[0,0], face:0, dur:7000, anim:"pet", line:()=>"우리 강아지 착하지~ 쓰담쓰담." },
  { id:"phone", label:"전화하기", emoji:"📱", spot:[-3.4,-1.2], face:0.4, dur:8000, anim:"phone", prop:"phone", line:()=>"여보세요? 전화 통화 중이야." },
  { id:"coffee", label:"커피 마시기", emoji:"☕", spot:[4.9,2.75], face:0, dur:7000, anim:"drink", prop:"cup", line:()=>"커피 한 잔의 여유… 향 좋다." },
  { id:"snack", label:"간식 먹기", emoji:"🍪", spot:[4.9,2.75], face:0, dur:7000, anim:"eat", prop:"plate", line:()=>"간식 먹는 중! 달콤해." },
  { id:"plant", label:"식물 물주기", emoji:"🪴", spot:[-5.5,-3.7], face:-Math.PI/2, dur:7000, anim:"water", prop:"can", line:()=>"화분에 물 주는 중이야. 쑥쑥 자라라." },
  { id:"window", label:"창문 열기", emoji:"🪟", spot:[-3.9,-3.9], face:Math.PI, dur:7000, anim:"open", line:()=>"창문 열어서 환기 중이야. 바람 좋다." },
  { id:"bedmake", label:"침대 정리", emoji:"🛏️", spot:[-4.15,3.0], face:-Math.PI/2, dur:8000, anim:"fold", line:()=>"침대 이불 정리 중이야. 반듯하게!" },
  { id:"change", label:"옷 갈아입기", emoji:"👗", spot:[-5.85,2.2], face:-Math.PI/2, dur:8000, anim:"change", prop:"clothes", line:()=>"거울 앞에서 옷 갈아입는 중이야. 보지 마!" },
];

// ---- 씬 (거실 / 공원산책 / 커피수다) ----
type SceneId = "room" | "park" | "cafe";
const PARK_ACTIONS: RoomAction[] = [
  { id:"stroll", label:"산책하기", emoji:"🚶", spot:[2.6,0.9], face:Math.PI/2, dur:9000, anim:"exercise", line:()=>"산책로 따라 걷는 중이야. 바람 좋다~" },
  { id:"benchrest", label:"벤치에서 쉬기", emoji:"🪑", spot:[-3.2,-1.5], face:0.25, dur:9000, anim:"sit", line:()=>"벤치에 앉아서 쉬는 중이야. 새소리 들려." },
  { id:"picnic", label:"피크닉", emoji:"🧺", spot:[-4.6,3.1], face:0.3, dur:9000, anim:"eat", prop:"plate", line:()=>"피크닉 매트에서 간식 먹는 중! 소풍 온 기분이야." },
  { id:"duck", label:"오리 구경", emoji:"🦆", spot:[4.6,-1.5], face:Math.PI, dur:8000, anim:"wave", line:()=>"연못 오리한테 인사하는 중이야. 꽥꽥!" },
  { id:"shade", label:"나무 그늘 독서", emoji:"📖", spot:[-0.6,-3.1], face:0, dur:9000, anim:"read", prop:"book", line:()=>"나무 그늘에서 책 읽는 중이야. 시원해." },
  { id:"butterfly", label:"나비 쫓기", emoji:"🦋", spot:[0.5,2.4], face:0, dur:8000, anim:"dance", line:()=>"나비야 거기 서! 쫓아가는 중이야." },
  { id:"parkpet", label:"강아지 쓰다듬기", emoji:"🐶", spot:[0,0], face:0, dur:7000, anim:"pet", line:()=>"산책 나온 우리 강아지 착하지~ 쓰담쓰담." },
  { id:"parkgreet", label:"인사하기", emoji:"👋", spot:[-1.2,1.2], face:0, dur:4000, anim:"wave", line:(n)=>`안녕! 나 ${n}야. 공원 산책 중이야!` },
  { id:"parkphone", label:"전화하기", emoji:"📱", spot:[3.4,2.6], face:-0.4, dur:8000, anim:"phone", prop:"phone", line:()=>"여보세요? 나 지금 공원이야!" },
  { id:"parkyoga", label:"잔디 요가", emoji:"🧘", spot:[-2.2,3.6], face:0, dur:9000, anim:"yoga", line:()=>"잔디 위에서 요가 중이야. 풀 냄새 좋다." },
];
const CAFE_ACTIONS: RoomAction[] = [
  { id:"cafechat", label:"커피 수다", emoji:"☕", spot:[0.4,2.15], face:Math.PI, dur:10000, anim:"drink", prop:"cup", line:()=>"커피 마시면서 수다 떠는 중이야. 이 집 라떼 맛있다~" },
  { id:"cake", label:"케이크 먹기", emoji:"🍰", spot:[0.4,2.15], face:Math.PI, dur:8000, anim:"eat", prop:"plate", line:()=>"케이크 먹는 중! 달콤해, 한 입 줄까?" },
  { id:"order", label:"주문하기", emoji:"🧾", spot:[-4.55,-0.5], face:-Math.PI/2, dur:7000, anim:"wave", line:()=>"카운터에서 주문하는 중이야. 뭐 마실래?" },
  { id:"menuread", label:"메뉴 고르기", emoji:"📋", spot:[-4.2,-3.55], face:Math.PI, dur:8000, anim:"read", line:()=>"메뉴판 보는 중이야. 오늘은 뭐가 좋을까?" },
  { id:"windowseat", label:"창가에서 구경", emoji:"🪟", spot:[3.9,-0.65], face:Math.PI, dur:9000, anim:"sit", line:()=>"창가 자리에 앉아서 거리 구경 중이야." },
  { id:"caferead", label:"카페에서 독서", emoji:"📖", spot:[-2.6,4.15], face:Math.PI, dur:9000, anim:"read", prop:"book", line:()=>"카페에서 책 읽는 중이야. 분위기 좋다." },
  { id:"cafephone", label:"전화하기", emoji:"📱", spot:[5.2,1.2], face:-0.6, dur:8000, anim:"phone", prop:"phone", line:()=>"여보세요? 나 카페에 있어!" },
  { id:"cafepet", label:"강아지 쓰다듬기", emoji:"🐶", spot:[0,0], face:0, dur:7000, anim:"pet", line:()=>"카페에서도 우리 강아지 착하지~ 쓰담쓰담." },
  { id:"cafegreet", label:"인사하기", emoji:"👋", spot:[1.8,1.6], face:0, dur:4000, anim:"wave", line:(n)=>`안녕! 나 ${n}야. 커피 한 잔 할래?` },
  { id:"cafephoto", label:"사진 찍기", emoji:"📸", spot:[2.6,3.4], face:0.5, dur:6000, anim:"wave", prop:"phone", line:()=>"카페 인증샷 찍는 중이야. 김치~!" },
];
function sceneActions(id: SceneId): RoomAction[] {
  return id === "park" ? PARK_ACTIONS : id === "cafe" ? CAFE_ACTIONS : ACTIONS;
}
// 이름 뒤 조사 (와/과)
function withName(name: string): string {
  const last = name.charCodeAt(name.length - 1);
  const hasJong = last >= 0xac00 && last <= 0xd7a3 && (last - 0xac00) % 28 !== 0;
  return name + (hasJong ? "과" : "와");
}

// ---- 가구 터치 상호작용 ----
// 가구를 클릭/터치하면 주인장이 관련 행동을 하러 가고, 페르소나 맥락 대화가 붙는다.
// 같은 가구를 다시 만지면 다른 관련 행동으로 번갈아 반응한다.
interface FurnitureTouch { label: string; action: RoomAction; }
function baseAction(id: string): RoomAction {
  return [...ACTIONS, ...PARK_ACTIONS, ...CAFE_ACTIONS].find((a) => a.id === id) ?? ACTIONS[0];
}
function touchVariant(id: string, patch: Partial<RoomAction>): RoomAction {
  return { ...baseAction(id), ...patch };
}
function pickFurnitureTouch(
  touchId: string,
  currentId: string,
): FurnitureTouch | null {
  const alt = (options: RoomAction[]): RoomAction => {
    const i = options.findIndex((a) => a.id === currentId);
    return i >= 0 && options.length > 1
      ? options[(i + 1) % options.length]
      : options[Math.floor(Math.random() * options.length)];
  };
  switch (touchId) {
    case "bed":
    case "nightstand":
      return {
        label: touchId === "bed" ? "침대" : "협탁",
        action: currentId === "sleep" ? baseAction("bedmake") : baseAction("sleep"),
      };
    case "sofa":
      return {
        label: "소파",
        action: alt([
          baseAction("tv"),
          touchVariant("sit", {
            spot: [1.6, -4.05],
            line: () => "소파에 푹 앉아서 쉬는 중이야. 편하다~",
          }),
        ]),
      };
    case "tv":
      return { label: "TV", action: baseAction("tv") };
    case "desk":
      return { label: "책상", action: alt([baseAction("computer"), baseAction("study")]) };
    case "kitchen":
      return { label: "주방", action: alt([baseAction("cook"), baseAction("dish")]) };
    case "bookshelf":
      return { label: "책장", action: baseAction("read") };
    case "wallshelf":
      return {
        label: "벽 선반",
        action: touchVariant("read", {
          spot: [-1.2, -3.85],
          face: Math.PI,
          line: () => "선반 책 꺼내서 읽는 중이야.",
        }),
      };
    case "wardrobe":
      return { label: "옷장", action: baseAction("change") };
    case "mirror":
      return { label: "거울", action: baseAction("change") };
    case "dining":
      return { label: "식탁", action: alt([baseAction("snack"), baseAction("coffee")]) };
    case "table":
      return {
        label: "커피 테이블",
        action: alt([
          touchVariant("coffee", {
            spot: [0.2, 1.9],
            face: Math.PI,
            line: () => "커피 테이블에서 커피 한 잔 마시는 중이야.",
          }),
          touchVariant("snack", {
            spot: [0.2, 1.9],
            face: Math.PI,
            line: () => "커피 테이블에서 간식 먹는 중! 달콤해.",
          }),
        ]),
      };
    case "window":
      return { label: "창문", action: baseAction("window") };
    case "plant":
      return { label: "화분", action: baseAction("plant") };
    case "plant2":
      return {
        label: "화분",
        action: touchVariant("plant", { spot: [5.6, -1.6], face: Math.PI / 2 }),
      };
    case "lamp":
      return {
        label: "스탠드 램프",
        action: touchVariant("read", {
          spot: [3.0, -3.65],
          face: 2.4,
          line: () => "램프 불빛 아래에서 책 읽는 중이야. 아늑해.",
        }),
      };
    case "rug":
      return { label: "러그", action: alt([baseAction("yoga"), baseAction("dance")]) };
    case "cushion":
      return {
        label: "바닥 쿠션",
        action: touchVariant("yoga", {
          spot: [-2.2, 3.0],
          line: () => "쿠션 옆에서 스트레칭하듯 몸 푸는 중이야.",
        }),
      };
    case "wall":
      return { label: "벽 장식", action: baseAction("greet") };
    case "bench":
      return { label: "벤치", action: baseAction("benchrest") };
    case "picnic":
      return { label: "피크닉 매트", action: baseAction("picnic") };
    case "pond":
      return { label: "연못", action: baseAction("duck") };
    case "tree":
      return { label: "나무", action: alt([baseAction("shade"), baseAction("parkyoga")]) };
    case "path":
      return { label: "산책로", action: alt([baseAction("stroll"), baseAction("butterfly")]) };
    case "parklamp":
      return { label: "가로등", action: baseAction("parkgreet") };
    case "cafetable":
      return { label: "카페 테이블", action: alt([baseAction("cafechat"), baseAction("cake")]) };
    case "counter":
      return { label: "카운터", action: baseAction("order") };
    case "menu":
      return { label: "메뉴판", action: baseAction("menuread") };
    case "cafewindow":
      return { label: "카페 창문", action: baseAction("windowseat") };
    case "cafeplant":
      return { label: "카페 화분", action: baseAction("caferead") };
    case "cafeframe":
      return { label: "액자", action: baseAction("cafephoto") };
    default:
      return null;
  }
}

// ---- 자율 행동 ----
// 가만히 두면 30~60초 랜덤 간격으로 행동을 골라 스스로 수행한다.
// 게임하기(오목)는 사용자 참여가 필요해 제외, 자기/티비보기 등 긴 행동은 가중치를 낮게.
const AUTO_WEIGHTS: Record<string, number> = {
  sleep: 1, tv: 1, greet: 1, change: 2, sit: 2, phone: 2,
  dance: 3, clean: 3, cook: 3, exercise: 3, yoga: 3, stretch: 3, petdog: 4, study: 3, read: 3, computer: 3,
};
function pickAutoAction(excludeId: string, sceneId: SceneId = "room"): RoomAction {
  const pool = sceneActions(sceneId).filter((a) => a.id !== "game" && a.id !== excludeId);
  const total = pool.reduce((sum, a) => sum + (AUTO_WEIGHTS[a.id] ?? 4), 0);
  let r = Math.random() * total;
  for (const a of pool) {
    r -= AUTO_WEIGHTS[a.id] ?? 4;
    if (r <= 0) return a;
  }
  return pool[pool.length - 1];
}
const nextAutoDelay = () => 8_000 + Math.random() * 10_000; // 8~18초 (행동이 자연스럽게 이어지게)

// ---- 브이로그 1일 루틴 챕터 ----
interface VlogChapter {
  id: string;
  ep: string;
  title: string;
  timeLabel: string;
  scene: SceneId;
  tod: TimeOfDay;
  steps: string[];
  intro: (name: string) => string;
}
const VLOG_CHAPTERS: VlogChapter[] = [
  {
    id: "morning",
    ep: "EP.01",
    title: "모닝 루틴",
    timeLabel: "08:30 AM",
    scene: "room",
    tod: "morning",
    steps: ["bedmake", "wash", "brush", "coffee", "change"],
    intro: (n) => `좋은 아침! ${n}의 오늘 하루 브이로그 시작할게!`,
  },
  {
    id: "park",
    ep: "EP.02",
    title: "공원 산책",
    timeLabel: "01:30 PM",
    scene: "park",
    tod: "day",
    steps: ["stroll", "parkpet", "duck", "picnic"],
    intro: () => "날씨 진짜 좋다! 강아지랑 공원 산책 나왔어~",
  },
  {
    id: "cafe",
    ep: "EP.03",
    title: "카페 브이로그",
    timeLabel: "04:45 PM",
    scene: "cafe",
    tod: "sunset",
    steps: ["order", "cafechat", "cake", "cafephoto"],
    intro: () => "노을 질 무렵 단골 카페 왔어! 라떼랑 케이크 시킬래.",
  },
  {
    id: "night",
    ep: "EP.04",
    title: "저녁 & 마무리",
    timeLabel: "09:20 PM",
    scene: "room",
    tod: "night",
    steps: ["cook", "snack", "read", "sleep"],
    intro: () => "집에 돌아왔어! 저녁 먹고 오늘 하루 마무리하자.",
  },
];

// ---- 오목 (게임하기 행동) ----
const OMOK_N = 15;
type OmokBoard = number[][]; // 0 빈칸, 1 사용자(흑), 2 주인장(백)
function emptyOmok(): OmokBoard {
  return Array.from({ length: OMOK_N }, () => Array(OMOK_N).fill(0));
}
function omokWin(b: OmokBoard, x: number, y: number, who: number): boolean {
  for (const [dx, dy] of [[1,0],[0,1],[1,1],[1,-1]] as const) {
    let cnt = 1;
    for (const s of [1,-1]) {
      let nx = x + dx*s, ny = y + dy*s;
      while (nx>=0 && nx<OMOK_N && ny>=0 && ny<OMOK_N && b[ny][nx]===who) { cnt++; nx+=dx*s; ny+=dy*s; }
    }
    if (cnt >= 5) return true;
  }
  return false;
}
function omokScore(b: OmokBoard, x: number, y: number, who: number): number {
  // 이 자리에 who가 놓았을 때의 가치: 연속 개수와 열린 끝으로 평가
  let total = 0;
  for (const [dx, dy] of [[1,0],[0,1],[1,1],[1,-1]] as const) {
    let cnt = 1, open = 0;
    for (const s of [1,-1]) {
      let nx = x + dx*s, ny = y + dy*s;
      while (nx>=0 && nx<OMOK_N && ny>=0 && ny<OMOK_N && b[ny][nx]===who) { cnt++; nx+=dx*s; ny+=dy*s; }
      if (nx>=0 && nx<OMOK_N && ny>=0 && ny<OMOK_N && b[ny][nx]===0) open++;
    }
    if (cnt >= 5) total += 100000;
    else if (cnt === 4) total += open === 2 ? 10000 : 1000;
    else if (cnt === 3) total += open === 2 ? 500 : 50;
    else if (cnt === 2) total += open === 2 ? 20 : 2;
    else total += 1;
  }
  // 중앙 선호
  total += Math.max(0, 7 - Math.abs(x-7) - Math.abs(y-7));
  return total;
}
function omokAiMove(b: OmokBoard): [number, number] | null {
  let best: [number, number] | null = null;
  let bestScore = -1;
  for (let y = 0; y < OMOK_N; y++) for (let x = 0; x < OMOK_N; x++) {
    if (b[y][x] !== 0) continue;
    // 내 공격 가치 + 상대 위협 차단 가치(살짝 낮게)
    const s = omokScore(b, x, y, 2) * 1.0 + omokScore(b, x, y, 1) * 0.9;
    if (s > bestScore) { bestScore = s; best = [x, y]; }
  }
  return best;
}

export function Room3DView({ onToast, active }: Props) {
  const mountRef = useRef<HTMLDivElement>(null);
  const bubbleRef = useRef<HTMLDivElement>(null);
  const activeRef = useRef(active);
  activeRef.current = active;

  const [sessions, setSessions] = useState<PersonaSession[]>([]);
  const [sessionId, setSessionId] = useState<string>("");
  const [input, setInput] = useState("");
  const [sending, setSending] = useState(false);
  const [bubble, setBubble] = useState<string>("안녕! 나는 릴리야. 말 걸어줘.");
  const [status, setStatus] = useState<string>("");
  // 꾹 눌린 상태로 고정되는 토글 (페르소나 채팅의 릴리 목소리 고정과 같은 모양/동작)
  const [voiceOn, setVoiceOn] = useState<boolean>(() => {
    try { return window.localStorage.getItem("nyangsub_room_voice") !== "off"; } catch { return true; }
  });
  const [voiceSubtitle, setVoiceSubtitle] = useState<{ text: string; shown: number } | null>(null);
  const [voiceState, setVoiceState] = useState<"idle" | "loading" | "playing" | "error">("idle");
  const [history, setHistory] = useState<PersonaMessage[]>([]);
  const [showHistory, setShowHistory] = useState(false);
  const [showActions, setShowActions] = useState(false);
  const [sceneId, setSceneId] = useState<SceneId>("room");
  const [showScenes, setShowScenes] = useState(false);
  const sceneRef = useRef<SceneId>("room");
  const [currentAction, setCurrentAction] = useState<string>("");
  const [vlogMode, setVlogMode] = useState(true);
  const [vlogChapterIdx, setVlogChapterIdx] = useState(0);
  const [vlogStepIdx, setVlogStepIdx] = useState(0);
  const [vlogCam, setVlogCam] = useState(true);
  const [cinematic, setCinematic] = useState(false);
  const [timeOfDay, setTimeOfDay] = useState<TimeOfDay>("morning");
  const vlogModeRef = useRef(true);
  vlogModeRef.current = vlogMode;
  const vlogChapterRef = useRef(0);
  vlogChapterRef.current = vlogChapterIdx;
  const vlogStepRef = useRef(0);
  vlogStepRef.current = vlogStepIdx;
  const vlogCamRef = useRef(true);
  vlogCamRef.current = vlogCam;
  const timeOfDayRef = useRef<TimeOfDay>("morning");
  timeOfDayRef.current = timeOfDay;
  const applyTimeOfDayRef = useRef<((tod: TimeOfDay) => void) | null>(null);
  const [omokOpen, setOmokOpen] = useState(false);
  const [omok, setOmok] = useState<OmokBoard>(emptyOmok);
  const [omokWinner, setOmokWinner] = useState<number>(0); // 0 진행중, 1 사용자, 2 주인장, 3 무승부
  const [omokLast, setOmokLast] = useState<[number, number] | null>(null);
  const historyRef = useRef<HTMLDivElement>(null);
  const actionRef = useRef<{ action: RoomAction; phase: "go" | "act"; until: number; waypoints: [number, number][]; auto?: boolean; swapped?: boolean } | null>(null);
  const nextAutoAtRef = useRef(0); // 다음 자율 행동 예정 시각
  const lastAutoIdRef = useRef(""); // 직전 자율 행동 (연속 반복 방지)
  const omokOpenRef = useRef(false);
  omokOpenRef.current = omokOpen;
  const outfitIdxRef = useRef(0); // 현재 옷 (0=교복)
  const dogBubbleRef = useRef<HTMLDivElement>(null);
  const [dogBubble, setDogBubble] = useState("");
  const dogBubbleUntilRef = useRef(0);
  const dogPosRef = useRef({ x: 2.2, z: 1.6 }); // 강아지 위치 (쓰다듬기 목표)
  const dogCallRef = useRef(0); // 채팅에서 강아지를 부른 시각 (반응 트리거)
  const actionLineRef = useRef<string>(""); // 페르소나 응답을 받은 행동 id (고정 대사 덮어쓰기 방지)
  // [fix] 행동 맥락 대사 요청은 월드/채팅을 막지 않는다: 전용 busy + 무효화 토큰을 쓴다.
  const actionLineBusyRef = useRef(false);
  const actionLineActionRef = useRef<string>(""); // 대사 요청 중인 행동 id
  const actionLineTokenRef = useRef(0); // 씬/세션 전환·채팅 시작 시 이전 응답 무효화
  const chatTokenRef = useRef(0); // 세션 전환 시 이전 채팅 응답 무효화
  // 오목: AI 응수 setTimeout 경합(다시/닫기/연타) 방지
  const omokLockRef = useRef(false);
  const omokSeqRef = useRef(0);
  const omokTimerRef = useRef<number | null>(null);

  // 기록 패널: 열 때 맨 아래(마지막 몇 개)로 애니메이션 없이 즉시 이동
  useEffect(() => {
    if (showHistory && historyRef.current) {
      historyRef.current.scrollTop = historyRef.current.scrollHeight;
    }
  }, [showHistory, history]);

  function applyTimeOfDay(tod: TimeOfDay) {
    timeOfDayRef.current = tod;
    setTimeOfDay(tod);
    applyTimeOfDayRef.current?.(tod);
  }

  function startAction(a: RoomAction, auto = false, touchLabel?: string) {
    setShowActions(false);
    setCurrentAction(a.id);
    actionRef.current = { action: a, phase: "go", until: 0, waypoints: [], auto };
    actionLineRef.current = "";
    actionLineTokenRef.current++; // 이전 행동의 늦은 대사 응답 무효화
    // 사용자 요청이 우선: 자율 행동 타이머를 뒤로 미룬다
    nextAutoAtRef.current = performance.now() + nextAutoDelay();
    setBubble(
      touchLabel
        ? `${a.emoji} ${touchLabel} 좋다! ${a.label} 하러 갈게!`
        : auto
          ? `${a.emoji} ${a.label} 해야겠다.`
          : `${a.emoji} ${a.label} 하러 갈게!`,
    );
    if (a.id === "game") { resetOmok(); setOmokOpen(true); }
    else { setOmokOpen(false); resetOmok(); }
    // 자율 행동은 페르소나 호출 없이 도착 시 고정 대사만 쓴다
    if (!auto) void requestActionLine(a, touchLabel);
  }

  // 행동 시작 시 1회만 페르소나에게 맥락을 보내 관련 대사를 받아온다.
  // [fix] 이 요청이 월드 이동·채팅 입력을 막지 않도록 sendingRef 대신 전용 busy/token 을 쓴다.
  // DB에 시스템 메모를 남기지 않도록 ephemeral=true 로 호출한다.
  async function requestActionLine(a: RoomAction, touchLabel?: string) {
    const session = sessionRef.current;
    if (!session || sendingRef.current) return;
    const token = ++actionLineTokenRef.current;
    if (actionLineBusyRef.current) {
      await cancelPersonaTurn(session.id).catch(() => false);
      const until = performance.now() + 1500;
      while (actionLineBusyRef.current && performance.now() < until) {
        await new Promise((r) => setTimeout(r, 50));
      }
      if (actionLineTokenRef.current !== token || sessionRef.current?.id !== session.id) return;
    }
    actionLineBusyRef.current = true;
    actionLineActionRef.current = a.id;
    try {
      const ch = VLOG_CHAPTERS[vlogChapterRef.current];
      const vlogCtx = vlogModeRef.current
        ? ` 지금 '${ch.ep} ${ch.title}(${ch.timeLabel})' 브이로그 촬영 중이라 카메라(시청자)에게 말하듯 생동감 있게 `
        : " ";
      const memo = touchLabel
        ? `[시스템 메모·대화 아님: 사용자가 3D 방에서 '${touchLabel}'을(를) 터치했어요. ` +
          `이 메모는 사용자가 한 말이 아니에요.${vlogCtx}지금 '${a.label}' 행동을 하러 가면서 ` +
          `${touchLabel}와 관련된 자연스러운 한마디를 해주세요. 짧게 1~2줄로요.]`
        : `[시스템 메모·대화 아님: 사용자가 3D 방에서 '${a.label}' 행동을 요청했어요. ` +
          `이 메모는 사용자가 한 말이 아니에요.${vlogCtx}지금 그 행동을 하면서 자연스럽게 한마디 해주세요. 짧게 1~2줄로요.]`;
      const res = await sendToPersona(session.id, memo, () => {}, true);
      if (actionLineTokenRef.current !== token) return; // 씬/세션 전환·채팅 시작으로 무효화
      if (sessionRef.current?.id !== session.id) return; // 세션 바뀜
      const reply = stripSceneTag(res.assistant_message.content);
      if (!reply) return;
      actionLineRef.current = a.id;
      lastReplyRef.current = reply;
      setLastReply(reply);
      const willSpeak = voiceOnRef.current && activeRef.current;
      setBubbleForVoice(reply, willSpeak);
      talkUntilRef.current = performance.now() + 6000;
      if (willSpeak) {
        void voiceRef.current?.speak(reply, session.persona_name);
      }
    } catch {
      // 폴백: 도착 시 고정 대사가 표시된다
    } finally {
      if (actionLineTokenRef.current === token) {
        actionLineBusyRef.current = false;
        if (actionLineActionRef.current === a.id) actionLineActionRef.current = "";
      }
    }
  }

  function jumpVlogChapter(idx: number) {
    const ch = VLOG_CHAPTERS[idx % VLOG_CHAPTERS.length];
    const safeIdx = idx % VLOG_CHAPTERS.length;
    vlogChapterRef.current = safeIdx;
    vlogStepRef.current = 0;
    setVlogChapterIdx(safeIdx);
    setVlogStepIdx(0);
    setVlogMode(true);
    vlogModeRef.current = true;
    applyTimeOfDay(ch.tod);
    switchScene(ch.scene, ch.intro(sessionRef.current?.persona_name || "릴리"), ch.tod);
  }

  function advanceVlogStep() {
    const chIdx = vlogChapterRef.current;
    const ch = VLOG_CHAPTERS[chIdx] ?? VLOG_CHAPTERS[0];
    const sIdx = vlogStepRef.current;
    if (sIdx >= ch.steps.length) {
      jumpVlogChapter((chIdx + 1) % VLOG_CHAPTERS.length);
      return;
    }
    const actionId = ch.steps[sIdx];
    vlogStepRef.current = sIdx + 1;
    setVlogStepIdx(sIdx + 1);
    const a = sceneActions(ch.scene).find((x) => x.id === actionId) ?? baseAction(actionId);
    lastAutoIdRef.current = a.id;
    startAction(a, true);
  }

  function switchScene(id: SceneId, customGreeting?: string, overrideTod?: TimeOfDay) {
    setShowScenes(false);
    const tod: TimeOfDay = overrideTod ?? (id === "cafe" ? "sunset" : "day");
    applyTimeOfDay(tod);
    const changed = id !== sceneRef.current;
    sceneRef.current = id;
    setSceneId(id);
    if (!changed && !customGreeting) return;
    // [fix] 씬 컷: 이전 씬의 행동 대사 요청·음성·오목 상태를 즉시 정리한다.
    actionLineTokenRef.current++;
    if (actionLineBusyRef.current && sessionRef.current) {
      void cancelPersonaTurn(sessionRef.current.id).catch(() => false);
      actionLineBusyRef.current = false;
    }
    voiceRef.current?.stop();
    resetOmok();
    stopAction();
    setOmokOpen(false);
    const name = sessionRef.current?.persona_name || "릴리";
    const greeting =
      customGreeting ??
      (id === "park"
        ? `🌳 ${withName(name)} 공원 산책 왔어! 강아지도 같이 왔지~`
        : id === "cafe"
          ? `☕ ${withName(name)} 커피수다 하러 왔어! 뭐 마실래?`
          : `🏠 집에 돌아왔어! ${name}의 거실이야.`);
    setBubbleForVoice(greeting, voiceOnRef.current);
    // 씬 전환 인사도 목소리로 읽어준다 (이전에는 말풍선만 떠서 다른 씬에서 무음이었음)
    if (voiceOnRef.current) {
      void voiceRef.current?.speak(greeting, name);
    }
    talkUntilRef.current = performance.now() + 4000;
    nextAutoAtRef.current = performance.now() + 2500; // 씬에 맞는 행동 바로 시작
  }
  function stopAction() {
    actionRef.current = null;
    setCurrentAction("");
    nextAutoAtRef.current = performance.now() + nextAutoDelay();
  }

  // 자율 / 브이로그 스케줄러: 탭이 활성이고, 행동/채팅/음성/오목이 없을 때만 시작
  useEffect(() => {
    if (!active) return;
    nextAutoAtRef.current = performance.now() + 3500;
    const timer = window.setInterval(() => {
      const now = performance.now();
      if (now < nextAutoAtRef.current) return;
      if (actionRef.current || sendingRef.current || omokOpenRef.current
        || voiceStateRef.current === "playing" || voiceStateRef.current === "loading" || now < talkUntilRef.current) {
        nextAutoAtRef.current = now + 4_000; // 바쁘면 4초 뒤 재확인
        return;
      }
      if (vlogModeRef.current) {
        advanceVlogStep();
      } else {
        const a = pickAutoAction(lastAutoIdRef.current, sceneRef.current);
        lastAutoIdRef.current = a.id;
        startAction(a, true);
      }
    }, 1000);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active]);


  // 오목 판 초기화: 대기 중인 AI 응수 타이머·연타 잠금·세대 토큰을 모두 정리한다.
  function resetOmok() {
    omokSeqRef.current++;
    if (omokTimerRef.current !== null) {
      window.clearTimeout(omokTimerRef.current);
      omokTimerRef.current = null;
    }
    omokLockRef.current = false;
    setOmok(emptyOmok());
    setOmokWinner(0);
    setOmokLast(null);
  }

  function omokPlay(x: number, y: number) {
    // 연타로 같은 판을 두 번 읽는 경합 방지: 첫 클릭에서 동기적으로 잠근다.
    if (omokLockRef.current || omokWinner !== 0 || omok[y][x] !== 0) return;
    omokLockRef.current = true;
    const b = omok.map((row) => [...row]);
    b[y][x] = 1;
    setOmokLast([x, y]);
    if (omokWin(b, x, y, 1)) {
      setOmok(b); setOmokWinner(1);
      setBubble("아앗, 졌다! 오목 잘 두네?! 한 판 더 해!");
      return; // 판 종료: 잠금은 resetOmok 에서 풀린다
    }
    setOmok(b);
    const seq = ++omokSeqRef.current;
    omokTimerRef.current = window.setTimeout(() => {
      omokTimerRef.current = null;
      if (omokSeqRef.current !== seq) return; // 다시/닫기/씬 전환으로 판이 바뀌었으면 무시
      const mv = omokAiMove(b);
      if (!mv) {
        omokLockRef.current = false;
        setOmokWinner(3);
        setBubble("무승부야! 비겼네.");
        return;
      }
      const b2 = b.map((row) => [...row]);
      b2[mv[1]][mv[0]] = 2;
      setOmok(b2);
      setOmokLast(mv);
      omokLockRef.current = false;
      if (omokWin(b2, mv[0], mv[1], 2)) {
        setOmokWinner(2);
        setBubble("헤헤, 내가 이겼다! 오목 한 판 더 할래?");
      }
    }, 450);
  }

  const personaName =
    sessions.find((x) => x.id === sessionId)?.persona_name || "릴리";

  const voiceRef = useRef<LilyVoice | null>(null);
  const talkUntilRef = useRef(0); // 말풍선/돌아보기 유지 시각
  const waveUntilRef = useRef(0);
  const sendingRef = useRef(false);
  const lastReplyRef = useRef<string>("");
  const [lastReply, setLastReply] = useState<string>("");
  const sessionRef = useRef<PersonaSession | null>(null);
  const voiceOnRef = useRef(voiceOn);
  voiceOnRef.current = voiceOn;
  const voiceStateRef = useRef(voiceState);
  voiceStateRef.current = voiceState;

  if (!voiceRef.current) {
    voiceRef.current = new LilyVoice();
    voiceRef.current.onStateChange = (state, message) => {
      setVoiceState(state);
      if (state === "playing") talkUntilRef.current = performance.now() + 60_000;
      if (state === "idle") talkUntilRef.current = performance.now() + 2500;
      if (state === "error" && message) onToast(message, "error", 5000);
    };
    voiceRef.current.onSubtitle = (text, shown) => {
      if (shown === null || !text) setVoiceSubtitle(null);
      else setVoiceSubtitle({ text, shown });
    };
  }

  // [fix] 화면 간 음성 중재 버스에 등록: 페르소나 채팅이 말을 시작하면 이 방 음성은 멈춘다.
  useEffect(() => {
    registerVoiceOwner("room3d", () => voiceRef.current?.stop());
    return () => unregisterVoiceOwner("room3d");
  }, []);

  // [fix] 3D 방 탭을 떠나면 릴리 목소리·대기 큐도 멈춘다 (숨은 탭에서 계속 말소리 나는 문제).
  useEffect(() => {
    if (!active) voiceRef.current?.stop();
  }, [active]);

  // 세션 로드: 최초 마운트 및 3D 방 탭 재진입 시 페르소나 탭의 추가·삭제·수정 내역 동기화
  useEffect(() => {
    if (!active && sessions.length > 0) return;
    let cancelled = false;
    void (async () => {
      try {
        const list = await listSessions();
        if (cancelled) return;
        setSessions(list);
        const curId = sessionRef.current?.id;
        const prevName = sessionRef.current?.persona_name;
        const current = curId ? list.find((s) => s.id === curId) ?? null : null;
        const picked = current ?? pickLilySession(list);
        if (picked) {
          const switched = picked.id !== curId;
          setSessionId(picked.id);
          sessionRef.current = picked;
          if (switched || picked.persona_name !== prevName) {
            setBubble(`안녕! 나는 ${picked.persona_name}야. 말 걸어줘.`);
          }
          if (switched) {
            lastReplyRef.current = "";
            setLastReply("");
          }
          const msgs = await loadRecentMessages(picked.id);
          if (!cancelled) setHistory(msgs);
        } else {
          setSessionId("");
          sessionRef.current = null;
          setBubble("안녕! 나는 릴리야. 말 걸어줘.");
          lastReplyRef.current = "";
          setLastReply("");
          setHistory([]);
        }
      } catch (e) {
        if (!cancelled) {
          onToast(`페르소나 세션을 불러오지 못했어요: ${String(e)}`, "error", 5000);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active]);

  async function changeSession(id: string) {
    // [fix] 이전 세션의 진행 중 응답이 새 세션 화면에 섞이지 않게 무효화하고 취소한다.
    chatTokenRef.current++;
    actionLineTokenRef.current++;
    const prevSid = sessionRef.current?.id;
    if (prevSid && (actionLineBusyRef.current || sendingRef.current)) {
      void cancelPersonaTurn(prevSid).catch(() => false);
    }
    actionLineBusyRef.current = false;
    sendingRef.current = false;
    setSending(false);
    setStatus("");
    voiceRef.current?.stop();
    lastReplyRef.current = "";
    setLastReply("");
    setSessionId(id);
    const s = sessions.find((x) => x.id === id) ?? null;
    sessionRef.current = s;
    if (s) {
      setBubble(`안녕! 나는 ${s.persona_name}야. 말 걸어줘.`);
      try {
        const msgs = await loadRecentMessages(s.id);
        // 기록을 읽는 사이 다른 세션으로 또 바뀌었으면 낡은 기록을 덮어쓰지 않는다.
        if (sessionRef.current?.id === s.id) setHistory(msgs);
      } catch (e) {
        if (sessionRef.current?.id === s.id) setHistory([]);
        onToast(`대화 기록을 불러오지 못했어요: ${String(e)}`, "error", 4000);
      }
    } else {
      setBubble("안녕! 나는 릴리야. 말 걸어줘.");
      setHistory([]);
    }
  }

  // ---- three.js 씬 ----
  useEffect(() => {
    const mount = mountRef.current;
    if (!mount) return;
    const scenes: Record<SceneId, RoomScene> = {
      room: buildRoom(),
      park: buildPark(),
      cafe: buildCafe(),
    };
    let activeSceneId: SceneId = sceneRef.current;
    let room = scenes[activeSceneId];
    const cast = new THREE.Group(); // 릴리+강아지+소품: 씬 전환 시 통째로 이동
    room.scene.add(cast);
    const lily = buildLily();
    lily.group.rotation.order = "YXZ";
    // 커피 테이블(x: -0.35..1.15, z: 0.3..1.1) 바깥 빈 바닥에 초기 스폰
    lily.group.position.set(-1.6, 0, 0.8);
    cast.add(lily.group);

    // ---- 강아지 펫 (입양 완료) ----
    const dog = new THREE.Group();
    const dogMat = (c: number) => new THREE.MeshLambertMaterial({ color: c, emissive: new THREE.Color(c).multiplyScalar(0.35) });
    const dBall = (r: number, c: number, x = 0, y = 0, z = 0) => {
      const m = new THREE.Mesh(new THREE.SphereGeometry(r, 22, 16), dogMat(c));
      m.position.set(x, y, z); m.castShadow = true; return m;
    };
    const dogBody = dBall(0.3, 0xf2e3c9, 0, 0.42, 0); dogBody.scale.set(0.85, 0.78, 1.25); dog.add(dogBody);
    const dogPatch = dBall(0.2, 0xc98a4b, 0.1, 0.52, -0.12); dogPatch.scale.set(0.8, 0.6, 1); dog.add(dogPatch);
    const dogHead = new THREE.Group(); dogHead.position.set(0, 0.62, 0.38); dog.add(dogHead);
    dogHead.add(dBall(0.24, 0xf7ecd7));
    const muzzle = dBall(0.13, 0xffffff, 0, -0.07, 0.18); muzzle.scale.set(0.9, 0.7, 1); dogHead.add(muzzle);
    dogHead.add(dBall(0.045, 0x333333, 0, -0.03, 0.3)); // 코
    dogHead.add(dBall(0.04, 0x22262e, -0.1, 0.07, 0.2)); // 눈
    dogHead.add(dBall(0.04, 0x22262e, 0.1, 0.07, 0.2));
    const earL = dBall(0.11, 0xc98a4b, -0.2, 0.08, -0.02); earL.scale.set(0.55, 1.15, 0.8); earL.rotation.z = 0.35; dogHead.add(earL);
    const earR = dBall(0.11, 0xc98a4b, 0.2, 0.08, -0.02); earR.scale.set(0.55, 1.15, 0.8); earR.rotation.z = -0.35; dogHead.add(earR);
    const tongue = dBall(0.05, 0xf2798f, 0, -0.16, 0.24); tongue.scale.set(0.8, 0.45, 1.2); dogHead.add(tongue);
    const collar = new THREE.Mesh(new THREE.TorusGeometry(0.2, 0.035, 10, 24), dogMat(0xe5484d));
    collar.position.set(0, 0.52, 0.3); collar.rotation.x = Math.PI / 2.4; dog.add(collar);
    const dogTail = new THREE.Group(); dogTail.position.set(0, 0.55, -0.36); dog.add(dogTail);
    const tailMesh = new THREE.Mesh(new THREE.CapsuleGeometry(0.05, 0.22, 6, 10), dogMat(0xf2e3c9));
    tailMesh.position.set(0, 0.14, -0.06); tailMesh.rotation.x = -0.7; tailMesh.castShadow = true; dogTail.add(tailMesh);
    const dogLegs: THREE.Group[] = [];
    for (const [lx, lz] of [[-0.15, 0.22], [0.15, 0.22], [-0.15, -0.24], [0.15, -0.24]] as const) {
      const leg = new THREE.Group(); leg.position.set(lx, 0.3, lz);
      const lm = new THREE.Mesh(new THREE.CylinderGeometry(0.055, 0.05, 0.3, 10), dogMat(0xf2e3c9));
      lm.position.y = -0.15; lm.castShadow = true; leg.add(lm);
      const paw = dBall(0.065, 0xffffff, 0, -0.29, 0.03); paw.scale.set(1, 0.55, 1.3); leg.add(paw);
      dog.add(leg); dogLegs.push(leg);
    }
    dog.position.set(2.2, 0, 1.6);
    cast.add(dog);
    // 장난감 공 (물고 오기용) + 물그릇 (물 마시기용)
    const toyBall = new THREE.Mesh(new THREE.SphereGeometry(0.13, 18, 14), dogMat(0xe5484d));
    toyBall.position.set(3.4, 0.13, 0.4); toyBall.castShadow = true; cast.add(toyBall);
    const toyStripe = new THREE.Mesh(new THREE.TorusGeometry(0.13, 0.03, 8, 20), dogMat(0xffffff));
    toyBall.add(toyStripe);
    const waterBowl = new THREE.Group(); waterBowl.position.set(5.7, 0, 1.1); cast.add(waterBowl);
    const bowlMesh = new THREE.Mesh(new THREE.CylinderGeometry(0.26, 0.18, 0.14, 20), dogMat(0x4a90d9));
    bowlMesh.position.y = 0.07; bowlMesh.castShadow = true; waterBowl.add(bowlMesh);
    const waterMesh = new THREE.Mesh(new THREE.CircleGeometry(0.21, 20), dogMat(0x9fd4ff));
    waterMesh.rotation.x = -Math.PI / 2; waterMesh.position.y = 0.13; waterBowl.add(waterMesh);
    // 강아지 행동 상태머신: wander/follow/sit/lie/toyGo/toyBring/drinkGo/drink/yawn/scratch/called
    let dogMode = "wander";
    let dogModeUntil = performance.now() + 4000;
    let dogCarrying = false;
    let dogExcitedUntil = 0;
    let dogLastCallAt = 0;
    let dogReactBarkAt = 0;
    let dogDest = new THREE.Vector2(2.2, 1.6);
    let dogFacing = 0;
    let dogWalkPhase = 0;
    const bark = (text: string, ms = 1600) => {
      setDogBubble(text);
      dogBubbleUntilRef.current = performance.now() + ms;
    };
    // 행동 소품 (프리미티브, 평소엔 숨김)
    const propMat = (c: number) => new THREE.MeshLambertMaterial({ color: c });
    const pBox = (w: number, h: number, d: number, c: number, x = 0, y = 0, z = 0) => {
      const m = new THREE.Mesh(new THREE.BoxGeometry(w, h, d), propMat(c));
      m.position.set(x, y, z); m.castShadow = true; return m;
    };
    const props: Record<string, THREE.Group> = {};
    const mkProp = (name: string, parts: THREE.Object3D[], x: number, y: number, z: number) => {
      const g = new THREE.Group(); g.position.set(x, y, z);
      parts.forEach((o) => g.add(o)); g.visible = false;
      lily.group.add(g); props[name] = g;
    };
    mkProp("broom", [pBox(0.05, 1.3, 0.05, 0x9a6a3a, 0, -0.4, 0), pBox(0.34, 0.22, 0.08, 0xe0c060, 0, -1.05, 0)], 0.35, 1.25, 0.45);
    mkProp("book", [pBox(0.42, 0.3, 0.05, 0x3a6ea5), pBox(0.38, 0.26, 0.055, 0xffffff, 0, 0, 0.005)], 0, 1.35, 0.42);
    mkProp("pan", [pBox(0.44, 0.06, 0.44, 0x2c313a), pBox(0.3, 0.04, 0.07, 0x555555, 0.35, 0, 0)], 0.25, 1.05, 0.5);
    mkProp("towel", [pBox(0.4, 0.3, 0.06, 0xaad4f5)], 0, 1.95, 0.34);
    mkProp("brush", [pBox(0.05, 0.05, 0.3, 0x43b5b0)], 0.22, 1.92, 0.4);
    mkProp("pad", [pBox(0.42, 0.14, 0.08, 0x22262e)], 0, 1.15, 0.45);
    mkProp("phone", [pBox(0.14, 0.26, 0.04, 0x22262e)], 0.34, 2.05, 0.18);
    mkProp("cup", [pBox(0.16, 0.18, 0.16, 0xffffff)], 0.3, 1.45, 0.42);
    mkProp("plate", [pBox(0.4, 0.04, 0.4, 0xffffff), pBox(0.16, 0.08, 0.16, 0xc98a4b, 0, 0.06, 0)], 0, 1.15, 0.48);
    mkProp("can", [pBox(0.3, 0.3, 0.24, 0x5aa469), pBox(0.3, 0.06, 0.06, 0x5aa469, 0.22, 0.08, 0)], 0.35, 1.1, 0.45);
    mkProp("notebook", [pBox(0.46, 0.03, 0.34, 0xffffff), pBox(0.4, 0.035, 0.03, 0x9fd4f2, 0, 0.005, -0.08), pBox(0.05, 0.05, 0.3, 0xf2b544, 0.3, 0.05, 0)], 0, 1.02, 0.48);
    mkProp("clothes", [pBox(0.44, 0.12, 0.34, 0xf2a7c3), pBox(0.4, 0.1, 0.3, 0xa7c7f2, 0, 0.11, 0)], 0, 1.2, 0.48);
    let shownProp = "";
    function showProp(name: string) {
      if (shownProp === name) return;
      Object.entries(props).forEach(([k, g]) => { g.visible = k === name; });
      shownProp = name;
    }
    // 행동 포즈: lily.animate 뒤에 덮어씀
    function poseAction(anim: ActionAnim, t: number) {
      const g = lily.group;
      const s1 = Math.sin(t * 6), s2 = Math.sin(t * 3), s3 = Math.sin(t * 9);
      switch (anim) {
        case "dance":
          g.position.y = Math.abs(Math.sin(t * 7)) * 0.14; g.rotation.y = facing + Math.sin(t * 3.5) * 0.9;
          lily.armL.rotation.z = 2.4 + s1 * 0.5; lily.armR.rotation.z = -2.4 - s1 * 0.5;
          lily.legL.rotation.x = s1 * 0.5; lily.legR.rotation.x = -s1 * 0.5; break;
        case "lie":
          g.rotation.x = -Math.PI / 2; g.position.y = 0.72;
          lily.armL.rotation.x = -0.3; lily.armR.rotation.x = -0.3;
          lily.legL.rotation.x = 0; lily.legR.rotation.x = 0;
          lily.head.rotation.z = Math.sin(t * 1.2) * 0.05; break;
        case "sit": case "game": case "drink": case "eat":
          g.position.y = -0.06; lily.legL.rotation.x = -1.45; lily.legR.rotation.x = -1.45;
          if (anim === "game") { lily.armL.rotation.x = -0.9 + s3 * 0.08; lily.armR.rotation.x = -0.9 - s3 * 0.08; }
          if (anim === "drink") { lily.armR.rotation.x = -2.2 + Math.max(0, s2) * 0.7; lily.head.rotation.x = -0.15; }
          if (anim === "eat") { lily.armR.rotation.x = -2.0 + Math.max(0, Math.sin(t * 4)) * 0.8; }
          break;
        case "sweep":
          g.rotation.z = s2 * 0.08; lily.armL.rotation.x = -0.8 + s2 * 0.35; lily.armR.rotation.x = -0.8 + s2 * 0.35;
          if (props.broom) props.broom.rotation.x = s2 * 0.3; break;
        case "read":
          lily.armL.rotation.x = -0.85; lily.armR.rotation.x = -0.85; lily.head.rotation.x = 0.28; break;
        case "exercise":
          g.position.y = Math.abs(Math.sin(t * 8)) * 0.16;
          lily.armL.rotation.z = 0.6 + Math.abs(s1) * 1.8; lily.armR.rotation.z = -0.6 - Math.abs(s1) * 1.8;
          lily.legL.rotation.x = s1 * 0.4; lily.legR.rotation.x = -s1 * 0.4; break;
        case "wave": break; // waving 플래그로 처리
        case "cook": case "wash": case "fold": case "laundry": case "open":
          lily.armL.rotation.x = -0.9 + s1 * 0.25; lily.armR.rotation.x = -0.9 - s1 * 0.25;
          if (anim === "open") { lily.armL.rotation.z = 1.2 + s2 * 0.4; lily.armR.rotation.z = -1.2 - s2 * 0.4; }
          if (anim === "fold" || anim === "laundry") lily.head.rotation.x = 0.3;
          break;
        case "brush":
          lily.armR.rotation.x = -2.3; lily.armR.rotation.z = -0.4 + s3 * 0.15; lily.head.rotation.z = s3 * 0.04; break;
        case "stretch":
          lily.armL.rotation.z = 2.9; lily.armR.rotation.z = -2.9; g.rotation.z = s2 * 0.16;
          g.position.y = 0.05 + Math.abs(s2) * 0.04; break;
        case "yoga":
          g.position.y = -0.42; lily.legL.rotation.x = -1.5; lily.legL.rotation.z = 0.7;
          lily.legR.rotation.x = -1.5; lily.legR.rotation.z = -0.7;
          lily.armL.rotation.z = 2.6 + Math.sin(t * 1.5) * 0.15; lily.armR.rotation.z = -2.6 - Math.sin(t * 1.5) * 0.15;
          lily.head.rotation.x = -0.08; break;
        case "type":
          g.position.y = -0.06; lily.legL.rotation.x = -1.45; lily.legR.rotation.x = -1.45;
          lily.armL.rotation.x = -1.0 + s3 * 0.12; lily.armR.rotation.x = -1.0 - s3 * 0.12;
          lily.head.rotation.x = 0.12; break;
        case "phone":
          lily.armR.rotation.z = -2.5; lily.armR.rotation.x = -0.4;
          lily.head.rotation.z = 0.18; lily.head.rotation.x = Math.sin(t * 2.5) * 0.06; break;
        case "water":
          lily.armR.rotation.x = -1.1; if (props.can) props.can.rotation.z = -0.5 + s2 * 0.15;
          lily.head.rotation.x = 0.25; break;
        case "study":
          g.position.y = -0.06; lily.legL.rotation.x = -1.45; lily.legR.rotation.x = -1.45;
          lily.armL.rotation.x = -0.95; lily.armR.rotation.x = -1.0 + Math.sin(t * 7) * 0.1;
          lily.armR.rotation.z = -0.35 + Math.sin(t * 7) * 0.06;
          lily.head.rotation.x = 0.32; break;
        case "pet":
          g.rotation.x = 0.38; g.position.y = -0.12;
          lily.armR.rotation.x = -1.15 + Math.sin(t * 4.5) * 0.22;
          lily.armL.rotation.x = -0.5;
          lily.head.rotation.x = 0.3; break;
        case "change":
          g.rotation.y = facing + Math.sin(t * 4) * 1.2;
          lily.armL.rotation.z = 2.2 + s1 * 0.4; lily.armR.rotation.z = -2.2 - s1 * 0.4; break;
      }
    }

    const camera = new THREE.PerspectiveCamera(46, 1, 0.1, 100);
    const renderer = new THREE.WebGLRenderer({ antialias: true });
    renderer.shadowMap.enabled = true;
    renderer.shadowMap.type = THREE.PCFSoftShadowMap;
    mount.appendChild(renderer.domElement);
    renderer.domElement.style.display = "block";
    renderer.domElement.style.cursor = "grab";

    // 카메라 궤도 (드래그 = 방 잡아당기기, 휠 = 줌)
    let theta = 0.25;
    let phi = 1.12;
    let radius = 10.6; // 큰 원룸 전체가 보이게
    const target = new THREE.Vector3(0, 1.25, -0.4);
    function placeCamera() {
      camera.position.set(
        target.x + radius * Math.sin(phi) * Math.sin(theta),
        target.y + radius * Math.cos(phi),
        target.z + radius * Math.sin(phi) * Math.cos(theta),
      );
      camera.lookAt(target);
    }
    placeCamera();
    applyTimeOfDayRef.current = (tod: TimeOfDay) => {
      scenes.room.setTimeOfDay?.(tod);
      scenes.park.setTimeOfDay?.(tod);
      scenes.cafe.setTimeOfDay?.(tod);
    };
    applyTimeOfDayRef.current(timeOfDayRef.current);

    function resize() {
      const w = mount!.clientWidth || 800;
      const h = mount!.clientHeight || 600;
      renderer.setSize(w, h);
      renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
    }
    resize();
    const ro = new ResizeObserver(resize);
    ro.observe(mount);

    // 드래그/클릭: 누른 지점에서의 최대 이동 거리로 구분한다 (작은 흔들림은 클릭)
    let dragging = false;
    let downX = 0;
    let downY = 0;
    let maxMove = 0;
    let lastX = 0;
    let lastY = 0;
    const raycaster = new THREE.Raycaster();
    const onPointerDown = (e: PointerEvent) => {
      dragging = true;
      if (vlogCamRef.current) setVlogCam(false);
      downX = e.clientX;
      downY = e.clientY;
      maxMove = 0;
      lastX = e.clientX;
      lastY = e.clientY;
      renderer.domElement.setPointerCapture(e.pointerId);
    };
    const onPointerMove = (e: PointerEvent) => {
      if (!dragging) return;
      const dx = e.clientX - lastX;
      const dy = e.clientY - lastY;
      maxMove = Math.max(maxMove, Math.hypot(e.clientX - downX, e.clientY - downY));
      lastX = e.clientX;
      lastY = e.clientY;
      // 잡아당기기: 끌면 방이 마우스를 따라옴 (카메라는 반대쪽으로 궤도)
      // 좌우/상하 각도 제한: 벽 뒤로 넘어가 방이 뒤집혀 보이지 않게
      theta = THREE.MathUtils.clamp(theta + dx * 0.005, -0.85, 0.85);
      phi = THREE.MathUtils.clamp(phi + dy * 0.004, 0.8, 1.38);
      placeCamera();
    };
    const onPointerUp = (e: PointerEvent) => {
      dragging = false;
      if (maxMove > 6) return; // 드래그(방 돌리기)였음
      const rect = renderer.domElement.getBoundingClientRect();
      const ndc = new THREE.Vector2(
        ((e.clientX - rect.left) / rect.width) * 2 - 1,
        -((e.clientY - rect.top) / rect.height) * 2 + 1,
      );
      raycaster.setFromCamera(ndc, camera);
      // 가장 앞에 있는 대상만 반응한다 (가구 뒤의 릴리/강아지 오작동 방지)
      const hit = raycaster.intersectObjects(
        [...room.touchTargets, dog, lily.group],
        true,
      )[0];
      if (!hit) return;
      let obj: THREE.Object3D | null = hit.object;
      let touchId = "";
      let hitDog = false;
      let hitLily = false;
      while (obj) {
        if (obj === dog) hitDog = true;
        if (obj === lily.group) hitLily = true;
        if (!touchId && typeof obj.userData.touchId === "string") {
          touchId = obj.userData.touchId;
        }
        obj = obj.parent;
      }
      if (hitDog) {
        bark(["멍! ♥", "왈왈! ♥♥", "멍멍! 놀자!"][Math.floor(Math.random() * 3)], 1800);
        dogExcitedUntil = performance.now() + 2600; // 폴짝 뛰며 꼬리 신나게
        nextAutoAtRef.current = performance.now() + nextAutoDelay();
      } else if (hitLily) {
        waveUntilRef.current = performance.now() + 2200;
        talkUntilRef.current = performance.now() + 3500;
        setBubble(GREETINGS[Math.floor(Math.random() * GREETINGS.length)]);
      } else if (touchId) {
        // 가구 터치 → 관련 행동 + 페르소나 맥락 대화 (실패 시 고정 대사 폴백)
        const picked = pickFurnitureTouch(touchId, actionRef.current?.action.id ?? "");
        if (picked) startAction(picked.action, false, picked.label);
      }
    };
    const onPointerCancel = () => { dragging = false; };
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      if (vlogCamRef.current) setVlogCam(false);
      radius = THREE.MathUtils.clamp(radius + e.deltaY * 0.01, 4.5, 15);
      placeCamera();
    };
    renderer.domElement.addEventListener("pointerdown", onPointerDown);
    renderer.domElement.addEventListener("pointermove", onPointerMove);
    renderer.domElement.addEventListener("pointerup", onPointerUp);
    renderer.domElement.addEventListener("pointercancel", onPointerCancel);
    renderer.domElement.addEventListener("wheel", onWheel, { passive: false });

    // 릴리 돌아다니기 상태 (커피 테이블 영역 회피)
    const curBounds = () => scenes[activeSceneId].bounds;
    const TABLE_MIN_X = -0.8;
    const TABLE_MAX_X = 1.6;
    const TABLE_MIN_Z = -0.15;
    const TABLE_MAX_Z = 1.55;
    const hitsTable = (x: number, z: number) =>
      activeSceneId === "room" &&
      x > TABLE_MIN_X && x < TABLE_MAX_X && z > TABLE_MIN_Z && z < TABLE_MAX_Z;
    // [fix] 공원·카페에서도 가구/나무/연못을 관통하지 않도록 씬별 원형 장애물을 검사한다.
    const hitsObstacle = (x: number, z: number) =>
      (scenes[activeSceneId].obstacles ?? []).some(
        (o) => (x - o.x) * (x - o.x) + (z - o.z) * (z - o.z) < o.r * o.r,
      );
    const pickDest = () => {
      const b = curBounds();
      for (let k = 0; k < 12; k++) {
        const nx = b.minX + Math.random() * (b.maxX - b.minX);
        const nz = b.minZ + Math.random() * (b.maxZ - b.minZ);
        if (!hitsTable(nx, nz) && !hitsObstacle(nx, nz)) return new THREE.Vector2(nx, nz);
      }
      return new THREE.Vector2(-1.6, 0.8);
    };
    let dest = new THREE.Vector2(-1.6, 0.8);
    let waitUntil = performance.now() + 2500;
    let walkPhase = 0;
    let facing = 0; // 현재 바라보는 방향(rad)

    // 장애물 우회 방향은 막힌 동안 고정한다 (프레임마다 좌우가 바뀌는 떨림 방지).
    // 사방이 막히면 장애물 속으로 밀고 들어가지 않고 제자리에서 멈춘다.
    const makeSteerer = () => {
      let side = 1;
      let blocked = false;
      return (x: number, z: number, dx: number, dz: number, dist: number, speed: number, dt: number): [number, number] => {
        const hit = (a: number, b: number) => hitsTable(a, b) || hitsObstacle(a, b);
        const sx = (dx / dist) * speed * dt;
        const sz = (dz / dist) * speed * dt;
        if (hit(x, z) || !hit(x + sx, z + sz)) { blocked = false; return [sx, sz]; }
        if (!blocked) { side = Math.random() < 0.5 ? 1 : -1; blocked = true; }
        const base = Math.atan2(dx, dz);
        for (const off of [0.7, 1.05, 1.57, 2.2]) {
          for (const sd of [side, -side]) {
            const tx = x + Math.sin(base + off * sd) * speed * dt;
            const tz = z + Math.cos(base + off * sd) * speed * dt;
            if (!hit(tx, tz)) return [tx - x, tz - z];
          }
        }
        return [0, 0];
      };
    };
    const lilySteer = makeSteerer();
    const dogSteer = makeSteerer();
    // 목표를 향해 일정 시간 진전이 없으면 포기한다 (무한루프 방지).
    const makeStuckTracker = () => {
      let key = ""; let sx = 0; let sz = 0; let since = 0; let lastCall = 0;
      return (k: string, x: number, z: number, now: number, limitMs: number) => {
        if (k !== key || now - lastCall > 1000) { key = k; sx = x; sz = z; since = now; lastCall = now; return false; }
        lastCall = now;
        if (Math.hypot(x - sx, z - sz) > 0.15) { sx = x; sz = z; since = now; return false; }
        return now - since > limitMs;
      };
    };
    const lilyStuck = makeStuckTracker();
    const dogStuck = makeStuckTracker();
    const clock = new THREE.Clock();
    let raf = 0;
    const bubblePos = new THREE.Vector3();

    function tick() {
      raf = requestAnimationFrame(tick);
      if (!activeRef.current) return; // 탭 숨김 시 렌더 정지 (CPU 절약)
      const dt = Math.min(clock.getDelta(), 0.05);
      const t = clock.elapsedTime;
      const now = performance.now();
      if (sceneRef.current !== activeSceneId) {
        scenes[activeSceneId].scene.remove(cast);
        activeSceneId = sceneRef.current;
        room = scenes[activeSceneId];
        room.scene.add(cast);
        const spawn: [number, number] =
          activeSceneId === "park" ? [-4.5, 0.9] : activeSceneId === "cafe" ? [0.4, 3.1] : [-1.6, 0.8];
        lily.group.position.set(spawn[0], 0, spawn[1]);
        dog.position.set(spawn[0] + 1.1, 0, spawn[1] + 0.5);
        const ballSpot: [number, number] =
          activeSceneId === "park" ? [-3.4, 1.4] : activeSceneId === "cafe" ? [1.6, 3.0] : [3.4, 0.4];
        toyBall.position.set(ballSpot[0], 0.13, ballSpot[1]);
        const bowlSpot: [number, number] =
          activeSceneId === "park" ? [-5.4, 2.5] : activeSceneId === "cafe" ? [-4.2, -3.4] : [5.7, 1.1];
        waterBowl.position.set(bowlSpot[0], 0, bowlSpot[1]);
        dest = pickDest();
        waitUntil = now + 600;
        bark("멍! ♥", 1600);
      }
      const talking = now < talkUntilRef.current || sendingRef.current;
      const waving = now < waveUntilRef.current;

      const pos = lily.group.position;
      let walking = false;
      const act = actionRef.current;
      if (act && !sendingRef.current) {
        // 행동: 가구 위치로 이동 → 애니메이션 → 평소 상태 복귀
        if (act.phase === "go") {
          if (act.action.anim === "pet") {
            // 강아지가 움직이므로 목표를 계속 갱신 (옆 0.55 거리까지)
            const dp = dog.position;
            const ang = Math.atan2(pos.x - dp.x, pos.z - dp.z);
            act.waypoints = [[dp.x + Math.sin(ang) * 0.55, dp.z + Math.cos(ang) * 0.55]];
          } else if (act.waypoints.length === 0) {
            const [sx, sz] = act.action.spot;
            if (act.action.id === "change") {
              // 옷장에서 옷 꺼내 거울 앞으로
              act.waypoints = [[-5.7, -3.3], [sx, sz]];
            } else {
              // 커피 테이블을 가로지르면 옆으로 우회
              act.waypoints = hitsTable((pos.x + sx) / 2, (pos.z + sz) / 2)
                ? [[-1.9, 0.8], [sx, sz]] : [[sx, sz]];
            }
          }
          const [wx, wz] = act.waypoints[0];
          const dx = wx - pos.x, dz = wz - pos.z;
          const dist = Math.hypot(dx, dz);
          if (dist < 0.09 || lilyStuck(act.action.anim === "pet" ? `act:${act.action.id}` : `act:${act.action.id}:${wx.toFixed(2)},${wz.toFixed(2)}`, pos.x, pos.z, now, 4000)) {
            act.waypoints.shift();
            if (act.waypoints.length === 0) {
              act.phase = "act";
              act.until = now + act.action.dur;
              facing = act.action.anim === "pet"
                ? Math.atan2(dog.position.x - pos.x, dog.position.z - pos.z)
                : act.action.face;
              if (actionLineRef.current !== act.action.id) {
                const line = act.action.line(sessionRef.current?.persona_name || "릴리");
                // 수동 행동의 페르소나 대사가 아직 오는 중이면 고정 대사는 말하지 않고 기다린다.
                // (대사가 늦게 도착해 같은 행동을 두 번 말하던 문제 방지)
                const linePending =
                  !act.auto &&
                  actionLineBusyRef.current &&
                  actionLineActionRef.current === act.action.id;
                // 자율 행동/폴백 고정 대사도 목소리로 읽어준다.
                // (이전에는 말풍선만 표시돼서, 자율 행동이 이어지는 공원/카페 씬에서 목소리가 안 났음)
                // 재생 큐가 쌓이지 않게 음성이 비어 있을 때만 읽는다.
                const willSpeak =
                  !linePending && voiceOnRef.current && voiceStateRef.current === "idle";
                setBubbleForVoice(line, willSpeak);
                if (willSpeak) {
                  void voiceRef.current?.speak(line, sessionRef.current?.persona_name || "릴리");
                }
              }
              showProp(act.action.prop || "");
              if (Math.random() < 0.55) bark(act.action.anim === "pet" ? "멍멍! ♥♥" : "멍!", 1700);
            }
          } else {
            const speed = 1.15;
            const [stepX, stepZ] = lilySteer(pos.x, pos.z, dx, dz, dist, speed, dt);
            walking = stepX !== 0 || stepZ !== 0;
            pos.x += stepX;
            pos.z += stepZ;
            const bb = curBounds();
            pos.x = THREE.MathUtils.clamp(pos.x, bb.minX, bb.maxX);
            pos.z = THREE.MathUtils.clamp(pos.z, bb.minZ, bb.maxZ);
            if (walking) {
              const want = Math.atan2(stepX, stepZ);
              let diff = want - facing;
              while (diff > Math.PI) diff -= Math.PI * 2;
              while (diff < -Math.PI) diff += Math.PI * 2;
              facing += diff * Math.min(1, dt * 6);
            }
          }
        } else if (act.action.id === "change" && !act.swapped && now > act.until - act.action.dur / 2) {
          // 거울 앞에서 빙글 돌며 다음 옷으로 교체 (5벌 순환)
          act.swapped = true;
          outfitIdxRef.current = (outfitIdxRef.current + 1) % OUTFITS.length;
          const outfitName = lily.setOutfit(outfitIdxRef.current);
          setBubble(`짜잔! ${outfitName} 어때? 거울 보니 마음에 들어!`);
          bark("멍! ♥", 1500);
        } else if (now > act.until) {
          if (
            (act.action.id === "game" && omokOpenRef.current) ||
            voiceStateRef.current === "playing" ||
            voiceStateRef.current === "loading"
          ) {
            act.until = now + 1500;
          } else {
            actionRef.current = null;
            setCurrentAction("");
            showProp("");
            lily.group.rotation.x = 0; lily.group.rotation.z = 0;
            dest = pickDest(); waitUntil = now + 1200;
            // "이제 뭐할까" 두리번거리지 않게 바로 다음 자율 행동으로 연결
            nextAutoAtRef.current = now + 1200;
          }
        }
      } else if (!talking && !waving) {
        if (now > waitUntil) {
          const dx = dest.x - pos.x;
          const dz = dest.y - pos.z;
          const dist = Math.hypot(dx, dz);
          if (dist < 0.08) {
            // 도착 → 잠시 쉬고 다음 목적지
            waitUntil = now + 2200 + Math.random() * 3800;
            dest = pickDest();
          } else {
            const speed = 0.85;
            if (lilyStuck(`roam:${dest.x.toFixed(2)},${dest.y.toFixed(2)}`, pos.x, pos.z, now, 3500)) {
              dest = pickDest();
              waitUntil = now + 800;
            } else {
              const [stepX, stepZ] = lilySteer(pos.x, pos.z, dx, dz, dist, speed, dt);
              walking = stepX !== 0 || stepZ !== 0;
              pos.x += stepX;
              pos.z += stepZ;
              const bb = curBounds();
              pos.x = THREE.MathUtils.clamp(pos.x, bb.minX, bb.maxX);
              pos.z = THREE.MathUtils.clamp(pos.z, bb.minZ, bb.maxZ);
              if (walking) {
                const want = Math.atan2(stepX, stepZ);
                let diff = want - facing;
                while (diff > Math.PI) diff -= Math.PI * 2;
                while (diff < -Math.PI) diff += Math.PI * 2;
                facing += diff * Math.min(1, dt * 6);
              }
            }
          }
        }
      } else {
        // 말 걸면 카메라(사용자) 쪽으로 돌아보기
        const want = Math.atan2(camera.position.x - pos.x, camera.position.z - pos.z);
        let diff = want - facing;
        while (diff > Math.PI) diff -= Math.PI * 2;
        while (diff < -Math.PI) diff += Math.PI * 2;
        facing += diff * Math.min(1, dt * 5);
      }
      walkPhase = walking ? walkPhase + dt * 9 : 0;
      lily.group.rotation.y = facing;
      const speaking = voiceStateRef.current === "playing";
      lily.animate(t, walkPhase, speaking, waving || (act?.phase === "act" && act.action.anim === "wave"));
      if (act && act.phase === "act") poseAction(act.action.anim, t);
      else { lily.group.rotation.x = 0; lily.group.rotation.z = 0; if (!act) showProp(""); }
      // ---- 강아지 행동지침 ----
      // 평소: 돌아다니기/주인장 따라다니기/앉기/눕기/꼬리 흔들기
      // 주인장 행동 반응: 춤=같이 뛰기, 요리=옆에서 기다리기, 자기=침대 옆 눕기,
      //   청소=비켜주기, 공부·독서=조용히 옆에 앉기, 옷 갈아입기=쳐다보기 등
      // 상호작용: 클릭=하트+짖기+폴짝, 쓰다듬기=앉아 꼬리, 채팅으로 부르면 달려오기
      // 가끔: 장난감 물고 오기, 물 마시기, 하품, 귀 긁기
      {
        const dp = dog.position;
        let dogWalking = false;
        let dogSit = false;
        let dogLie = false;
        let dogHop = now < dogExcitedUntil;
        let wagSpeed = dogHop ? 16 : 6;
        let headPitch = 0;
        let headTilt = Math.sin(t * 1.7) * 0.06;
        let scratching = false;
        let target: THREE.Vector2 | null = null;
        let speed = 1.5;
        const faceToward = (x: number, z: number, rate = 6) => {
          const want = Math.atan2(x - dp.x, z - dp.z);
          let diff = want - dogFacing;
          while (diff > Math.PI) diff -= Math.PI * 2;
          while (diff < -Math.PI) diff += Math.PI * 2;
          dogFacing += diff * Math.min(1, dt * rate);
        };
        const besideOwner = (dist: number) =>
          new THREE.Vector2(pos.x + Math.sin(facing + 2.4) * dist, pos.z + Math.cos(facing + 2.4) * dist);
        const reactBark = (text: string, prob: number) => {
          if (now > dogReactBarkAt && Math.random() < dt * prob) {
            bark(text, 1500);
            dogReactBarkAt = now + 6000;
          }
        };
        // 채팅으로 부르면 달려오기 (행동 중이 아닐 때)
        if (dogCallRef.current > dogLastCallAt && !act) {
          dogLastCallAt = dogCallRef.current;
          dogMode = "called";
          dogModeUntil = now + 9000;
          bark("왈왈! ♥", 1800);
        }
        if (act?.action.id === "petdog") {
          // 쓰다듬기: 가만히 앉아 꼬리 신나게
          dogSit = true; wagSpeed = 14;
          faceToward(pos.x, pos.z);
          if (act.phase === "act" && Math.random() < dt * 0.7) bark("♥♥", 900);
        } else if (act && act.phase === "act") {
          const id = act.action.id;
          if (id === "dance" || id === "exercise" || id === "greet") {
            target = besideOwner(1.15); dogHop = true; wagSpeed = 16; speed = 1.9;
            reactBark("왈왈!", 0.25);
          } else if (id === "sleep") {
            target = new THREE.Vector2(pos.x + 0.95, pos.z + 0.45); wagSpeed = 2;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.3) { dogLie = true; headPitch = 0.25; }
          } else if (id === "cook" || id === "dish" || id === "snack" || id === "coffee") {
            target = besideOwner(1.25); wagSpeed = 12;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.3) { dogSit = true; faceToward(pos.x, pos.z); }
            reactBark("멍! 맛있는 냄새!", 0.15);
          } else if (id === "clean" || id === "bedmake" || id === "laundry") {
            // 청소하면 비켜서 구석에서 지켜보기
            target = new THREE.Vector2(dp.x < pos.x ? -4.6 : 4.6, -3.2); wagSpeed = 5;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.35) { dogSit = true; faceToward(pos.x, pos.z); }
          } else if (id === "study" || id === "read" || id === "computer") {
            // 조용히 옆에 앉기 (짖지 않음)
            target = besideOwner(1.05); wagSpeed = 3;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.3) { dogSit = true; faceToward(pos.x, pos.z); headPitch = 0.18; }
          } else if (id === "change") {
            target = besideOwner(1.5); wagSpeed = 9; headTilt = Math.sin(t * 2.2) * 0.22;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.35) { dogSit = true; faceToward(pos.x, pos.z); }
          } else if (id === "tv" || id === "game") {
            target = besideOwner(1.0); wagSpeed = 7;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.3) { dogSit = true; faceToward(pos.x, pos.z - 3); }
          } else if (id === "phone") {
            target = besideOwner(1.1); wagSpeed = 8; headTilt = Math.sin(t * 1.4) * 0.28;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.3) { dogSit = true; faceToward(pos.x, pos.z); }
          } else {
            target = besideOwner(1.15); wagSpeed = 10;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.3) { dogSit = true; faceToward(pos.x, pos.z); }
            reactBark("멍!", 0.1);
          }
        } else {
          // 평소 자율 행동 상태머신
          const pickIdle = () => {
            const r = Math.random();
            if (r < 0.3) { dogMode = "wander"; dogDest = pickDest(); dogModeUntil = now + 9000; }
            else if (r < 0.5) { dogMode = "follow"; dogModeUntil = now + 7000 + Math.random() * 5000; }
            else if (r < 0.62) { dogMode = "sit"; dogModeUntil = now + 3500 + Math.random() * 3000; }
            else if (r < 0.7) { dogMode = "lie"; dogModeUntil = now + 5000 + Math.random() * 4000; }
            else if (r < 0.82) { dogMode = dogCarrying ? "toyBring" : "toyGo"; dogModeUntil = now + 12000; }
            else if (r < 0.88) { dogMode = "drinkGo"; dogModeUntil = now + 10000; }
            else if (r < 0.94) { dogMode = "yawn"; dogModeUntil = now + 2600; bark("하암~", 1600); }
            else { dogMode = "scratch"; dogModeUntil = now + 3200; }
          };
          if (now > dogModeUntil) pickIdle();
          if (dogMode === "wander") {
            target = dogDest;
            if (Math.hypot(dogDest.x - dp.x, dogDest.y - dp.z) < 0.12) pickIdle();
          } else if (dogMode === "follow" || dogMode === "called") {
            target = besideOwner(dogMode === "called" ? 0.85 : 1.0);
            speed = dogMode === "called" ? 2.2 : 1.6; wagSpeed = 13;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.28) {
              dogSit = true; faceToward(pos.x, pos.z);
              if (dogMode === "called" && now > dogReactBarkAt) { bark("멍멍! ♥♥", 1600); dogReactBarkAt = now + 5000; }
            }
          } else if (dogMode === "sit") {
            dogSit = true; wagSpeed = 5; faceToward(pos.x, pos.z, 2);
          } else if (dogMode === "lie") {
            dogLie = true; wagSpeed = 2; headPitch = 0.22;
          } else if (dogMode === "toyGo") {
            target = new THREE.Vector2(toyBall.position.x, toyBall.position.z); speed = 1.9; wagSpeed = 13;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.3) {
              dogCarrying = true; dogMode = "toyBring"; dogModeUntil = now + 12000;
            }
          } else if (dogMode === "toyBring") {
            target = besideOwner(0.95); speed = 1.9; wagSpeed = 15;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.35) {
              dogCarrying = false;
              toyBall.position.set(dp.x + Math.sin(dogFacing) * 0.5, 0.13, dp.z + Math.cos(dogFacing) * 0.5);
              bark("멍! 공 가져왔어! ♥", 2000);
              dogMode = "sit"; dogModeUntil = now + 4000;
            }
          } else if (dogMode === "drinkGo") {
            target = new THREE.Vector2(waterBowl.position.x - 0.45, waterBowl.position.z); speed = 1.6;
            if (Math.hypot(target.x - dp.x, target.y - dp.z) < 0.22) {
              dogMode = "drink"; dogModeUntil = now + 3400;
            }
          } else if (dogMode === "drink") {
            faceToward(waterBowl.position.x, waterBowl.position.z);
            headPitch = 0.55 + Math.sin(t * 7) * 0.08; wagSpeed = 4;
          } else if (dogMode === "yawn") {
            dogSit = true; wagSpeed = 2;
            headPitch = -0.38 * Math.sin(Math.min(1, (dogModeUntil - now) / 2600) * Math.PI);
          } else if (dogMode === "scratch") {
            dogSit = true; scratching = true; wagSpeed = 3;
            headTilt = 0.35 + Math.sin(t * 16) * 0.07;
          }
        }
        if (target && !dogSit && !dogLie) {
          const dx = target.x - dp.x, dz = target.y - dp.z;
          const dist = Math.hypot(dx, dz);
          if (dist > 0.12) {
            dogWalking = true;
            if (dogStuck(`dog:${dogMode}`, dp.x, dp.z, now, 3500)) {
              // 도달 못 하면 포기: 배회는 새 목적지, 그 외는 앉아서 다음 행동 대기
              if (!act && dogMode === "wander") dogDest = pickDest();
              else { dogMode = "sit"; dogModeUntil = now + 3000; }
              dogWalking = false;
            } else {
              const [stepX, stepZ] = dogSteer(dp.x, dp.z, dx, dz, dist, speed, dt);
              dogWalking = stepX !== 0 || stepZ !== 0;
              dp.x += stepX;
              dp.z += stepZ;
            }
            const db = curBounds();
            dp.x = THREE.MathUtils.clamp(dp.x, db.minX, db.maxX);
            dp.z = THREE.MathUtils.clamp(dp.z, db.minZ, db.maxZ);
            faceToward(target.x, target.y, 8);
          }
        }
        // 장난감 공: 물고 있을 땐 입 앞, 아니면 바닥
        if (dogCarrying) {
          toyBall.position.set(dp.x + Math.sin(dogFacing) * 0.52, 0.48, dp.z + Math.cos(dogFacing) * 0.52);
        }
        dogWalkPhase = dogWalking ? dogWalkPhase + dt * 13 : 0;
        dog.rotation.y = dogFacing;
        dog.position.y = dogHop && !dogWalking ? Math.abs(Math.sin(t * 8)) * 0.16
          : dogWalking ? Math.abs(Math.sin(dogWalkPhase)) * 0.035 : 0;
        dog.rotation.x = dogLie ? 0.12 : 0;
        dogBody.position.y = dogLie ? 0.3 : dogSit ? 0.36 : 0.42;
        dogHead.position.y = dogLie ? 0.42 : dogSit ? 0.56 : 0.62;
        dogHead.rotation.x = headPitch;
        dogHead.rotation.z = headTilt;
        dogTail.rotation.y = Math.sin(t * wagSpeed) * 0.55;
        earL.rotation.z = 0.35 + (dogHop ? Math.sin(t * 8) * 0.18 : 0) + (scratching ? Math.sin(t * 16) * 0.12 : 0);
        earR.rotation.z = -0.35 - (dogHop ? Math.sin(t * 8) * 0.18 : 0);
        dogLegs.forEach((leg, i) => {
          leg.rotation.x = dogWalking ? Math.sin(dogWalkPhase + (i % 2 === 0 ? 0 : Math.PI)) * 0.6
            : dogLie ? 1.15
            : dogSit ? (i < 2 ? -0.25 : 0.85) : 0;
        });
        if (scratching) dogLegs[3].rotation.x = -0.7 + Math.sin(t * 16) * 0.55; // 뒷발로 귀 긁기
        dogPosRef.current = { x: dp.x, z: dp.z };
        // 강아지 말풍선 위치
        if (dogBubbleRef.current) {
          bubblePos.set(dp.x, 1.15, dp.z).project(camera);
          const x = (bubblePos.x * 0.5 + 0.5) * mount!.clientWidth;
          const y = (-bubblePos.y * 0.5 + 0.5) * mount!.clientHeight;
          dogBubbleRef.current.style.transform = `translate(-50%, -100%) translate(${x}px, ${y}px)`;
          dogBubbleRef.current.style.opacity = now < dogBubbleUntilRef.current && bubblePos.z < 1 ? "1" : "0";
        }
      }
      room.animate(t);

      // 브이로그 자동 카메라 트래킹 (사용자 드래그/휠 중이 아닐 때)
      if (vlogCamRef.current && !dragging) {
        const wantTargetX = THREE.MathUtils.clamp(pos.x * 0.65, -3.5, 3.5);
        const wantTargetZ = THREE.MathUtils.clamp(pos.z * 0.55, -2.5, 2.5);
        target.x = THREE.MathUtils.lerp(target.x, wantTargetX, Math.min(1, dt * 2.5));
        target.y = THREE.MathUtils.lerp(target.y, 1.35, Math.min(1, dt * 2.5));
        target.z = THREE.MathUtils.lerp(target.z, wantTargetZ, Math.min(1, dt * 2.5));
        const closeUp = talking || speaking;
        const wantRadius = closeUp ? 5.2 : 8.4;
        const wantPhi = closeUp ? 1.18 : 1.08;
        const wantTheta = THREE.MathUtils.clamp(Math.sin(facing) * 0.35 + 0.15, -0.75, 0.75);
        radius = THREE.MathUtils.lerp(radius, wantRadius, Math.min(1, dt * 2.0));
        phi = THREE.MathUtils.lerp(phi, wantPhi, Math.min(1, dt * 2.0));
        theta = THREE.MathUtils.lerp(theta, wantTheta, Math.min(1, dt * 1.5));
        placeCamera();
      }

      // 말풍선 위치: 릴리 머리 위로 투영
      if (bubbleRef.current) {
        bubblePos.set(pos.x, 2.85, pos.z).project(camera);
        const x = (bubblePos.x * 0.5 + 0.5) * mount!.clientWidth;
        const y = (-bubblePos.y * 0.5 + 0.5) * mount!.clientHeight;
        bubbleRef.current.style.transform = `translate(-50%, -100%) translate(${x}px, ${y}px)`;
        bubbleRef.current.style.opacity = bubblePos.z < 1 ? "1" : "0";
      }

      renderer.render(room.scene, camera);
    }
    tick();

    return () => {
      cancelAnimationFrame(raf);
      voiceRef.current?.stop();
      // 오목 AI 응수 타이머가 언마운트 뒤에 setState 하지 않게 정리
      omokSeqRef.current++;
      if (omokTimerRef.current !== null) {
        window.clearTimeout(omokTimerRef.current);
        omokTimerRef.current = null;
      }
      ro.disconnect();
      renderer.domElement.removeEventListener("pointerdown", onPointerDown);
      renderer.domElement.removeEventListener("pointermove", onPointerMove);
      renderer.domElement.removeEventListener("pointerup", onPointerUp);
      renderer.domElement.removeEventListener("pointercancel", onPointerCancel);
      renderer.domElement.removeEventListener("wheel", onWheel);
      scenes.room.dispose?.();
      scenes.park.dispose?.();
      scenes.cafe.dispose?.();
      cast.traverse((obj) => {
        const mesh = obj as THREE.Mesh;
        if (mesh.geometry) mesh.geometry.dispose();
        const mat = mesh.material;
        if (Array.isArray(mat)) mat.forEach((m) => m.dispose());
        else if (mat) mat.dispose();
      });
      renderer.dispose();
      mount.removeChild(renderer.domElement);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function send() {
    const text = input.trim();
    const session = sessionRef.current;
    if (!text || sendingRef.current) return;
    if (!session) {
      onToast("페르소나 세션이 없어요. 페르소나 채팅 탭에서 먼저 만들어주세요.", "error", 5000);
      return;
    }
    setInput("");
    if (/강아지|멍멍이|댕댕이|뽀삐/.test(text)) dogCallRef.current = performance.now();
    stopAction();
    sendingRef.current = true; // 대사 요청 정리 대기 중 중복 전송 방지
    setSending(true);
    const token = ++chatTokenRef.current;
    actionLineTokenRef.current++;
    // [fix] 행동 맥락 대사 요청이 진행 중이면 취소하고 정리될 때까지 잠깐 기다린다.
    // (같은 세션에 두 턴이 겹치면 persona-stream 이벤트가 서로 섞일 수 있음)
    if (actionLineBusyRef.current) {
      await cancelPersonaTurn(session.id).catch(() => false);
      const until = performance.now() + 2000;
      while (actionLineBusyRef.current && performance.now() < until) {
        await new Promise((r) => setTimeout(r, 50));
      }
    }
    // 대기 중 세션이 바뀌었으면 이전 세션으로 턴을 시작하지 않는다.
    if (chatTokenRef.current !== token || sessionRef.current?.id !== session.id) {
      sendingRef.current = false;
      setSending(false);
      return;
    }
    setStatus("생각 중…");
    setBubble("…");
    talkUntilRef.current = performance.now() + 120_000;
    waveUntilRef.current = performance.now() + 1500;
    try {
      const res = await sendToPersona(session.id, text, (partial, label) => {
        if (chatTokenRef.current !== token) return;
        if (label) setStatus(label);
        // 고정 ON: 음성과 자막이 동시에 나와야 하므로 스트리밍 글자는 숨긴다.
        if (partial.trim() && !voiceOnRef.current) { const t = stripSceneTag(partial); if (t) setBubble(t); }
      });
      // [fix] 응답 대기 중 세션이 바뀌었으면 이전 세션 응답을 새 화면에 반영하지 않는다.
      if (chatTokenRef.current !== token || sessionRef.current?.id !== session.id) {
        setStatus("");
        return;
      }
      const reply = stripSceneTag(res.assistant_message.content);
      lastReplyRef.current = reply;
      setLastReply(reply);
      const willSpeak = voiceOnRef.current && activeRef.current;
      setBubbleForVoice(reply, willSpeak);
      setStatus("");
      talkUntilRef.current = performance.now() + 6000;
      if (willSpeak) {
        void voiceRef.current?.speak(reply, session.persona_name);
      }
      try {
        setHistory(await loadRecentMessages(session.id));
      } catch {
        // 기록 갱신 실패는 응답 표시를 막지 않는다
      }
    } catch (e) {
      setStatus("");
      if (chatTokenRef.current === token) {
        setBubble("앗, 대답을 못 가져왔어. 다시 말해줄래?");
        onToast(`전송 오류: ${String(e)}`, "error", 6000);
      }
    } finally {
      if (chatTokenRef.current === token) {
        sendingRef.current = false;
        setSending(false);
      }
    }
  }

  const curChapter = VLOG_CHAPTERS[vlogChapterIdx] ?? VLOG_CHAPTERS[0];
  // 고정 토글 ON이면 말풍선/자막 글자가 음성에 맞춰 주루룩 드러난다.
  const displayBubble =
    voiceOn && voiceSubtitle
      ? stripSceneTag(voiceSubtitle.text).slice(0, voiceSubtitle.shown) || "…"
      : bubble;
  // 답장 대기("…" 상태)는 글자 대신 ✍️ 쓰는 중 인디케이터로 보여준다.
  const bubbleWaiting =
    bubble === "…" ||
    (voiceOn && !!voiceSubtitle && voiceSubtitle.shown === 0);

  // 목소리로 읽을 대사는 말풍선을 띄우는 같은 틱에 자막 숨김(shown=0)부터 건다.
  // (speak() 큐가 밀리면 자막 숨김이 늦어져 전체 글이 잠깐 보였다 사라진다.)
  function setBubbleForVoice(rawText: string, willSpeak: boolean) {
    const text = stripSceneTag(rawText);
    setBubble(text);
    if (willSpeak && voiceOnRef.current && cleanTextForSpeech(text)) {
      setVoiceSubtitle({ text, shown: 0 });
    }
  }

  return (
    <div className={`room3d-shell ${cinematic ? "cinematic" : ""}`}>
      <div className="room3d-stage" ref={mountRef}>
        <div className="room3d-dog-bubble" ref={dogBubbleRef}>{dogBubble}</div>
        {!cinematic && (
          <div className="room3d-bubble" ref={bubbleRef}>
            {bubbleWaiting ? (
              <TypingIndicator label="답장 쓰는 중…" />
            ) : displayBubble.length > 200 ? (
              displayBubble.slice(0, 200) + "…"
            ) : (
              displayBubble
            )}
            {status && <div className="room3d-bubble-status">{status}</div>}
          </div>
        )}
        {vlogMode && (
          <div className="room3d-rec">
            <span className="room3d-rec-dot" />
            <span>REC · {curChapter.ep} {curChapter.title} · {curChapter.timeLabel}</span>
          </div>
        )}
        {cinematic && (
          <button className="room3d-cinematic-exit" onClick={() => setCinematic(false)}>
            ✕ UI 보이기
          </button>
        )}
        <div className="room3d-topbar">
          <button
            className="room3d-title room3d-title-btn"
            onClick={() => { setShowScenes(!showScenes); setShowActions(false); setShowHistory(false); }}
            title="씬 및 브이로그 챕터 선택"
          >
            {sceneId === "park"
              ? `🌳 ${withName(personaName)} 공원산책`
              : sceneId === "cafe"
                ? `☕ ${withName(personaName)} 커피수다`
                : `🏠 ${personaName}의 거실`} ▾
          </button>
          <select
            className="room3d-session"
            value={sessionId}
            onChange={(e) => void changeSession(e.target.value)}
            title="대화할 페르소나 세션"
          >
            {sessions.map((s) => (
              <option key={s.id} value={s.id}>
                {s.persona_name} · {cleanSessionTitle(s.title, s.persona_name)}
              </option>
            ))}
          </select>
          <button
            className={`room3d-chip ${vlogMode ? "on" : ""}`}
            onClick={() => {
              const next = !vlogMode;
              setVlogMode(next);
              vlogModeRef.current = next;
              if (next) jumpVlogChapter(vlogChapterRef.current);
            }}
            title="브이로그 1일 루틴 모드 / 자유 행동 모드 전환"
          >
            {vlogMode ? "🎬 Vlog" : "🎲 자유"}
          </button>
          <button
            className={`room3d-chip ${vlogCam ? "on" : ""}`}
            onClick={() => setVlogCam(!vlogCam)}
            title="브이로그 카메라 자동 추적"
          >
            🎥 구도
          </button>
          <button
            className={`room3d-chip ${cinematic ? "on" : ""}`}
            onClick={() => { setCinematic(!cinematic); setShowScenes(false); setShowActions(false); setShowHistory(false); }}
            title="UI 숨김 (녹화/감상용 시네마틱 모드)"
          >
            📹 시네마틱
          </button>
          <button
            aria-pressed={voiceOn}
            className={`room3d-chip voice-latch ${voiceOn ? "on latched" : ""}`}
            onClick={() => {
              const next = !voiceOn;
              try { window.localStorage.setItem("nyangsub_room_voice", next ? "on" : "off"); } catch {}
              if (!next) voiceRef.current?.stop();
              setVoiceOn(next);
            }}
            title={
              voiceOn
                ? "릴리 목소리 고정 해제 (글자만 한 번에 표시)"
                : "꾹 눌러 고정: 이후 대사를 릴리 목소리+자막으로 자동 재생"
            }
          >
            {voiceState === "loading"
              ? "⏳ 목소리"
              : voiceState === "playing"
              ? "🔊 말하는 중"
              : voiceOn
              ? "🎙️ 목소리 고정"
              : "🔇 음소거"}
          </button>
          {lastReply && voiceState !== "loading" && voiceState !== "playing" && (
            <button
              className="room3d-chip"
              onClick={() => {
                if (lastReplyRef.current && sessionRef.current) {
                  if (voiceOnRef.current && cleanTextForSpeech(lastReplyRef.current)) {
                    setVoiceSubtitle({ text: lastReplyRef.current, shown: 0 });
                  }
                  void voiceRef.current?.speak(
                    lastReplyRef.current,
                    sessionRef.current.persona_name,
                    voiceOnRef.current,
                  );
                }
              }}
              title="마지막 대사 다시 듣기"
            >
              ↻ 다시듣기
            </button>
          )}
          <button
            className={`room3d-chip ${showActions || currentAction ? "on" : ""}`}
            onClick={() => { setShowActions(!showActions); setShowScenes(false); setShowHistory(false); }}
            title={`${personaName}에게 행동 시키기`}
          >
            🎬 행동{currentAction ? ` · ${sceneActions(sceneId).find((a) => a.id === currentAction)?.label ?? ""}` : ""}
          </button>
          <button
            className={`room3d-chip ${showHistory ? "on" : ""}`}
            onClick={() => { setShowHistory(!showHistory); setShowScenes(false); setShowActions(false); }}
          >
            기록
          </button>
        </div>
        {omokOpen && (
          <div className="room3d-omok">
            <div className="room3d-omok-head">
              <span>⚫ 오목 — 너 흑 선공, 나 백</span>
              <span className="room3d-omok-msg">
                {omokWinner === 1 ? "네 승리!" : omokWinner === 2 ? `${personaName} 승리!` : omokWinner === 3 ? "무승부" : "네 차례야"}
              </span>
              <button className="room3d-chip" onClick={() => resetOmok()}>다시</button>
              <button className="room3d-chip" onClick={() => { setOmokOpen(false); resetOmok(); }}>닫기</button>
            </div>
            <div className="room3d-omok-board">
              {omok.map((row, y) =>
                row.map((cell, x) => (
                  <button
                    key={`${x}-${y}`}
                    className="room3d-omok-cell"
                    onClick={() => omokPlay(x, y)}
                    aria-label={`${x + 1},${y + 1}`}
                  >
                    {cell !== 0 && (
                      <span className={`room3d-omok-stone ${cell === 1 ? "black" : "white"} ${omokLast && omokLast[0] === x && omokLast[1] === y ? "last" : ""}`} />
                    )}
                  </button>
                )),
              )}
            </div>
          </div>
        )}
        {showScenes && (
          <div className="room3d-scenes">
            <button className={`room3d-action-btn ${sceneId === "room" ? "on" : ""}`} onClick={() => switchScene("room")}>
              🏠 {personaName}의 거실
            </button>
            <button className={`room3d-action-btn ${sceneId === "park" ? "on" : ""}`} onClick={() => switchScene("park")}>
              🌳 {withName(personaName)} 공원산책
            </button>
            <button className={`room3d-action-btn ${sceneId === "cafe" ? "on" : ""}`} onClick={() => switchScene("cafe")}>
              ☕ {withName(personaName)} 커피수다
            </button>
            <div className="room3d-scenes-sep">🎬 브이로그 1일 챕터</div>
            {VLOG_CHAPTERS.map((ch, idx) => (
              <button
                key={ch.id}
                className={`room3d-action-btn ${vlogMode && vlogChapterIdx === idx ? "on" : ""}`}
                onClick={() => jumpVlogChapter(idx)}
              >
                {ch.ep} {ch.title} ({ch.timeLabel})
              </button>
            ))}
          </div>
        )}
        {showActions && (
          <div className="room3d-actions">
            {sceneActions(sceneId).map((a) => (
              <button key={a.id} className="room3d-action-btn" onClick={() => startAction(a)}>
                <span>{a.emoji}</span> {a.label}
              </button>
            ))}
            {currentAction && (
              <button className="room3d-action-btn stop" onClick={() => { stopAction(); setShowActions(false); }}>
                ⏹️ 행동 그만하기
              </button>
            )}
          </div>
        )}
        {showHistory && (
          <div className="room3d-history" ref={historyRef}>
            {history.length === 0 && <div className="room3d-history-empty">아직 대화가 없어요.</div>}
            {history.map((m) => (
              <div key={m.id} className={`room3d-history-row ${m.role}`}>
                <b>{m.role === "user" ? "나" : personaName}</b>
                <span>
                  {voiceOn &&
                  voiceSubtitle &&
                  m.role !== "user" &&
                  (stripSceneTag(m.content) === voiceSubtitle.text || stripSceneTag(m.content) === bubble)
                    ? displayBubble
                    : m.role === "user"
                      ? m.content
                      : stripSceneTag(m.content)}
                </span>
              </div>
            ))}
          </div>
        )}
        {(vlogMode || cinematic) && bubble && (
          <div className="room3d-subtitle">
            <span className="room3d-subtitle-name">{personaName}</span>
            <span>{displayBubble}</span>
          </div>
        )}
        <div className="room3d-hint">드래그: 돌리기 · 휠: 줌 · 제목 클릭: 씬/챕터 · 소품 클릭: 관련 행동 · {personaName} 클릭: 인사</div>
      </div>
      <div className="room3d-inputbar">
        <input
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) void send();
          }}
          placeholder={`${personaName}에게 말 걸기… (Enter 전송, 응답은 말풍선 + 릴리 목소리)`}
          disabled={sending}
        />
        <button onClick={() => void send()} disabled={sending || !input.trim()}>
          {sending ? "✍️" : "보내기"}
        </button>
      </div>
    </div>
  );
}
