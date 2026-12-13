// 릴리 3D 모델 — 본섭 SVG 레퍼런스(lily_01_front 등) 기준.
// 금발 트윈테일 + 계단 블록 파란 리본 + 아호게, 3x3 블록 눈, 2칸 분홍 입,
// 남색 블레이저 / 흰 셔츠 / 청록 넥타이 / 남색 플리츠 스커트 /
// 검은 무릎양말 / 갈색 로퍼. 치비 비율, 테두리는 둥글게 다듬음.
import * as THREE from "three";

export const LILY_COLORS = {
  // SVG 팔레트 그대로
  hair: 0xf6c95e,
  hairLight: 0xfce38a,
  hairDark: 0xe5a93b,
  hairShadow: 0xc88824,
  ribbon: 0x35a7df,
  ribbonLight: 0x67c8f5,
  ribbonDark: 0x1e84b8,
  skin: 0xfad5c0,
  skinLight: 0xfde6d8,
  skinShadow: 0xeeb99e,
  eyeDark: 0x1d2842,
  eye: 0x126ca8,
  eyeLight: 0x4cc3f7,
  mouth: 0xf2798f,
  blush: 0xf794a4,
  jacket: 0x1f2b44,
  jacketLight: 0x2c3b59,
  jacketDark: 0x151e31,
  shirt: 0xf4f6fa,
  tie: 0x1b8c8a,
  tieLight: 0x2bb5b0,
  tieDark: 0x126666,
  skirt: 0x1f2b44,
  skirtDark: 0x151e31,
  skirtLight: 0x2c3b59,
  socks: 0x252b3b,
  shoes: 0x6d442b,
  gold: 0xd9a441,
};

function mat(color: number): THREE.MeshLambertMaterial {
  const c = new THREE.Color(color);
  return new THREE.MeshLambertMaterial({
    color,
    emissive: c.clone().multiplyScalar(0.38),
  });
}

function box(w: number, h: number, d: number, color: number, x = 0, y = 0, z = 0): THREE.Mesh {
  const m = new THREE.Mesh(new THREE.BoxGeometry(w, h, d), mat(color));
  m.position.set(x, y, z);
  m.castShadow = true;
  return m;
}

function ball(r: number, color: number, x = 0, y = 0, z = 0): THREE.Mesh {
  const m = new THREE.Mesh(new THREE.SphereGeometry(r, 28, 22), mat(color));
  m.position.set(x, y, z);
  m.castShadow = true;
  return m;
}

// 옷 5벌: 교복 / 원피스 / 후드티 / 잠옷 / 운동복
export const OUTFITS = [
  { name: "교복", top: 0x1f2b44, topLight: 0x2c3b59, accent: 0xf4f6fa, tie: 0x1b8c8a, bottom: 0x1f2b44, bottomDark: 0x151e31, socks: 0x252b3b, shoes: 0x6d442b, skirtScale: [1, 1, 1], tieVisible: true, accentVisible: true },
  { name: "분홍 원피스", top: 0xf2a7c3, topLight: 0xf7c3d8, accent: 0xffffff, tie: 0xe87aa1, bottom: 0xe87aa1, bottomDark: 0xd15f8c, socks: 0xffffff, shoes: 0xc94f7c, skirtScale: [1.18, 1.3, 1.18], tieVisible: false, accentVisible: true },
  { name: "청록 후드티", top: 0x43b5b0, topLight: 0x67c8c2, accent: 0x2b7f7a, tie: 0x2b7f7a, bottom: 0x3a5a8c, bottomDark: 0x2c456e, socks: 0xffffff, shoes: 0xffffff, skirtScale: [0.92, 0.68, 0.92], tieVisible: false, accentVisible: false },
  { name: "하늘 잠옷", top: 0xa7c7f2, topLight: 0xc3d9f8, accent: 0xdbeafe, tie: 0xa7c7f2, bottom: 0xa7c7f2, bottomDark: 0x8ab0e8, socks: 0xfde6d8, shoes: 0xf2a7c3, skirtScale: [1.05, 1.15, 1.05], tieVisible: false, accentVisible: true },
  { name: "운동복", top: 0xe5484d, topLight: 0xf26d72, accent: 0xffffff, tie: 0xe5484d, bottom: 0x2c3b59, bottomDark: 0x1f2b44, socks: 0xffffff, shoes: 0xffffff, skirtScale: [0.95, 0.55, 0.95], tieVisible: false, accentVisible: true },
] as const;

