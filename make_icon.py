"""냥자막 앱 아이콘 생성: 고양이 얼굴 + 연필 (플랫 벡터 스타일).

512x512 원본을 그린 뒤 Tauri 표준 크기(32/128/256/512)와 icon.ico 를 만든다.
사용: python make_icon.py
"""
from PIL import Image, ImageDraw

S = 512
BG = (246, 169, 75, 255)       # 따뜻한 오렌지
BG2 = (255, 197, 118, 255)
CAT = (255, 250, 240, 255)     # 크림색 고양이
CAT_LINE = (60, 45, 35, 255)
EAR_IN = (255, 170, 170, 255)
EYE = (45, 35, 30, 255)
NOSE = (255, 140, 150, 255)
PENCIL = (255, 214, 64, 255)   # 노란 연필 몸통
PENCIL_DARK = (230, 180, 30, 255)
WOOD = (240, 210, 170, 255)
TIP = (50, 45, 45, 255)
ERASER = (255, 150, 160, 255)
FERRULE = (185, 190, 200, 255)


def rounded_bg(d):
    d.rounded_rectangle([8, 8, S - 8, S - 8], radius=110, fill=BG)
    # 위쪽 밝은 워시
    d.rounded_rectangle([8, 8, S - 8, 250], radius=110, fill=BG2)
    d.rectangle([8, 120, S - 8, 250], fill=BG2)


def cat(d):
    cx, cy = 232, 250
    # 귀 (삼각형)
    d.polygon([(cx - 118, cy - 70), (cx - 150, cy - 190), (cx - 40, cy - 128)], fill=CAT, outline=CAT_LINE)
    d.polygon([(cx + 118, cy - 70), (cx + 150, cy - 190), (cx + 40, cy - 128)], fill=CAT, outline=CAT_LINE)
    d.polygon([(cx - 112, cy - 86), (cx - 132, cy - 162), (cx - 62, cy - 120)], fill=EAR_IN)
    d.polygon([(cx + 112, cy - 86), (cx + 132, cy - 162), (cx + 62, cy - 120)], fill=EAR_IN)
    # 얼굴
    d.ellipse([cx - 135, cy - 120, cx + 135, cy + 150], fill=CAT, outline=CAT_LINE, width=6)
    # 눈
    d.ellipse([cx - 78, cy - 32, cx - 30, cy + 24], fill=EYE)
    d.ellipse([cx + 30, cy - 32, cx + 78, cy + 24], fill=EYE)
    # 눈 하이라이트
    d.ellipse([cx - 66, cy - 24, cx - 50, cy - 6], fill=(255, 255, 255, 255))
    d.ellipse([cx + 42, cy - 24, cx + 58, cy - 6], fill=(255, 255, 255, 255))
    # 코
    d.polygon([(cx - 13, cy + 44), (cx + 13, cy + 44), (cx, cy + 60)], fill=NOSE)
    # 입
    d.arc([cx - 34, cy + 44, cx, cy + 86], 0, 180, fill=CAT_LINE, width=5)
    d.arc([cx, cy + 44, cx + 34, cy + 86], 0, 180, fill=CAT_LINE, width=5)
    # 수염
    for dy in (-8, 12, 32):
        d.line([cx - 90, cy + 40 + dy, cx - 150, cy + 30 + dy], fill=CAT_LINE, width=4)
        d.line([cx + 90, cy + 40 + dy, cx + 150, cy + 30 + dy], fill=CAT_LINE, width=4)


def pencil(d):
    # 대각선 연필 (왼쪽 아래 → 오른쪽 위)
    import math
    ang = math.radians(-38)
    cx, cy = 350, 330
    L, W = 250, 56
    ca, sa = math.cos(ang), math.sin(ang)

    def pt(u, v):
        return (cx + u * ca - v * sa, cy + u * sa + v * ca)

    body = [pt(-L / 2, -W / 2), pt(L / 2, -W / 2), pt(L / 2, W / 2), pt(-L / 2, W / 2)]
    d.polygon(body, fill=PENCIL, outline=CAT_LINE, width=5)
    # 몸통 띠
    d.line([pt(-L / 2, 0), pt(L / 2, 0)], fill=PENCIL_DARK, width=4)
    # 깎인 나무 + 심
    wood = [pt(L / 2, -W / 2), pt(L / 2 + 52, 0), pt(L / 2, W / 2)]
    d.polygon(wood, fill=WOOD, outline=CAT_LINE, width=4)
    d.polygon([pt(L / 2 + 30, -11), pt(L / 2 + 52, 0), pt(L / 2 + 30, 11)], fill=TIP)
    # 페룰 + 지우개
    d.polygon([pt(-L / 2, -W / 2), pt(-L / 2 - 26, -W / 2), pt(-L / 2 - 26, W / 2), pt(-L / 2, W / 2)], fill=FERRULE, outline=CAT_LINE, width=4)
    d.polygon([pt(-L / 2 - 26, -W / 2), pt(-L / 2 - 54, -W / 2 + 6), pt(-L / 2 - 54, W / 2 - 6), pt(-L / 2 - 26, W / 2)], fill=ERASER, outline=CAT_LINE, width=4)


def sparkle(d, x, y, r, col=(255, 255, 255, 230)):
    d.polygon([(x, y - r), (x + r * 0.28, y - r * 0.28), (x + r, y), (x + r * 0.28, y + r * 0.28),
               (x, y + r), (x - r * 0.28, y + r * 0.28), (x - r, y), (x - r * 0.28, y - r * 0.28)], fill=col)


def main():
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    rounded_bg(d)
    pencil(d)
    cat(d)
    sparkle(d, 120, 120, 26)
    sparkle(d, 400, 170, 18)
    import os
    out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "src-tauri", "icons")
    img.save(out + r"\icon_source.png")
    img.save(out + r"\icon.png")
    for size, name in [(32, "32x32.png"), (128, "128x128.png"), (256, "128x128@2x.png"), (512, "icon.png")]:
        img.resize((size, size), Image.LANCZOS).save(out + "\\" + name)
    img.save(out + r"\icon.ico", sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print("saved icon files to", out)


if __name__ == "__main__":
    main()
