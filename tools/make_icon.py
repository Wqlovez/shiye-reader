"""Draw the original Shiye app icon and the in-app botanical mark."""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
ASSETS.mkdir(exist_ok=True)


def bezier(points, steps=32):
    # de Casteljau evaluated at uniform parameter values
    out = []
    for i in range(steps + 1):
        t = i / steps
        p = list(points)
        while len(p) > 1:
            p = [
                (
                    p[j][0] * (1 - t) + p[j + 1][0] * t,
                    p[j][1] * (1 - t) + p[j + 1][1] * t,
                )
                for j in range(len(p) - 1)
            ]
        out.append(p[0])
    return out


def make_icon():
    scale = 3
    S = 1024 * scale
    draw = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    px = ImageDraw.Draw(draw)

    def sc(points):
        return [(int(x * scale), int(y * scale)) for x, y in points]

    # Deep jade rounded field with a subtle vertical gradient.
    grad = Image.new("RGBA", (S, S))
    gp = grad.load()
    for y in range(S):
        k = y / (S - 1)
        r = int(29 + 9 * k)
        g = int(91 + 18 * k)
        b = int(78 + 12 * k)
        for x in range(S):
            gp[x, y] = (r, g, b, 255)
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, S - 1, S - 1], radius=228 * scale, fill=255)
    draw.paste(grad, (0, 0), mask)
    px = ImageDraw.Draw(draw)

    # Warm paper disc behind the book, like a page of morning light.
    px.ellipse([(173 * scale, 191 * scale), (851 * scale, 869 * scale)], fill=(249, 243, 224, 255))
    px.ellipse([(198 * scale, 215 * scale), (826 * scale, 843 * scale)], outline=(226, 211, 177, 255), width=4 * scale)

    # Shadows under the open book.
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow)
    sd.ellipse([(240 * scale, 697 * scale), (780 * scale, 774 * scale)], fill=(20, 53, 45, 105))
    shadow = shadow.filter(ImageFilter.GaussianBlur(18 * scale))
    draw.alpha_composite(shadow)
    px = ImageDraw.Draw(draw)

    # Open book: left page.
    left_top = bezier([(505, 392), (436, 322), (342, 300), (238, 315)])
    left_inner = bezier([(238, 315), (327, 342), (433, 414), (505, 392)])
    left_bottom = bezier([(238, 315), (257, 458), (248, 586), (266, 688)])
    left_foot = bezier([(266, 688), (352, 661), (452, 694), (505, 736)])
    left_spine = [(505, 392), (505, 736)]
    px.polygon(sc(left_top + left_inner[:0:-1]), fill=(240, 229, 205, 255))
    px.polygon(
        sc(
            [(238, 315), (505, 392), (505, 736), (266, 688)]
        ),
        fill=(248, 239, 219, 255),
    )
    # Page curl highlight.
    px.line(sc(bezier([(254, 330), (328, 381), (424, 426), (490, 407)])), fill=(255, 251, 240, 255), width=8 * scale)
    # Subtle inner shade near spine.
    px.line(sc([(480, 409), (480, 722)]), fill=(214, 194, 157, 255), width=7 * scale)

    # Right page.
    right_top = bezier([(519, 392), (588, 322), (682, 300), (786, 315)])
    right_bottom = bezier([(786, 315), (767, 458), (776, 586), (758, 688)])
    right_foot = bezier([(758, 688), (672, 661), (572, 694), (519, 736)])
    px.polygon(sc([(519, 392), (786, 315), (758, 688), (519, 736)]), fill=(244, 233, 211, 255))
    px.line(sc(bezier([(537, 407), (606, 426), (700, 381), (770, 330)])), fill=(255, 252, 243, 255), width=8 * scale)
    px.line(sc([(544, 409), (544, 722)]), fill=(214, 194, 157, 255), width=7 * scale)
    # Spine valley.
    px.polygon(sc([(505, 392), (519, 392), (519, 736), (505, 736)]), fill=(24, 68, 58, 255))

    # Text lines on pages, intentionally abstract reading strokes.
    for i, y in enumerate([464, 512, 560, 608]):
        inset = [36, 28, 34, 52][i]
        px.line(sc([(300 + (i == 3) * 16, y), (454 - inset, y - 24)]), fill=(141, 128, 104, 255), width=7 * scale)
        px.line(sc([(570 + inset, y - 24), (724 - (i == 3) * 16, y)]), fill=(141, 128, 104, 255), width=7 * scale)

    # A golden ribbon / bookmark and a tiny sprout for the "pick a page" mark.
    ribbon = [(629, 354), (674, 352), (672, 496), (651, 476), (630, 496)]
    px.polygon(sc(ribbon), fill=(201, 141, 75, 255))
    px.line(sc([(630, 355), (675, 353)]), fill=(224, 169, 104, 255), width=6 * scale)

    # Leaf sprig above the spine.
    stem = bezier([(507, 330), (513, 274), (551, 235), (599, 214)])
    px.line(sc(stem), fill=(35, 102, 83, 255), width=10 * scale)
    leaf1 = bezier([(530, 285), (484, 262), (459, 221), (456, 187)]) + bezier([(456, 187), (500, 202), (529, 237), (530, 285)])
    px.polygon(sc(leaf1), fill=(51, 122, 94, 255))
    leaf2 = bezier([(560, 247), (568, 201), (608, 173), (650, 171)]) + bezier([(650, 171), (641, 213), (607, 242), (560, 247)])
    px.polygon(sc(leaf2), fill=(38, 107, 85, 255))
    px.line(sc([(505, 334), (525, 285)]), fill=(35, 102, 83, 255), width=9 * scale)

    out = draw.resize((1024, 1024), Image.Resampling.LANCZOS)
    out.save(ASSETS / "app-icon.png")

    # In-app mark: transparent background, simpler for small UI headers/empty state.
    mark = out.crop((175, 175, 850, 860))
    mark.save(ASSETS / "mark.png")

    # Empty-shelf illustration uses the mark on a soft organic blob.
    canvas = Image.new("RGBA", (900, 660), (0, 0, 0, 0))
    d = ImageDraw.Draw(canvas)
    d.ellipse((95, 55, 805, 600), fill=(228, 236, 225, 255))
    d.ellipse((570, 390, 862, 622), fill=(241, 228, 201, 255))
    m = Image.open(ASSETS / "mark.png").resize((540, 548), Image.Resampling.LANCZOS)
    canvas.alpha_composite(m, (180, 52))
    canvas.save(ASSETS / "empty-shelf.png")


if __name__ == "__main__":
    make_icon()
    print("icons written to", ASSETS)
