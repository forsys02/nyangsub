// 거실 씬 — three.js 표준 뼈대(씬/조명/방/가구/창밖).
// Muse Space 3D 방과 같은 구조를 공유하기 위한 모듈 분리: room / lily / voice / chat.
import * as THREE from "three";

function mat(color: number): THREE.MeshLambertMaterial {
  return new THREE.MeshLambertMaterial({ color });
}

function box(
  w: number,
  h: number,
  d: number,
  color: number,
  x = 0,
  y = 0,
  z = 0,
): THREE.Mesh {
  const m = new THREE.Mesh(new THREE.BoxGeometry(w, h, d), mat(color));
  m.position.set(x, y, z);
  m.castShadow = true;
  m.receiveShadow = true;
  return m;
}

export type TimeOfDay = "morning" | "day" | "sunset" | "night";

export interface RoomScene {
  scene: THREE.Scene;
  /** 클릭/터치로 관련 행동을 시작할 수 있는 가구 오브젝트들 (userData.touchId 보유) */
  touchTargets: THREE.Object3D[];
  /** 창밖 구름 등 시간 기반 애니메이션 */
  animate: (t: number) => void;
  /** 브이로그 시간대별 조명·하늘 전환 */
  setTimeOfDay?: (tod: TimeOfDay) => void;
  /** Three.js 리소스 정리 */
  dispose?: () => void;
  /** 릴리가 돌아다닐 수 있는 바닥 범위 */
  bounds: { minX: number; maxX: number; minZ: number; maxZ: number };
  /** 걸어 들어가면 안 되는 원형 장애물 (가구·나무·연못 등) */
  obstacles?: Array<{ x: number; z: number; r: number }>;
}

