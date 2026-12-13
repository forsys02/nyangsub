// 공원산책 / 커피수다 씬 — 거실(room.ts)과 같은 RoomScene 인터페이스.
// 개인정보 없음: 전부 프리미티브 소품.
import * as THREE from "three";
import type { RoomScene, TimeOfDay } from "./room";

function mat(color: number): THREE.MeshLambertMaterial {
  return new THREE.MeshLambertMaterial({ color });
}
function box(w: number, h: number, d: number, color: number, x = 0, y = 0, z = 0): THREE.Mesh {
  const m = new THREE.Mesh(new THREE.BoxGeometry(w, h, d), mat(color));
  m.position.set(x, y, z);
  m.castShadow = true;
  m.receiveShadow = true;
  return m;
}
function ball(r: number, color: number, x = 0, y = 0, z = 0): THREE.Mesh {
  const m = new THREE.Mesh(new THREE.SphereGeometry(r, 20, 14), mat(color));
  m.position.set(x, y, z);
  m.castShadow = true;
  return m;
}
function cyl(rt: number, rb: number, h: number, color: number, x = 0, y = 0, z = 0): THREE.Mesh {
  const m = new THREE.Mesh(new THREE.CylinderGeometry(rt, rb, h, 18), mat(color));
  m.position.set(x, y, z);
  m.castShadow = true;
  m.receiveShadow = true;
  return m;
}

function baseScene(bg: number, ambientIntensity: number, sunColor: number, sunPos: [number, number, number]) {
  const scene = new THREE.Scene();
  scene.background = new THREE.Color(bg);
  const ambient = new THREE.AmbientLight(0xffffff, ambientIntensity);
  scene.add(ambient);
  const sun = new THREE.DirectionalLight(sunColor, 1.7);
  sun.position.set(...sunPos);
  sun.castShadow = true;
  sun.shadow.mapSize.set(1024, 1024);
  sun.shadow.camera.left = -8; sun.shadow.camera.right = 8;
  sun.shadow.camera.top = 8; sun.shadow.camera.bottom = -8;
  scene.add(sun);
  const touchTargets: THREE.Object3D[] = [];
  function tagTouch<T extends THREE.Object3D>(obj: T, touchId: string): T {
    obj.traverse((o) => { o.userData.touchId = touchId; });
    touchTargets.push(obj);
    return obj;
  }
  function dispose() {
    scene.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        obj.geometry.dispose();
        const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
        mats.forEach((m) => m.dispose());
      }
    });
  }
  return { scene, ambient, sun, touchTargets, tagTouch, dispose };
}

function cloud(x: number, y: number, z: number, s = 1): THREE.Group {
  const g = new THREE.Group();
  const cm = new THREE.MeshBasicMaterial({ color: 0xffffff });
  for (const [cx, cy, r] of [[0, 0, 0.5], [0.55, -0.1, 0.38], [-0.55, -0.1, 0.36], [0.2, 0.22, 0.36]] as const) {
    const puff = new THREE.Mesh(new THREE.SphereGeometry(r, 16, 12), cm);
    puff.position.set(cx, cy, 0);
    puff.scale.y = 0.62;
    g.add(puff);
  }
  g.position.set(x, y, z);
  g.scale.setScalar(s);
  return g;
}

function tree(x: number, z: number, s = 1, leaf = 0x5da85f): THREE.Group {
  const g = new THREE.Group();
  g.add(cyl(0.14, 0.2, 1.6, 0x8a6238, 0, 0.8, 0));
  g.add(ball(0.95, leaf, 0, 2.2, 0));
  g.add(ball(0.7, leaf, 0.6, 1.8, 0.2));
  g.add(ball(0.65, 0x74bc72, -0.6, 1.9, -0.15));
  // 사과 열매 몇 개
  for (const [ax, ay, az] of [[0.7, 2.0, 0.55], [-0.75, 2.3, 0.4], [0.1, 1.55, 0.8]] as const) {
    g.add(ball(0.09, 0xe5484d, ax, ay, az));
  }
  g.position.set(x, 0, z);
  g.scale.setScalar(s);
  return g;
}