export interface LilyRig {
  group: THREE.Group;
  head: THREE.Group;
  armL: THREE.Group;
  armR: THREE.Group;
  legL: THREE.Group;
  legR: THREE.Group;
  tailL: THREE.Group;
  tailR: THREE.Group;
  mouth: THREE.Mesh;
  animate: (t: number, walkPhase: number, talking: boolean, waving: boolean) => void;
  setOutfit: (index: number) => string; // 옷 교체, 옷 이름 반환
}

export function buildLily(): LilyRig {
  const C = LILY_COLORS;
  const group = new THREE.Group();
  // 옷 교체용 부위 등록: part 이름으로 색/표시를 일괄 변경
  const outfitParts: Array<{ mesh: THREE.Mesh; part: string }> = [];
  const reg = (mesh: THREE.Mesh, part: string) => { outfitParts.push({ mesh, part }); return mesh; };

  // ---- 다리 ----
  function buildLeg(side: 1 | -1): THREE.Group {
    const leg = new THREE.Group();
    leg.position.set(0.12 * side, 0.8, 0);
    const thigh = new THREE.Mesh(new THREE.CylinderGeometry(0.085, 0.075, 0.32, 14), mat(C.skin));
    thigh.position.y = -0.16;
    thigh.castShadow = true;
    leg.add(thigh);
    const sock = reg(new THREE.Mesh(new THREE.CylinderGeometry(0.078, 0.07, 0.36, 14), mat(C.socks)), "socks");
    sock.position.y = -0.5;
    sock.castShadow = true;
    leg.add(sock);
    const shoe = reg(ball(0.1, C.shoes, 0, -0.76, 0.05), "shoes");
    shoe.scale.set(0.82, 0.55, 1.45);
    leg.add(shoe);
    leg.add(box(0.16, 0.04, 0.28, 0x4e2f1c, 0, -0.8, 0.05)); // 밑창
    return leg;
  }
  const legL = buildLeg(-1);
  const legR = buildLeg(1);
  group.add(legL, legR);

  // ---- 회색 플리츠 스커트 ----
  const skirt = new THREE.Group();
  skirt.position.y = 1.0;
  const skirtMesh = reg(new THREE.Mesh(
    new THREE.CylinderGeometry(0.25, 0.43, 0.36, 24, 1, true),
    new THREE.MeshLambertMaterial({ color: C.skirt, side: THREE.DoubleSide }),
  ), "bottom");
  skirtMesh.castShadow = true;
  skirt.add(skirtMesh);
  for (let i = 0; i < 14; i++) {
    const a = (i / 14) * Math.PI * 2;
    const pleat = reg(box(0.028, 0.3, 0.015, i % 2 ? C.skirtLight : C.skirtDark, Math.sin(a) * 0.325, -0.02, Math.cos(a) * 0.325), i % 2 ? "bottomLight" : "bottomDark");
    pleat.rotation.y = a;
    pleat.rotation.x = Math.cos(a) * 0.3;
    pleat.rotation.z = -Math.sin(a) * 0.3;
    skirt.add(pleat);
  }
  group.add(skirt);

  // ---- 상체: 네이비 블레이저 ----
  const torso = new THREE.Group();
  torso.position.y = 1.14;
  const jacketMesh = reg(new THREE.Mesh(
    new THREE.CylinderGeometry(0.27, 0.31, 0.52, 18),
    mat(C.jacket),
  ), "top");
  jacketMesh.scale.z = 0.72;
  jacketMesh.position.y = 0.26;
  jacketMesh.castShadow = true;
  torso.add(jacketMesh);
  torso.add(reg(box(0.24, 0.46, 0.03, C.shirt, 0, 0.27, 0.185), "accent")); // 셔츠
  torso.add(reg(box(0.1, 0.09, 0.04, C.tieLight, 0, 0.46, 0.2), "tie")); // 넥타이 매듭
  const tie = reg(box(0.085, 0.32, 0.03, C.tie, 0, 0.26, 0.2), "tie");
  torso.add(tie);
  const lapelL = reg(box(0.11, 0.3, 0.03, C.jacketLight, -0.16, 0.36, 0.18), "topLight");
  lapelL.rotation.z = 0.18;
  const lapelR = reg(box(0.11, 0.3, 0.03, C.jacketLight, 0.16, 0.36, 0.18), "topLight");
  lapelR.rotation.z = -0.18;
  torso.add(lapelL, lapelR);
  torso.add(reg(ball(0.028, C.gold, -0.18, 0.1, 0.19), "tie")); // 금단추
  torso.add(reg(ball(0.028, C.gold, 0.18, 0.1, 0.19), "tie"));
  const shoulderL = reg(ball(0.13, C.jacket, -0.27, 0.47, 0), "top");
  const shoulderR = reg(ball(0.13, C.jacket, 0.27, 0.47, 0), "top");
  torso.add(shoulderL, shoulderR);
  group.add(torso);

  // ---- 팔 ----
  function buildArm(side: 1 | -1): THREE.Group {
    const arm = new THREE.Group();
    arm.position.set(0.29 * side, 1.6, 0);
    const sleeve = reg(new THREE.Mesh(new THREE.CylinderGeometry(0.085, 0.075, 0.44, 14), mat(C.jacket)), "top");
    sleeve.position.y = -0.22;
    sleeve.castShadow = true;
    arm.add(sleeve);
    const cuff = reg(new THREE.Mesh(new THREE.CylinderGeometry(0.078, 0.078, 0.07, 14), mat(C.shirt)), "accent");
    cuff.position.y = -0.46;
    arm.add(cuff);
    const hand = ball(0.075, C.skin, 0, -0.56, 0);
    hand.scale.y = 1.25;
    arm.add(hand);
    arm.rotation.z = 0.42 * side;
    return arm;
  }
  const armL = buildArm(-1);
  const armR = buildArm(1);
  group.add(armL, armR);

  // ---- 머리 (둥근 치비) ----
  const head = new THREE.Group();
  head.position.y = 1.66;
  head.add(box(0.15, 0.16, 0.15, C.skin, 0, 0.0, 0)); // 목
  const face = ball(0.36, C.skin, 0, 0.38, 0);
  face.scale.set(1, 0.94, 0.92);
  head.add(face);
  // 귀
  head.add(ball(0.07, C.skin, -0.35, 0.34, 0));
  head.add(ball(0.07, C.skin, 0.35, 0.34, 0));

  // 눈: SVG 3x3 블록 눈 (위 어두운 줄 / 가운데 파랑+동공+하이라이트 / 아래 하늘)
  // 모서리는 작은 둥근 조각으로 다듬어 계단 느낌만 남긴다.
  for (const side of [-1, 1] as const) {
    const ex = 0.145 * side;
    const cell = 0.052; // 한 칸
    const rows: Array<[number, number]> = [
      [0.425, C.eyeDark],
      [0.373, C.eye],
      [0.321, C.eyeLight],
    ];
    for (const [ry, color] of rows) {
      for (let cx = -1; cx <= 1; cx++) {
        const c = ball(cell * 0.62, color, ex + cx * cell, ry, 0.315);
        c.scale.set(0.92, 0.92, 0.32);
        head.add(c);
      }
    }
    // 동공(가운데 칸) + 하이라이트 2개 (SVG 흰 칸 위치)
    const pupil = ball(0.026, C.eyeDark, ex, 0.373, 0.335);
    pupil.scale.z = 0.35;
    head.add(pupil);
    const hl = ball(0.02, 0xffffff, ex - cell, 0.373, 0.338);
    hl.scale.z = 0.35;
    head.add(hl);
    const hl2 = ball(0.018, 0xffffff, ex + cell, 0.321, 0.338);
    hl2.scale.z = 0.35;
    head.add(hl2);
    // 눈썹 (SVG에는 없지만 앞머리 아래 살짝)
    const brow = box(0.1, 0.016, 0.01, C.hairShadow, ex, 0.5, 0.325);
    brow.rotation.z = -0.1 * side;
    head.add(brow);
    // 볼터치: SVG 2칸 분홍
    const blush = ball(0.055, C.blush, 0.235 * side, 0.235, 0.295);
    blush.scale.set(1.25, 0.55, 0.3);
    head.add(blush);
  }
  // 코 + 입(미소)
  const nose = ball(0.02, 0xf2b49a, 0, 0.27, 0.32); // 코 (옆 윤곽)
  nose.scale.set(0.8, 0.9, 1.1);
  head.add(nose);
  // 입: SVG 2칸 분홍 입 (둥근 캡슐)
  const mouth = new THREE.Mesh(new THREE.CapsuleGeometry(0.022, 0.055, 6, 12), mat(C.mouth));
  mouth.position.set(0, 0.19, 0.315);
  mouth.rotation.z = Math.PI / 2;
  mouth.scale.set(1, 1, 0.45);
  head.add(mouth);

  // ---- 머리: 둥근 캡 + 부드러운 뱅 + 옆머리 ----
  const hairCap = ball(0.39, C.hair, 0, 0.54, -0.05);
  hairCap.scale.set(1.06, 0.98, 1.0);
  head.add(hairCap);
  // 뒷머리 볼륨: 목까지 내려오는 둥근 덩어리 (옆/뒤 실루엣)
  const backHair = ball(0.36, C.hair, 0, 0.4, -0.13);
  backHair.scale.set(1.0, 1.02, 0.78);
  head.add(backHair);
  // 앞머리: 원뿔 대신 둥근 캡슐 로브 5개 (가운데가 가장 김, 시트 기준)
  // 앞머리: 구면 셸로 이마를 부드럽게 덮고, 가운데 가닥만 살짝 길게
  const fringe = new THREE.Mesh(
    new THREE.SphereGeometry(0.395, 36, 20, 0, Math.PI * 2, 0, Math.PI * 0.52),
    new THREE.MeshLambertMaterial({ color: C.hair, emissive: new THREE.Color(C.hair).multiplyScalar(0.38), side: THREE.DoubleSide }),
  );
  fringe.position.set(0, 0.55, 0.0);
  fringe.rotation.x = 0.34;
  fringe.scale.set(1.03, 1.0, 0.96);
  fringe.castShadow = true;
  head.add(fringe);
  const centerStrand = new THREE.Mesh(new THREE.CapsuleGeometry(0.06, 0.15, 6, 12), mat(C.hairLight));
  centerStrand.position.set(0, 0.55, 0.32);
  centerStrand.rotation.x = 0.15;
  centerStrand.scale.z = 0.5;
  head.add(centerStrand);
  for (const side of [-1, 1] as const) {
    const strand = new THREE.Mesh(new THREE.CapsuleGeometry(0.042, 0.09, 6, 12), mat(C.hair));
    strand.position.set(0.16 * side, 0.5, 0.31);
    strand.rotation.z = 0.12 * side;
    strand.scale.z = 0.5;
    head.add(strand);
  }
  for (const side of [-1, 1] as const) {
    // 옆머리 가닥: 볼 옆으로 길게, 끝이 둥근 캡슐 (귀는 보이게 뒤로)
    const sideHair = new THREE.Mesh(new THREE.CapsuleGeometry(0.07, 0.42, 6, 14), mat(C.hair));
    sideHair.position.set(0.35 * side, 0.3, 0.12);
    sideHair.rotation.z = 0.06 * side;
    sideHair.scale.z = 0.7;
    sideHair.castShadow = true;
    head.add(sideHair);
  }
  // 아호게 (고리 곡선)
  const ahogeCurve = new THREE.CatmullRomCurve3([
    new THREE.Vector3(0, 0.8, 0),
    new THREE.Vector3(0.01, 0.95, 0),
    new THREE.Vector3(0.09, 1.03, 0),
    new THREE.Vector3(0.18, 1.0, 0),
    new THREE.Vector3(0.19, 0.92, 0),
  ]);
  const ahoge = new THREE.Mesh(new THREE.TubeGeometry(ahogeCurve, 24, 0.02, 8), mat(C.hair));
  ahoge.castShadow = true;
  head.add(ahoge);
  group.add(head);

  // ---- 트윈테일 + 리본 ----
  function buildBow(scale: number): THREE.Group {
    // 계단 블록 리본 (SVG): 양쪽 날개가 계단식으로 꺾이고, 모서리만 둥글게.
    const bow = new THREE.Group();
    for (const side of [-1, 1] as const) {
      // 위 날개 (연한 파랑) -> 바깥 아래로 계단
      const w1 = ball(0.075, C.ribbonLight, 0.09 * side, 0.045, 0);
      w1.scale.set(1.5, 0.62, 0.42);
      w1.rotation.z = 0.28 * side;
      bow.add(w1);
      const w2 = ball(0.07, C.ribbon, 0.15 * side, -0.015, -0.005);
      w2.scale.set(1.35, 0.6, 0.42);
      w2.rotation.z = -0.18 * side;
      bow.add(w2);
      const w3 = ball(0.055, C.ribbonDark, 0.185 * side, -0.085, -0.01);
      w3.scale.set(1.1, 0.62, 0.42);
      bow.add(w3);
      // 아래로 늘어지는 꼬리 (계단 2단)
      const t1 = box(0.075, 0.16, 0.03, C.ribbon, 0.08 * side, -0.16, -0.015);
      t1.rotation.z = 0.16 * side;
      bow.add(t1);
      const t2 = box(0.065, 0.12, 0.03, C.ribbonDark, 0.115 * side, -0.27, -0.02);
      t2.rotation.z = 0.3 * side;
      bow.add(t2);
    }
    const knot = ball(0.05, C.ribbonDark, 0, 0, 0.025);
    knot.scale.set(1, 0.9, 0.6);
    bow.add(knot);
    bow.scale.setScalar(scale);
    return bow;
  }

  function buildTail(side: 1 | -1): THREE.Group {
    const tail = new THREE.Group();
    tail.position.set(0.4 * side, 2.32, -0.14);
    // 위쪽 작은 리본
    const topBow = buildBow(0.85);
    topBow.position.set(0.05 * side, 0.05, 0.08);
    topBow.rotation.z = 0.25 * side;
    tail.add(topBow);
    // 긴 트윈테일: Lathe 단일 곡면 (이음새 없이 부드럽게 가늘어짐)
    const profile: THREE.Vector2[] = [];
    const prof: Array<[number, number]> = [
      [0.02, 0.06], [0.11, 0.02], [0.135, -0.18], [0.13, -0.45],
      [0.118, -0.75], [0.102, -1.05], [0.08, -1.32], [0.052, -1.52],
      [0.028, -1.64], [0.004, -1.7],
    ];
    for (const [r, y] of prof) profile.push(new THREE.Vector2(r, y));
    const tailMesh = new THREE.Mesh(new THREE.LatheGeometry(profile, 20), mat(C.hair));
    tailMesh.position.set(0.05 * side, 0, -0.03);
    tailMesh.rotation.z = 0.04 * side;
    tailMesh.castShadow = true;
    tail.add(tailMesh);
    // 끝부분 큰 리본 (스커트 아래, 시트 기준)
    const endBow = buildBow(1.05);
    endBow.position.set(0.08 * side, -1.32, 0.14);
    tail.add(endBow);
    tail.rotation.z = 0.05 * side;
    return tail;
  }
  const tailL = buildTail(-1);
  const tailR = buildTail(1);
  group.add(tailL, tailR);

  function animate(t: number, walkPhase: number, talking: boolean, waving: boolean) {
    const walking = walkPhase > 0;
    const swing = walking ? Math.sin(walkPhase) * 0.55 : 0;
    legL.rotation.x = swing;
    legR.rotation.x = -swing;
    if (waving) {
      armR.rotation.z = -2.4 + Math.sin(t * 9) * 0.35;
      armR.rotation.x = 0;
    } else {
      armR.rotation.z = 0.42;
      armR.rotation.x = walking ? swing * 0.8 : Math.sin(t * 1.6) * 0.05;
    }
    armL.rotation.x = walking ? -swing * 0.8 : Math.sin(t * 1.6 + 1) * 0.05;
    group.position.y = walking ? Math.abs(Math.sin(walkPhase)) * 0.045 : Math.sin(t * 1.8) * 0.012;
    head.rotation.x = talking ? Math.sin(t * 7) * 0.045 : Math.sin(t * 0.9) * 0.02;
    head.rotation.z = Math.sin(t * 0.7) * 0.03;
    const sway = walking ? Math.sin(walkPhase) * 0.1 : Math.sin(t * 1.8) * 0.04;
    tailL.rotation.x = sway;
    tailR.rotation.x = sway;
    mouth.scale.set(talking ? 1 + Math.abs(Math.sin(t * 11)) * 1.4 : 1, 1, 0.45);
  }

  function setOutfit(index: number): string {
    const o = OUTFITS[((index % OUTFITS.length) + OUTFITS.length) % OUTFITS.length];
    const colors: Record<string, number> = {
      top: o.top, topLight: o.topLight, accent: o.accent, tie: o.tie,
      bottom: o.bottom, bottomLight: o.topLight, bottomDark: o.bottomDark,
      socks: o.socks, shoes: o.shoes,
    };
    for (const { mesh, part } of outfitParts) {
      const m = mesh.material as THREE.MeshLambertMaterial;
      const c = new THREE.Color(colors[part] ?? o.top);
      m.color.copy(c);
      m.emissive.copy(c).multiplyScalar(0.38);
      if (part === "tie") mesh.visible = o.tieVisible;
      if (part === "accent") mesh.visible = o.accentVisible;
    }
    skirt.scale.set(o.skirtScale[0], o.skirtScale[1], o.skirtScale[2]);
    return o.name;
  }

  return { group, head, armL, armR, legL, legR, tailL, tailR, mouth, animate, setOutfit };
}