export function buildRoom(): RoomScene {
  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0x1a1d26);

  // 가구 터치 상호작용: 그룹 전체(자식 메시 포함)에 touchId를 붙여 레이캐스트로 찾는다.
  const touchTargets: THREE.Object3D[] = [];
  function tagTouch<T extends THREE.Object3D>(obj: T, touchId: string): T {
    obj.traverse((o) => { o.userData.touchId = touchId; });
    touchTargets.push(obj);
    return obj;
  }

  // 조명: 실내 따뜻한 빛 + 창문 햇빛
  const ambient = new THREE.AmbientLight(0xfff2e0, 0.85);
  scene.add(ambient);
  const sun = new THREE.DirectionalLight(0xffe8c0, 1.6);
  sun.position.set(-4, 6, -2);
  sun.castShadow = true;
  sun.shadow.mapSize.set(1024, 1024);
  sun.shadow.camera.left = -7;
  sun.shadow.camera.right = 7;
  sun.shadow.camera.top = 7;
  sun.shadow.camera.bottom = -7;
  scene.add(sun);
  const lampLight = new THREE.PointLight(0xffd9a0, 12, 9, 1.8);
  lampLight.position.set(3.6, 2.2, -4.0);
  scene.add(lampLight);

  const W = 14; // 방 가로 (큰 원룸)
  const D = 10; // 방 깊이
  const H = 4.0; // 천장 높이

  // 바닥: 나무 마루 줄무늬
  for (let i = 0; i < W; i++) {
    const shade = i % 2 === 0 ? 0xc9a06c : 0xbd945e;
    const plank = box(1, 0.1, D, shade, -W / 2 + 0.5 + i, -0.05, 0);
    plank.castShadow = false;
    scene.add(plank);
  }
  // 러그
  const rug = box(5.6, 0.03, 3.8, 0xe8dcc8, 0, 0.02, 0.8);
  rug.castShadow = false;
  scene.add(tagTouch(rug, "rug"));
  const rugInner = box(4.9, 0.035, 3.1, 0xd9c4a5, 0, 0.025, 0.8);
  rugInner.castShadow = false;
  scene.add(tagTouch(rugInner, "rug"));

  // 벽: 뒤쪽(-z)과 왼쪽(-x)만 세워 카메라 시야 확보
  const wallColor = 0xf3ead9;
  const backWall = box(W, H, 0.15, wallColor, 0, H / 2, -D / 2);
  backWall.castShadow = false;
  scene.add(backWall);
  const leftWall = box(0.15, H, D, 0xece0cb, -W / 2, H / 2, 0);
  leftWall.castShadow = false;
  scene.add(leftWall);
  // 걸레받이
  scene.add(box(W, 0.18, 0.05, 0xd8c8ab, 0, 0.09, -D / 2 + 0.1));
  scene.add(box(0.05, 0.18, D, 0xd8c8ab, -W / 2 + 0.1, 0.09, 0));

  // ---- 창문 (뒤쪽 벽 왼쪽): 하늘/해/구름/산/나무 ----
  const win = new THREE.Group();
  win.position.set(-3.9, 2.2, -D / 2 + 0.09);
  const sky = new THREE.Mesh(
    new THREE.PlaneGeometry(3.2, 2.0),
    new THREE.MeshBasicMaterial({ color: 0x9fd4f2 }),
  );
  win.add(sky);
  const sunBall = new THREE.Mesh(
    new THREE.CircleGeometry(0.28, 24),
    new THREE.MeshBasicMaterial({ color: 0xffe27a }),
  );
  sunBall.position.set(0.95, 0.55, 0.01);
  win.add(sunBall);
  // 산: 평면 삼각형 (3D 원뿔은 깊이 때문에 실내로 파고듦; 창틀 ±1.6 안에 딱 맞춤)
  const mountainShape = new THREE.Shape();
  mountainShape.moveTo(-0.9, -0.55);
  mountainShape.lineTo(0, 0.48);
  mountainShape.lineTo(0.9, -0.55);
  mountainShape.closePath();
  const mountain = new THREE.Mesh(
    new THREE.ShapeGeometry(mountainShape),
    new THREE.MeshBasicMaterial({ color: 0x7fae8e }),
  );
  mountain.position.set(-0.65, -0.45, 0.015);
  win.add(mountain);
  const mountain2 = mountain.clone();
  mountain2.position.set(0.75, -0.57, 0.016);
  mountain2.scale.setScalar(0.78);
  win.add(mountain2);
  // 구름 (움직임)
  const clouds: THREE.Group[] = [];
  for (let i = 0; i < 3; i++) {
    const cloud = new THREE.Group();
    const cm = new THREE.MeshBasicMaterial({ color: 0xffffff });
    for (const [cx, cy, r] of [
      [0, 0, 0.22],
      [0.24, -0.04, 0.17],
      [-0.24, -0.04, 0.16],
    ] as const) {
      const puff = new THREE.Mesh(new THREE.CircleGeometry(r, 20), cm);
      puff.position.set(cx, cy, 0.02);
      cloud.add(puff);
    }
    cloud.position.set(-1.2 + i * 1.1, 0.55 - i * 0.28, 0.02);
    clouds.push(cloud);
    win.add(cloud);
  }
  // 창틀
  const frame = 0xffffff;
  win.add(box(3.36, 0.1, 0.08, frame, 0, 1.05, 0.03));
  win.add(box(3.36, 0.1, 0.08, frame, 0, -1.05, 0.03));
  win.add(box(0.1, 2.2, 0.08, frame, -1.65, 0, 0.03));
  win.add(box(0.1, 2.2, 0.08, frame, 1.65, 0, 0.03));
  win.add(box(0.06, 2.0, 0.06, frame, 0, 0, 0.03));
  win.add(box(3.2, 0.06, 0.06, frame, 0, 0, 0.03));
  // 커튼
  win.add(box(0.42, 2.3, 0.06, 0xf6c9d4, -1.85, 0, 0.06));
  win.add(box(0.42, 2.3, 0.06, 0xf6c9d4, 1.85, 0, 0.06));
  scene.add(tagTouch(win, "window"));

  // ---- 소파 (뒤쪽 벽 오른쪽) ----
  const sofa = new THREE.Group();
  sofa.position.set(1.6, 0, -4.25);
  const sofaColor = 0x8fb8a8;
  sofa.add(box(2.6, 0.55, 1.0, sofaColor, 0, 0.42, 0));
  sofa.add(box(2.6, 0.85, 0.28, sofaColor, 0, 0.95, -0.38));
  sofa.add(box(0.3, 0.75, 1.0, sofaColor, -1.3, 0.62, 0));
  sofa.add(box(0.3, 0.75, 1.0, sofaColor, 1.3, 0.62, 0));
  sofa.add(box(0.55, 0.5, 0.16, 0xf2d492, -0.7, 0.85, -0.18)); // 쿠션
  sofa.add(box(0.55, 0.5, 0.16, 0xf6c9d4, 0.7, 0.85, -0.18));
  scene.add(tagTouch(sofa, "sofa"));

  // 커피 테이블
  const table = new THREE.Group();
  table.position.set(0.2, 0, 0.9);
  table.add(box(1.5, 0.07, 0.8, 0xa97c50, 0, 0.42, 0));
  for (const [lx, lz] of [
    [-0.65, -0.3],
    [0.65, -0.3],
    [-0.65, 0.3],
    [0.65, 0.3],
  ] as const) {
    table.add(box(0.07, 0.42, 0.07, 0x8a6238, lx, 0.21, lz));
  }
  table.add(box(0.34, 0.05, 0.26, 0xe2604f, -0.3, 0.49, 0)); // 책
  table.add(box(0.3, 0.05, 0.22, 0x4f7fe2, -0.28, 0.54, 0.02));
  scene.add(tagTouch(table, "table"));

  // 책장 (왼쪽 벽)
  const shelf = new THREE.Group();
  shelf.position.set(-6.55, 0, -0.6);
  shelf.rotation.y = Math.PI / 2;
  shelf.add(box(2.2, 2.4, 0.34, 0xa97c50, 0, 1.2, -0.05));
  const bookColors = [0xe2604f, 0x4f7fe2, 0x53b06a, 0xf2b544, 0x9a6ae0, 0xe28bb4, 0x4fb8c9];
  for (let row = 0; row < 4; row++) {
    const y = 0.35 + row * 0.55;
    shelf.add(box(2.0, 0.05, 0.3, 0x8a6238, 0, y, 0.08));
    let x = -0.92;
    let i = row * 3;
    while (x < 0.85) {
      const bw = 0.09 + ((i * 37) % 5) * 0.02;
      shelf.add(box(bw, 0.42, 0.22, bookColors[i % bookColors.length], x + bw / 2, y + 0.24, 0.08));
      x += bw + 0.015;
      i++;
    }
  }
  scene.add(tagTouch(shelf, "bookshelf"));

  // 스탠드 램프 (오른쪽 뒤)
  const lamp = new THREE.Group();
  lamp.position.set(3.6, 0, -4.35);
  lamp.add(box(0.4, 0.06, 0.4, 0x555b6b, 0, 0.03, 0));
  lamp.add(box(0.06, 1.7, 0.06, 0x555b6b, 0, 0.9, 0));
  const shade = new THREE.Mesh(
    new THREE.CylinderGeometry(0.26, 0.36, 0.5, 16, 1, true),
    new THREE.MeshLambertMaterial({ color: 0xffe3b3, emissive: 0xcc8f3d, side: THREE.DoubleSide }),
  );
  shade.position.y = 1.95;
  lamp.add(shade);
  scene.add(tagTouch(lamp, "lamp"));

  // 화분 (창가)
  const plant = new THREE.Group();
  plant.position.set(-6.2, 0, -4.35);
  plant.add(box(0.5, 0.55, 0.5, 0xc96f4a, 0, 0.28, 0));
  const leafMat = mat(0x53b06a);
  for (let i = 0; i < 6; i++) {
    const leaf = new THREE.Mesh(new THREE.ConeGeometry(0.16, 0.85, 6), leafMat);
    const a = (i / 6) * Math.PI * 2;
    leaf.position.set(Math.sin(a) * 0.16, 0.95, Math.cos(a) * 0.16);
    leaf.rotation.set(Math.cos(a) * 0.45, 0, Math.sin(a) * 0.45);
    leaf.castShadow = true;
    plant.add(leaf);
  }
  scene.add(tagTouch(plant, "plant"));

  // 벽 액자
  const frameArt = new THREE.Group();
  frameArt.position.set(0.2, 2.7, -D / 2 + 0.1);
  frameArt.add(box(1.15, 0.85, 0.05, 0x8a6238, 0, 0, 0));
  frameArt.add(box(1.0, 0.7, 0.06, 0xbfe0f2, 0, 0, 0.01));
  frameArt.add(box(0.3, 0.3, 0.07, 0xffe27a, 0.25, 0.12, 0.01));
  frameArt.add(box(0.7, 0.22, 0.07, 0x7fae8e, -0.1, -0.2, 0.01));
  scene.add(tagTouch(frameArt, "wall"));

  // 벽시계
  const clock = new THREE.Group();
  clock.position.set(5.6, 3.0, -D / 2 + 0.1);
  const clockFace = new THREE.Mesh(
    new THREE.CylinderGeometry(0.34, 0.34, 0.05, 24),
    mat(0xffffff),
  );
  clockFace.rotation.x = Math.PI / 2;
  clock.add(clockFace);
  const hourHand = box(0.04, 0.18, 0.02, 0x333a4a, 0, 0.06, 0.04);
  const minHand = box(0.03, 0.26, 0.02, 0x333a4a, 0.08, 0.08, 0.04);
  minHand.rotation.z = -0.9;
  clock.add(hourHand, minHand);
  scene.add(tagTouch(clock, "wall"));

  // ===== 큰 원룸 가구 (둘레 배치, 중앙 동선/bounds 비움) =====
  const cyl = (r1: number, r2: number, h: number, color: number, x: number, y: number, z: number) => {
    const m = new THREE.Mesh(new THREE.CylinderGeometry(r1, r2, h, 18), mat(color));
    m.position.set(x, y, z); m.castShadow = true; m.receiveShadow = true; return m;
  };
  const ballM = (r: number, color: number, x: number, y: number, z: number) => {
    const m = new THREE.Mesh(new THREE.SphereGeometry(r, 20, 16), mat(color));
    m.position.set(x, y, z); m.castShadow = true; return m;
  };

  // 침대 (왼쪽 벽 앞쪽): 프레임/매트리스/이불/베개/헤드보드
  const bed = new THREE.Group(); bed.position.set(-5.3, 0, 3.0); bed.rotation.y = Math.PI / 2;
  bed.add(box(2.0, 0.32, 3.1, 0x8a6238, 0, 0.22, 0));
  bed.add(box(1.85, 0.28, 2.95, 0xf7f3ea, 0, 0.5, 0));
  bed.add(box(1.9, 0.16, 1.9, 0xa8c8e8, 0, 0.62, 0.45)); // 이불
  bed.add(box(1.9, 0.1, 0.5, 0xf6c9d4, 0, 0.66, 1.15)); // 이불 끝단
  bed.add(box(0.75, 0.18, 0.45, 0xffffff, -0.45, 0.68, -1.15)); // 베개
  bed.add(box(0.75, 0.18, 0.45, 0xffffff, 0.45, 0.68, -1.15));
  bed.add(box(2.0, 1.15, 0.14, 0xa97c50, 0, 0.75, -1.58)); // 헤드보드
  scene.add(tagTouch(bed, "bed"));
  // 협탁 + 작은 램프
  const night = new THREE.Group(); night.position.set(-6.45, 0, 1.15);
  night.add(box(0.62, 0.55, 0.5, 0xa97c50, 0, 0.28, 0));
  night.add(box(0.5, 0.06, 0.4, 0x8a6238, 0, 0.58, 0));
  night.add(cyl(0.05, 0.07, 0.3, 0x555b6b, 0, 0.76, 0));
  night.add(cyl(0.14, 0.19, 0.24, 0xffe3b3, 0, 0.98, 0));
  scene.add(tagTouch(night, "nightstand"));

  // 책상+의자+모니터 (오른쪽 뒤 벽)
  const desk = new THREE.Group(); desk.position.set(5.7, 0, -4.35);
  desk.add(box(2.4, 0.08, 0.95, 0xc9a06c, 0, 0.78, 0));
  for (const [lx, lz] of [[-1.1, -0.38], [1.1, -0.38], [-1.1, 0.38], [1.1, 0.38]] as const)
    desk.add(box(0.07, 0.78, 0.07, 0x8a6238, lx, 0.39, lz));
  desk.add(box(1.05, 0.65, 0.05, 0x22262f, -0.25, 1.28, -0.3)); // 모니터
  desk.add(box(0.95, 0.55, 0.06, 0x9fd4f2, -0.25, 1.28, -0.29));
  desk.add(box(0.12, 0.32, 0.08, 0x333a4a, -0.25, 0.94, -0.3));
  desk.add(box(0.85, 0.04, 0.3, 0x333a4a, -0.25, 0.84, 0.08)); // 키보드
  desk.add(box(0.42, 0.55, 0.8, 0x555b6b, 0.85, 0.45, 0)); // PC 본체
  desk.add(box(0.3, 0.06, 0.22, 0xe2604f, 0.55, 0.85, 0.15)); // 책
  const mug = cyl(0.06, 0.05, 0.12, 0xf2b544, 0.25, 0.88, 0.2); desk.add(mug);
  scene.add(tagTouch(desk, "desk"));
  const chair = new THREE.Group(); chair.position.set(5.45, 0, -3.35); chair.rotation.y = Math.PI;
  chair.add(box(0.58, 0.09, 0.55, 0x4f7fe2, 0, 0.52, 0));
  chair.add(box(0.58, 0.75, 0.09, 0x4f7fe2, 0, 1.0, -0.26));
  chair.add(cyl(0.045, 0.045, 0.5, 0x555b6b, 0, 0.26, 0));
  chair.add(cyl(0.32, 0.36, 0.06, 0x333a4a, 0, 0.05, 0));
  scene.add(tagTouch(chair, "desk"));

  // TV + TV장 (뒤 벽 가운데-오른쪽, 소파 앞 시선)
  const tv = new THREE.Group(); tv.position.set(1.6, 0, -2.55);
  tv.add(box(2.3, 0.42, 0.5, 0xa97c50, 0, 0.24, 0));
  tv.add(box(0.9, 0.3, 0.04, 0x8a6238, -0.55, 0.24, 0.26));
  tv.add(box(0.9, 0.3, 0.04, 0x8a6238, 0.55, 0.24, 0.26));
  tv.add(box(1.9, 1.08, 0.07, 0x161a22, 0, 1.12, 0));
  // TV 화면: 구름이 흘러가는 캔버스 텍스처 (시간에 따라 변함)
  const tvCanvas = document.createElement("canvas");
  tvCanvas.width = 512; tvCanvas.height = 288;
  const tvCtx = tvCanvas.getContext("2d")!;
  const tvTex = new THREE.CanvasTexture(tvCanvas);
  const tvScreen = new THREE.Mesh(
    new THREE.PlaneGeometry(1.76, 0.94),
    new THREE.MeshBasicMaterial({ map: tvTex }),
  );
  tvScreen.position.set(0, 1.12, 0.045);
  tv.add(tvScreen);
  let tvLastDraw = -1;
  function drawTv(t: number) {
    if (t - tvLastDraw < 0.12) return; // 약 8fps로 갱신 (부하 절약)
    tvLastDraw = t;
    const W2 = 512, H2 = 288;
    // 채널처럼 천천히 바뀌는 하늘 색조
    const hue = 205 + Math.sin(t * 0.05) * 28;
    const grad = tvCtx.createLinearGradient(0, 0, 0, H2);
    grad.addColorStop(0, `hsl(${hue}, 75%, 68%)`);
    grad.addColorStop(1, `hsl(${hue + 18}, 80%, 86%)`);
    tvCtx.fillStyle = grad;
    tvCtx.fillRect(0, 0, W2, H2);
    // 해
    tvCtx.fillStyle = "#ffe27a";
    tvCtx.beginPath();
    tvCtx.arc(410 + Math.sin(t * 0.1) * 18, 62, 34, 0, Math.PI * 2);
    tvCtx.fill();
    // 흘러가는 구름들
    tvCtx.fillStyle = "rgba(255,255,255,0.92)";
    for (let i = 0; i < 6; i++) {
      const speed = 14 + i * 5;
      const cx = ((t * speed + i * 137) % (W2 + 220)) - 110;
      const cy = 38 + (i % 3) * 46 + Math.sin(t * 0.7 + i) * 5;
      const r = 24 + (i % 3) * 9;
      tvCtx.beginPath();
      tvCtx.arc(cx, cy, r, 0, Math.PI * 2);
      tvCtx.arc(cx + r * 0.9, cy + 5, r * 0.75, 0, Math.PI * 2);
      tvCtx.arc(cx - r * 0.9, cy + 6, r * 0.7, 0, Math.PI * 2);
      tvCtx.fill();
    }
    // 언덕
    tvCtx.fillStyle = "#7fae8e";
    tvCtx.beginPath();
    tvCtx.ellipse(120, H2 + 30, 260, 95, 0, Math.PI, Math.PI * 2);
    tvCtx.fill();
    tvCtx.fillStyle = "#679a76";
    tvCtx.beginPath();
    tvCtx.ellipse(420, H2 + 40, 280, 105, 0, Math.PI, Math.PI * 2);
    tvCtx.fill();
    tvTex.needsUpdate = true;
  }
  drawTv(0);
  scene.add(tagTouch(tv, "tv"));

  // 옷장 (왼쪽 벽 뒤쪽)
  const wardrobe = new THREE.Group(); wardrobe.position.set(-6.55, 0, -3.3); wardrobe.rotation.y = Math.PI / 2;
  wardrobe.add(box(2.0, 2.7, 0.65, 0xd8c8ab, 0, 1.35, 0));
  wardrobe.add(box(0.04, 2.5, 0.04, 0xb8a888, 0, 1.35, 0.34));
  wardrobe.add(ballM(0.045, 0x8a6238, -0.14, 1.3, 0.36));
  wardrobe.add(ballM(0.045, 0x8a6238, 0.14, 1.3, 0.36));
  wardrobe.add(box(2.05, 0.12, 0.7, 0xc9b896, 0, 2.76, 0));
  scene.add(tagTouch(wardrobe, "wardrobe"));

  // 주방 코너 (오른쪽 앞): 싱크대/가스레인지/냉장고/상부장
  const kitchen = new THREE.Group(); kitchen.position.set(6.15, 0, 2.9); kitchen.rotation.y = -Math.PI / 2;
  kitchen.add(box(3.4, 0.92, 0.85, 0xe8e2d4, 0, 0.46, 0));
  kitchen.add(box(3.5, 0.07, 0.92, 0x9aa3ad, 0, 0.96, 0)); // 상판
  kitchen.add(box(0.95, 0.06, 0.6, 0x6b7480, -0.95, 1.0, 0)); // 싱크
  kitchen.add(cyl(0.035, 0.035, 0.42, 0xb8c0c8, -0.95, 1.22, -0.28)); // 수전
  kitchen.add(box(0.85, 0.05, 0.65, 0x2c313a, 0.35, 1.0, 0)); // 인덕션
  for (const [bx, bz] of [[0.15, -0.16], [0.55, -0.16], [0.15, 0.16], [0.55, 0.16]] as const)
    kitchen.add(cyl(0.11, 0.11, 0.02, 0x454c58, bx, 1.03, bz));
  kitchen.add(cyl(0.17, 0.15, 0.2, 0xc96f4a, 0.35, 1.13, -0.16)); // 냄비
  kitchen.add(box(1.0, 1.05, 0.5, 0xf0e9da, -0.8, 2.55, -0.15)); // 상부장
  kitchen.add(box(1.0, 1.05, 0.5, 0xf0e9da, 0.35, 2.55, -0.15));
  kitchen.add(box(0.95, 1.95, 0.85, 0xdfe6ec, 1.55, 0.98, 0)); // 냉장고
  kitchen.add(box(0.04, 0.7, 0.05, 0x9aa3ad, 1.14, 1.35, 0.44));
  scene.add(tagTouch(kitchen, "kitchen"));

  // 식탁 + 의자 2개 (오른쪽 앞, 주방 옆)
  const dining = new THREE.Group(); dining.position.set(4.9, 0, 3.6);
  dining.add(cyl(0.85, 0.85, 0.07, 0xc9a06c, 0, 0.76, 0));
  dining.add(cyl(0.07, 0.09, 0.74, 0x8a6238, 0, 0.38, 0));
  dining.add(cyl(0.4, 0.45, 0.06, 0x8a6238, 0, 0.04, 0));
  dining.add(cyl(0.2, 0.14, 0.09, 0xf7f3ea, 0.25, 0.84, 0.15)); // 그릇
  dining.add(ballM(0.09, 0xe2604f, -0.2, 0.86, -0.1)); // 사과
  dining.add(ballM(0.09, 0xf2b544, -0.35, 0.86, 0.08));
  scene.add(tagTouch(dining, "dining"));
  for (const [cx, cz, ry] of [[4.9, 2.45, 0], [4.9, 4.75, Math.PI]] as const) {
    const dc = new THREE.Group(); dc.position.set(cx, 0, cz); dc.rotation.y = ry;
    dc.add(box(0.52, 0.07, 0.5, 0xa97c50, 0, 0.48, 0));
    dc.add(box(0.52, 0.6, 0.07, 0xa97c50, 0, 0.85, -0.24));
    for (const [lx, lz] of [[-0.21, -0.2], [0.21, -0.2], [-0.21, 0.2], [0.21, 0.2]] as const)
      dc.add(box(0.06, 0.48, 0.06, 0x8a6238, lx, 0.24, lz));
    scene.add(tagTouch(dc, "dining"));
  }

  // 소품: 바닥 쿠션, 작은 화분, 거울, 천장등, 벽 선반
  const cushion = ballM(0.42, 0xf2d492, -2.6, 0.22, 2.9); cushion.scale.y = 0.55; scene.add(tagTouch(cushion, "cushion"));
  const cushion2 = ballM(0.38, 0xa8c8e8, -1.75, 0.2, 3.35); cushion2.scale.y = 0.55; scene.add(tagTouch(cushion2, "cushion"));
  const plant2 = new THREE.Group(); plant2.position.set(6.45, 0, -1.6);
  plant2.add(cyl(0.3, 0.24, 0.5, 0xc96f4a, 0, 0.25, 0));
  for (let i = 0; i < 5; i++) {
    const leaf = ballM(0.3, 0x53b06a, Math.sin(i * 1.26) * 0.2, 0.85 + (i % 2) * 0.22, Math.cos(i * 1.26) * 0.2);
    leaf.scale.y = 1.25; plant2.add(leaf);
  }
  scene.add(tagTouch(plant2, "plant2"));
  const mirror = new THREE.Group(); mirror.position.set(-6.9, 1.7, 2.2); mirror.rotation.y = Math.PI / 2;
  mirror.add(box(0.95, 1.7, 0.06, 0x8a6238, 0, 0, 0));
  mirror.add(box(0.82, 1.57, 0.07, 0xcfe4f2, 0, 0, 0.005));
  scene.add(tagTouch(mirror, "mirror"));
  const ceil = new THREE.Group(); ceil.position.set(0, H - 0.05, 0.4);
  ceil.add(cyl(0.03, 0.03, 0.5, 0x555b6b, 0, -0.2, 0));
  ceil.add(cyl(0.55, 0.75, 0.42, 0xfff0d0, 0, -0.62, 0));
  scene.add(ceil);
  const ceilLight = new THREE.PointLight(0xffe8c0, 14, 13, 1.6);
  ceilLight.position.set(0, H - 0.85, 0.4);
  scene.add(ceilLight);
  const wallShelf = new THREE.Group(); wallShelf.position.set(-1.2, 2.55, -D / 2 + 0.28);
  wallShelf.add(box(1.7, 0.06, 0.42, 0xa97c50, 0, 0, 0));
  wallShelf.add(box(0.24, 0.36, 0.28, 0xe2604f, -0.55, 0.21, 0));
  wallShelf.add(box(0.2, 0.3, 0.26, 0x4f7fe2, -0.28, 0.18, 0));
  wallShelf.add(cyl(0.13, 0.1, 0.24, 0xc96f4a, 0.45, 0.15, 0));
  wallShelf.add(ballM(0.2, 0x53b06a, 0.45, 0.42, 0));
  scene.add(tagTouch(wallShelf, "wallshelf"));


  function animate(t: number) {
    drawTv(t);
    clouds.forEach((cloud, i) => {
      // 구름 반경(±0.41)이 창틀(±1.6) 밖으로 나가지 않도록 [-1.15, +1.15] 안에서 순환
      cloud.position.x = -1.15 + ((t * 0.06 * (1 + i * 0.25) + i * 0.85) % 2.3);
    });
    const now = new Date();
    const mins = now.getMinutes() + now.getSeconds() / 60;
    const hours = (now.getHours() % 12) + mins / 60;
    minHand.rotation.z = -(mins / 60) * Math.PI * 2;
    minHand.position.set(Math.sin((mins / 60) * Math.PI * 2) * 0.1, Math.cos((mins / 60) * Math.PI * 2) * 0.1, 0.04);
    hourHand.rotation.z = -(hours / 12) * Math.PI * 2;
    hourHand.position.set(Math.sin((hours / 12) * Math.PI * 2) * 0.07, Math.cos((hours / 12) * Math.PI * 2) * 0.07, 0.04);
  }

  function setTimeOfDay(tod: TimeOfDay) {
    const skyMat = sky.material as THREE.MeshBasicMaterial;
    const sunMat = sunBall.material as THREE.MeshBasicMaterial;
    if (tod === "morning") {
      scene.background = new THREE.Color(0x1f2433);
      ambient.color.setHex(0xfff5e8); ambient.intensity = 0.9;
      sun.color.setHex(0xfff0cc); sun.intensity = 1.65;
      lampLight.intensity = 8; ceilLight.intensity = 10;
      skyMat.color.setHex(0x9fd4f2); sunMat.color.setHex(0xffe27a);
      sunBall.visible = true;
    } else if (tod === "day") {
      scene.background = new THREE.Color(0x1a1d26);
      ambient.color.setHex(0xfff2e0); ambient.intensity = 0.85;
      sun.color.setHex(0xffe8c0); sun.intensity = 1.6;
      lampLight.intensity = 10; ceilLight.intensity = 12;
      skyMat.color.setHex(0x8ecdf2); sunMat.color.setHex(0xffe27a);
      sunBall.visible = true;
    } else if (tod === "sunset") {
      scene.background = new THREE.Color(0x231a24);
      ambient.color.setHex(0xffd4b8); ambient.intensity = 0.72;
      sun.color.setHex(0xff9e68); sun.intensity = 1.35;
      lampLight.intensity = 16; ceilLight.intensity = 16;
      skyMat.color.setHex(0xf29f74); sunMat.color.setHex(0xff6f4a);
      sunBall.visible = true;
    } else {
      scene.background = new THREE.Color(0x10131c);
      ambient.color.setHex(0x9ab0d8); ambient.intensity = 0.45;
      sun.color.setHex(0x7c96c8); sun.intensity = 0.45;
      lampLight.intensity = 22; ceilLight.intensity = 20;
      skyMat.color.setHex(0x1c2540); sunMat.color.setHex(0xf6ebc1);
      sunBall.visible = true;
    }
  }

  function dispose() {
    tvTex.dispose();
    scene.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        obj.geometry.dispose();
        const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
        mats.forEach((m) => m.dispose());
      }
    });
  }

  return {
    scene,
    touchTargets,
    animate,
    setTimeOfDay,
    dispose,
    bounds: { minX: -4.1, maxX: 4.1, minZ: -1.75, maxZ: 3.1 }, // 가구 둘레를 비운 중앙 동선
  };
}