// ---- 공원산책 ----
export function buildPark(): RoomScene {
  const { scene, ambient, sun, touchTargets, tagTouch, dispose } = baseScene(0x9fd4f2, 0.95, 0xfff3c4, [-5, 8, 3]);

  // 잔디 바닥 (체크 무늬)
  for (let i = 0; i < 14; i++) {
    for (let j = 0; j < 10; j++) {
      const shade = (i + j) % 2 === 0 ? 0x8fce7a : 0x7fc46c;
      const tile = box(1, 0.1, 1, shade, -6.5 + i, -0.05, -4.5 + j);
      tile.castShadow = false;
      scene.add(tile);
    }
  }
  // 산책로 (가로로 길게, 살짝 굽은 느낌으로 두 줄)
  for (let i = 0; i < 14; i++) {
    const z = Math.sin(i * 0.55) * 0.7 + 0.6;
    const path = box(1.02, 0.12, 1.7, i % 2 ? 0xe8d9b8 : 0xdfcb9f, -6.5 + i, -0.03, z);
    path.castShadow = false;
    scene.add(tagTouch(path, "path"));
  }
  // 연못
  const pond = cyl(1.5, 1.5, 0.08, 0x7fc4e8, 4.6, 0.0, -3.2);
  pond.scale.z = 0.72;
  scene.add(tagTouch(pond, "pond"));
  const duck = new THREE.Group();
  duck.add(ball(0.22, 0xffffff, 0, 0.16, 0));
  duck.add(ball(0.14, 0xffffff, 0.18, 0.34, 0));
  duck.add(box(0.16, 0.05, 0.1, 0xf2a03d, 0.34, 0.32, 0));
  duck.position.set(4.3, 0.05, -3.2);
  scene.add(tagTouch(duck, "pond"));

  // 나무들
  const treeSpots: [number, number, number][] = [
    [-6, -3.8, 1.15], [-3.4, -4.1, 0.95], [-0.6, -4.2, 1.25], [2.2, -4.0, 0.9],
    [-6.2, 3.9, 1.0], [6.3, 3.6, 1.1], [6.4, -0.6, 0.85], [-6.4, 0.4, 0.8],
  ];
  treeSpots.forEach(([x, z, s], i) => scene.add(tagTouch(tree(x, z, s, i % 3 === 2 ? 0xf2a9c4 : 0x5da85f), "tree")));

  // 벤치 2개
  function bench(x: number, z: number, rotY: number): THREE.Group {
    const g = new THREE.Group();
    for (let i = 0; i < 3; i++) g.add(box(1.9, 0.07, 0.16, 0xa97c50, 0, 0.48, -0.18 + i * 0.18));
    for (let i = 0; i < 2; i++) g.add(box(1.9, 0.14, 0.06, 0xa97c50, 0, 0.78 + i * 0.24, -0.3));
    g.add(box(0.09, 0.48, 0.5, 0x4a4f57, -0.8, 0.24, 0));
    g.add(box(0.09, 0.48, 0.5, 0x4a4f57, 0.8, 0.24, 0));
    g.position.set(x, 0, z);
    g.rotation.y = rotY;
    return g;
  }
  scene.add(tagTouch(bench(-3.2, -2.2, 0.25), "bench"));
  scene.add(tagTouch(bench(2.8, 2.9, Math.PI + 0.2), "bench"));

  // 가로등 2개
  function lamp(x: number, z: number): THREE.Group {
    const g = new THREE.Group();
    g.add(cyl(0.06, 0.09, 2.6, 0x3d434c, 0, 1.3, 0));
    const bulb = ball(0.19, 0xfff2b8, 0, 2.75, 0);
    (bulb.material as THREE.MeshLambertMaterial).emissive = new THREE.Color(0xffdf8a);
    g.add(bulb);
    g.add(cyl(0.02, 0.3, 0.22, 0x3d434c, 0, 3.0, 0));
    const light = new THREE.PointLight(0xffe9b0, 5, 6, 1.8);
    light.position.set(0, 2.7, 0);
    g.add(light);
    g.position.set(x, 0, z);
    return g;
  }
  scene.add(tagTouch(lamp(-5.2, 1.9), "parklamp"));
  scene.add(tagTouch(lamp(5.4, -1.7), "parklamp"));

  // 꽃밭 + 울타리 + 피크닉 매트/바구니
  for (let i = 0; i < 26; i++) {
    const fx = -6.4 + Math.random() * 12.8;
    const fz = -4.5 + Math.random() * 1.1;
    const colors = [0xf2798f, 0xf2d492, 0xffffff, 0xb79ced];
    scene.add(ball(0.09, colors[i % colors.length], fx, 0.16, fz));
    scene.add(cyl(0.02, 0.02, 0.18, 0x4e9a51, fx, 0.07, fz));
  }
  for (let i = 0; i < 15; i++) {
    scene.add(box(0.09, 0.55, 0.05, 0xffffff, -6.6 + i * 0.95, 0.28, -4.75));
  }
  scene.add(box(13.6, 0.07, 0.05, 0xffffff, 0, 0.42, -4.75));
  const picnic = new THREE.Group();
  const mat1 = box(2.2, 0.04, 1.7, 0xf2798f, 0, 0.03, 0); mat1.castShadow = false; picnic.add(mat1);
  const mat2 = box(2.2, 0.045, 0.28, 0xffffff, 0, 0.035, 0); mat2.castShadow = false; picnic.add(mat2);
  picnic.add(box(0.55, 0.34, 0.4, 0xc98a4b, 0.65, 0.2, -0.35)); // 바구니
  picnic.add(box(0.58, 0.07, 0.43, 0xa97c50, 0.65, 0.4, -0.35));
  picnic.add(cyl(0.16, 0.16, 0.05, 0xffffff, -0.5, 0.08, 0.3)); // 접시
  picnic.add(ball(0.1, 0xe5484d, -0.5, 0.16, 0.3)); // 사과
  picnic.position.set(-4.6, 0, 3.1);
  picnic.rotation.y = 0.3;
  scene.add(tagTouch(picnic, "picnic"));

  // 해 + 구름 (움직임)
  const sunBall = new THREE.Mesh(new THREE.CircleGeometry(0.75, 28), new THREE.MeshBasicMaterial({ color: 0xffe27a }));
  sunBall.position.set(5.6, 5.6, -7.5);
  scene.add(sunBall);
  const clouds = [cloud(-4.5, 5.2, -6.5, 1.2), cloud(0.5, 5.9, -7, 1.5), cloud(4.2, 4.8, -6, 0.9), cloud(-1.8, 4.5, -5.5, 0.75)];
  clouds.forEach((c) => scene.add(c));
  // 나비
  const butterfly = new THREE.Group();
  const wingL = box(0.22, 0.02, 0.16, 0xf2a9c4, -0.12, 0, 0);
  const wingR = box(0.22, 0.02, 0.16, 0xf2a9c4, 0.12, 0, 0);
  butterfly.add(wingL, wingR);
  scene.add(butterfly);

  const animate = (t: number) => {
    clouds.forEach((c, i) => {
      c.position.x += Math.sin(t * 0.05 + i * 2) * 0.0016 + 0.0022;
      if (c.position.x > 8) c.position.x = -8;
    });
    duck.position.x = 4.3 + Math.sin(t * 0.35) * 0.55;
    duck.position.z = -3.2 + Math.cos(t * 0.35) * 0.3;
    duck.rotation.y = -t * 0.35;
    butterfly.position.set(Math.sin(t * 0.5) * 3.4, 1.5 + Math.sin(t * 2.2) * 0.35, 1.8 + Math.cos(t * 0.42) * 1.6);
    wingL.rotation.z = Math.sin(t * 14) * 0.75;
    wingR.rotation.z = -Math.sin(t * 14) * 0.75;
  };
  const setTimeOfDay = (tod: TimeOfDay) => {
    const sunMat = sunBall.material as THREE.MeshBasicMaterial;
    if (tod === "morning") {
      scene.background = new THREE.Color(0xaadcf5);
      ambient.color.setHex(0xfff6ea); ambient.intensity = 0.95;
      sun.color.setHex(0xfff4d0); sun.intensity = 1.65;
      sunMat.color.setHex(0xffe27a);
    } else if (tod === "day") {
      scene.background = new THREE.Color(0x9fd4f2);
      ambient.color.setHex(0xffffff); ambient.intensity = 0.95;
      sun.color.setHex(0xfff3c4); sun.intensity = 1.7;
      sunMat.color.setHex(0xffe27a);
    } else if (tod === "sunset") {
      scene.background = new THREE.Color(0xf2a57c);
      ambient.color.setHex(0xffd2b5); ambient.intensity = 0.8;
      sun.color.setHex(0xff9458); sun.intensity = 1.45;
      sunMat.color.setHex(0xff6b42);
    } else {
      scene.background = new THREE.Color(0x1b243b);
      ambient.color.setHex(0x9bb2d8); ambient.intensity = 0.5;
      sun.color.setHex(0x8aa4d6); sun.intensity = 0.55;
      sunMat.color.setHex(0xf6ebc1);
    }
  };
  return {
    scene,
    touchTargets,
    animate,
    setTimeOfDay,
    dispose,
    bounds: { minX: -6.2, maxX: 6.2, minZ: -4.1, maxZ: 4.3 },
    // 산책/강아지 이동이 나무·벤치·연못·피크닉 매트를 관통하지 않게 한다.
    obstacles: [
      ...treeSpots.map(([x, z, s]) => ({ x, z, r: 0.5 * s })),
      { x: -3.2, z: -2.2, r: 0.9 }, // 벤치 1
      { x: 2.8, z: 2.9, r: 0.9 }, // 벤치 2
      { x: 4.6, z: -3.2, r: 1.15 }, // 연못
      { x: -4.6, z: 3.1, r: 1.2 }, // 피크닉 매트
      { x: -5.2, z: 1.9, r: 0.3 }, // 가로등
      { x: 5.4, z: -1.7, r: 0.3 },
    ],
  };
}

// ---- 커피수다 (카페) ----
export function buildCafe(): RoomScene {
  const { scene, ambient, sun, touchTargets, tagTouch, dispose } = baseScene(0x2a2118, 0.8, 0xffe2b8, [-4, 6, 2]);
  const W = 14, D = 10, H = 4.0;

  // 바닥: 따뜻한 타일
  for (let i = 0; i < W; i++) {
    for (let j = 0; j < D; j++) {
      const shade = (i + j) % 2 === 0 ? 0xd9b98c : 0xcda878;
      const tile = box(1, 0.1, 1, shade, -W / 2 + 0.5 + i, -0.05, -D / 2 + 0.5 + j);
      tile.castShadow = false;
      scene.add(tile);
    }
  }
  // 벽 (뒤/왼쪽)
  const backWall = box(W, H, 0.15, 0xf6e3c8, 0, H / 2, -D / 2); backWall.castShadow = false; scene.add(backWall);
  const leftWall = box(0.15, H, D, 0xeed9ba, -W / 2, H / 2, 0); leftWall.castShadow = false; scene.add(leftWall);
  scene.add(box(W, 0.9, 0.06, 0x9a6a4a, 0, 0.45, -D / 2 + 0.1)); // 하단 목재 패널

  // 큰 창문 (뒤쪽 벽 오른쪽): 거리 풍경 + 구름
  const win = new THREE.Group();
  win.position.set(3.4, 2.25, -D / 2 + 0.09);
  const sky = new THREE.Mesh(new THREE.PlaneGeometry(4.6, 2.5), new THREE.MeshBasicMaterial({ color: 0xaadcf5 }));
  win.add(sky);
  const winClouds = [cloud(-1.4, 0.7, 0.02, 0.55), cloud(1.2, 0.95, 0.02, 0.45)];
  winClouds.forEach((c) => win.add(c));
  for (const [bx, bh, bc] of [[-1.9, 1.1, 0xd9c8e8], [-0.9, 1.5, 0xc8d9e8], [0.4, 1.0, 0xe8d9c8], [1.6, 1.7, 0xd9e8c8]] as const) {
    const b = new THREE.Mesh(new THREE.PlaneGeometry(0.85, bh), new THREE.MeshBasicMaterial({ color: bc }));
    b.position.set(bx, -1.25 + bh / 2, 0.015);
    win.add(b);
  }
  win.add(box(4.8, 0.1, 0.08, 0x7a5230, 0, 1.3, 0.04));
  win.add(box(4.8, 0.1, 0.08, 0x7a5230, 0, -1.3, 0.04));
  win.add(box(0.1, 2.7, 0.08, 0x7a5230, -2.35, 0, 0.04));
  win.add(box(0.1, 2.7, 0.08, 0x7a5230, 2.35, 0, 0.04));
  win.add(box(0.06, 2.5, 0.06, 0x7a5230, 0, 0, 0.04));
  scene.add(tagTouch(win, "cafewindow"));

  // 메뉴판 (뒤쪽 벽 왼쪽)
  const menu = new THREE.Group();
  menu.position.set(-4.2, 2.55, -D / 2 + 0.12);
  menu.add(box(3.4, 1.7, 0.08, 0x3d434c, 0, 0, 0));
  menu.add(box(3.55, 0.09, 0.1, 0x9a6a4a, 0, 0.9, 0));
  menu.add(box(3.55, 0.09, 0.1, 0x9a6a4a, 0, -0.9, 0));
  for (let r = 0; r < 4; r++) {
    menu.add(box(1.7 - (r % 2) * 0.4, 0.09, 0.03, 0xffffff, -0.65, 0.55 - r * 0.36, 0.06));
    menu.add(box(0.55, 0.09, 0.03, 0xf2d492, 1.25, 0.55 - r * 0.36, 0.06));
  }
  const cupIcon = cyl(0.16, 0.12, 0.22, 0xffffff, -1.35, 0.55, 0.08);
  menu.add(cupIcon);
  scene.add(tagTouch(menu, "menu"));

  // 카운터 + 케이크 진열장 + 에스프레소 머신 (왼쪽)
  const counter = new THREE.Group();
  counter.position.set(-5.6, 0, -1.4);
  counter.add(box(1.1, 1.05, 4.6, 0x9a6a4a, 0, 0.53, 0));
  counter.add(box(1.3, 0.08, 4.8, 0x7a5230, 0, 1.1, 0));
  // 진열장 유리 + 케이크들
  const glass = new THREE.Mesh(
    new THREE.BoxGeometry(0.85, 0.55, 1.7),
    new THREE.MeshLambertMaterial({ color: 0xcfe8f5, transparent: true, opacity: 0.35 }),
  );
  glass.position.set(0, 1.42, 1.1);
  counter.add(glass);
  const cakeColors = [0xf2798f, 0xf2d492, 0x8a5a3a, 0xffffff, 0xb79ced, 0xf2a03d];
  cakeColors.forEach((c, i) => {
    const cx = -0.2 + (i % 2) * 0.4;
    const cz = 0.55 + Math.floor(i / 2) * 0.55;
    counter.add(cyl(0.15, 0.15, 0.16, c, cx, 1.24, cz));
    counter.add(ball(0.05, 0xe5484d, cx, 1.37, cz));
  });
  // 에스프레소 머신
  counter.add(box(0.8, 0.62, 0.9, 0xb8bec8, 0, 1.45, -1.5));
  counter.add(box(0.5, 0.18, 0.5, 0x3d434c, 0.12, 1.22, -1.5));
  counter.add(cyl(0.07, 0.055, 0.12, 0xffffff, 0.32, 1.2, -1.5));
  // 컵 선반
  for (let i = 0; i < 4; i++) counter.add(cyl(0.07, 0.055, 0.12, [0xffffff, 0xf2798f, 0x9fd4f2, 0xf2d492][i], 0.25, 1.2, -0.55 + i * 0.24));
  scene.add(tagTouch(counter, "counter"));

  // 테이블 세트 (원형 테이블 + 의자 2 + 커피잔/케이크)
  function tableSet(x: number, z: number, main = false): THREE.Group {
    const g = new THREE.Group();
    g.add(cyl(0.85, 0.85, 0.07, 0xffffff, 0, 0.78, 0));
    g.add(cyl(0.07, 0.07, 0.75, 0x7a5230, 0, 0.38, 0));
    g.add(cyl(0.34, 0.38, 0.06, 0x7a5230, 0, 0.03, 0));
    for (const side of [-1, 1]) {
      const chair = new THREE.Group();
      chair.add(box(0.55, 0.07, 0.55, main ? 0xf2798f : 0x8fb8a8, 0, 0.5, 0));
      chair.add(box(0.55, 0.62, 0.07, main ? 0xf2798f : 0x8fb8a8, 0, 0.85, -0.26));
      for (const [lx, lz] of [[-0.22, -0.22], [0.22, -0.22], [-0.22, 0.22], [0.22, 0.22]] as const) {
        chair.add(box(0.06, 0.5, 0.06, 0x7a5230, lx, 0.25, lz));
      }
      chair.position.set(0, 0, side * 1.25);
      chair.rotation.y = side > 0 ? Math.PI : 0;
      g.add(chair);
    }
    // 커피잔 2 + 케이크 접시 + 꽃병
    for (const side of [-1, 1]) {
      g.add(cyl(0.16, 0.16, 0.025, 0xffffff, 0.28 * side, 0.83, 0.42 * side));
      g.add(cyl(0.1, 0.08, 0.11, 0xffffff, 0.28 * side, 0.89, 0.42 * side));
      g.add(cyl(0.085, 0.085, 0.02, 0x6b4226, 0.28 * side, 0.945, 0.42 * side));
    }
    g.add(cyl(0.2, 0.2, 0.025, 0xffffff, -0.35, 0.83, -0.1));
    g.add(cyl(0.15, 0.15, 0.14, 0xf2798f, -0.35, 0.91, -0.1));
    g.add(ball(0.05, 0xe5484d, -0.35, 1.01, -0.1));
    g.add(cyl(0.06, 0.09, 0.24, 0x9fd4f2, 0.05, 0.94, -0.45));
    g.add(ball(0.11, 0xf2a9c4, 0.05, 1.14, -0.45));
    g.position.set(x, 0, z);
    return g;
  }
  scene.add(tagTouch(tableSet(0.4, 0.9, true), "cafetable"));
  scene.add(tagTouch(tableSet(3.9, -1.9), "cafetable"));
  scene.add(tagTouch(tableSet(-2.6, 2.9), "cafetable"));
  scene.add(tagTouch(tableSet(4.6, 2.7), "cafetable"));

  // 펜던트 조명 3개 (살짝 흔들림)
  const pendants: THREE.Group[] = [];
  for (const [px, pz] of [[0.4, 0.9], [3.9, -1.9], [-2.6, 2.9]] as const) {
    const g = new THREE.Group();
    g.add(cyl(0.02, 0.02, 1.0, 0x3d434c, 0, -0.5, 0));
    g.add(cyl(0.06, 0.34, 0.34, 0xf2a03d, 0, -1.12, 0));
    const bulb = ball(0.11, 0xfff2b8, 0, -1.32, 0);
    (bulb.material as THREE.MeshLambertMaterial).emissive = new THREE.Color(0xffdf8a);
    g.add(bulb);
    const light = new THREE.PointLight(0xffd9a0, 7, 7, 1.8);
    light.position.set(0, -1.4, 0);
    g.add(light);
    g.position.set(px, H, pz);
    pendants.push(g);
    scene.add(g);
  }
  // 벽 액자 + 화분 + 책꽂이
  const frame = new THREE.Group();
  frame.position.set(-6.9, 2.3, 1.8);
  frame.rotation.y = Math.PI / 2;
  frame.add(box(1.5, 1.1, 0.07, 0x7a5230, 0, 0, 0));
  frame.add(box(1.3, 0.9, 0.08, 0xf6c9d4, 0, 0, 0.01));
  frame.add(ball(0.22, 0xf2d492, -0.3, 0.12, 0.07));
  frame.add(box(0.5, 0.3, 0.03, 0x8fb8a8, 0.32, -0.18, 0.07));
  scene.add(tagTouch(frame, "cafeframe"));
  function plant(x: number, z: number): THREE.Group {
    const g = new THREE.Group();
    g.add(cyl(0.3, 0.23, 0.45, 0xc96f4a, 0, 0.23, 0));
    g.add(ball(0.42, 0x5da85f, 0, 0.85, 0));
    g.add(ball(0.3, 0x74bc72, 0.3, 0.65, 0.15));
    g.add(ball(0.28, 0x4e9a51, -0.3, 0.7, -0.1));
    g.position.set(x, 0, z);
    return g;
  }
  scene.add(tagTouch(plant(6.3, -3.9), "cafeplant"));
  scene.add(tagTouch(plant(-6.3, 4.1), "cafeplant"));
  scene.add(tagTouch(plant(6.4, 4.2), "cafeplant"));

  // 커피 스팀 (메인 테이블 잔 위로 살랑)
  const steams: THREE.Mesh[] = [];
  for (let i = 0; i < 3; i++) {
    const s = ball(0.05, 0xffffff, 0.68, 1.05 + i * 0.14, 1.32);
    (s.material as THREE.MeshLambertMaterial).transparent = true;
    (s.material as THREE.MeshLambertMaterial).opacity = 0.55;
    s.castShadow = false;
    steams.push(s);
    scene.add(s);
  }

  const animate = (t: number) => {
    winClouds.forEach((c, i) => {
      c.position.x += 0.0018 + i * 0.0007;
      if (c.position.x > 2.6) c.position.x = -2.6;
    });
    pendants.forEach((p, i) => { p.rotation.z = Math.sin(t * 0.9 + i * 1.7) * 0.045; });
    steams.forEach((s, i) => {
      const ph = (t * 0.45 + i / 3) % 1;
      s.position.y = 1.02 + ph * 0.42;
      s.position.x = 0.68 + Math.sin(t * 2 + i * 2.1) * 0.04;
      s.scale.setScalar(0.7 + ph * 1.1);
      (s.material as THREE.MeshLambertMaterial).opacity = 0.55 * (1 - ph);
    });
  };
  const setTimeOfDay = (tod: TimeOfDay) => {
    const skyMat = sky.material as THREE.MeshBasicMaterial;
    if (tod === "morning" || tod === "day") {
      scene.background = new THREE.Color(0x2a2118);
      ambient.color.setHex(0xffffff); ambient.intensity = 0.82;
      sun.color.setHex(0xffe2b8); sun.intensity = 1.65;
      skyMat.color.setHex(0xaadcf5);
    } else if (tod === "sunset") {
      scene.background = new THREE.Color(0x2d1d18);
      ambient.color.setHex(0xffd4b5); ambient.intensity = 0.72;
      sun.color.setHex(0xff9c66); sun.intensity = 1.35;
      skyMat.color.setHex(0xf2a57c);
    } else {
      scene.background = new THREE.Color(0x161218);
      ambient.color.setHex(0xa8b8dc); ambient.intensity = 0.55;
      sun.color.setHex(0x7c92c2); sun.intensity = 0.6;
      skyMat.color.setHex(0x1b243b);
    }
  };
  return {
    scene,
    touchTargets,
    animate,
    setTimeOfDay,
    dispose,
    bounds: { minX: -4.6, maxX: 6.2, minZ: -3.9, maxZ: 4.3 },
    // 테이블·의자 세트와 화분을 관통하지 않게 한다.
    obstacles: [
      { x: 0.4, z: 0.9, r: 1.15 },
      { x: 3.9, z: -1.9, r: 1.15 },
      { x: -2.6, z: 2.9, r: 1.15 },
      { x: 4.6, z: 2.7, r: 1.15 },
      { x: -5.6, z: -1.4, r: 1.4 }, // 카운터
      { x: 6.3, z: -3.9, r: 0.5 }, // 화분
      { x: -6.3, z: 4.1, r: 0.5 },
      { x: 6.4, z: 4.2, r: 0.5 },
    ],
  };
}
