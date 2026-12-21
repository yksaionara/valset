"""valset's startup animation: the logo's crosshair locks on, fires, and the shockwave
decodes the name underneath it. About two seconds; any key or click skips it.

render() is a pure function of time and size, so it adapts to any window (and to one that
is resized halfway). Shapes are drawn on half-block pixels, two per character cell."""
from __future__ import annotations
import math
import sys
import time

FPS = 40
FIRE = 0.62  # the shot
LIFT = 0.74, 1.14  # the crosshair moves up to make room for the name
NAME = 0.80  # the name starts decoding
SHINE = 1.36, 1.74
FADE = 2.00, 2.22  # everything sinks into the background
END = FADE[1]
WIPE = 0.24  # then the app is revealed from the top

TAGLINE = "match tracker  ·  settings saver"
WAVE = " .:-=+*#"
NOISE = "#%&$@+=*/\\<>?!01"


def rgb(h):
    h = h.lstrip("#")
    return int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)


def mix(a, b, f):
    f = max(0.0, min(1.0, f))
    return tuple(round(x + (y - x) * f) for x, y in zip(a, b))


def span(t, a, b):
    """How far t is from a to b, 0..1."""
    return max(0.0, min(1.0, (t - a) / (b - a)))


def ease_out(x):
    return 1 - (1 - x) ** 4


def ease_io(x):
    return 4 * x ** 3 if x < 0.5 else 1 - (2 - 2 * x) ** 3 / 2


def noise(*n):
    """A repeatable 0..1 for these integers."""
    v = 2166136261
    for i in n:
        v = ((v ^ (i & 0xFFFF)) * 16777619) & 0xFFFFFFFF
        v ^= v >> 13
    return (v & 0xFFFF) / 65536


# ---------------------------------------------------------------------------- the name

def _letter(ch, w, h, sx, sy):
    """One letter as a set of (x, y) pixels: w x h, strokes sx wide and sy tall."""
    mid = (h - sy) // 2
    if ch in "VA":  # the A has no crossbar, so it is the V upside down
        out = set()
        for y in range(h):
            off = round(y * ((w - sx) / 2) / (h - 1))
            for x in range(off, off + sx):
                out |= {(x, y), (w - 1 - x, y)}
        return {(x, h - 1 - y) for x, y in out} if ch == "A" else out
    top, middle, bottom = (lambda y: y < sy), (lambda y: mid <= y < mid + sy), (lambda y: y >= h - sy)
    left, right = (lambda x: x < sx), (lambda x: x >= w - sx)
    ink = {
        "L": lambda x, y: left(x) or bottom(y),
        "S": lambda x, y: top(y) or middle(y) or bottom(y) or (left(x) if y < mid else right(x)),
        "E": lambda x, y: left(x) or top(y) or bottom(y) or (middle(y) and x < w - 1),
        "T": lambda x, y: top(y) or (w - sx) // 2 <= x < (w - sx) // 2 + sx,
    }[ch]
    return {(x, y) for x in range(w) for y in range(h) if ink(x, y)}


def _wordmark(h, wide, narrow, sx, sy, gap):
    """VALSET -> ({(x, y): is it in the red half}, width, height)"""
    px, x0 = {}, 0
    for i, ch in enumerate("VALSET"):
        w = wide if ch in "VA" else narrow + (ch == "T" and (narrow - sx) % 2)
        px.update({(x0 + x, y): i >= 3 for x, y in _letter(ch, w, h, sx, sy)})
        x0 += w + gap
        if ch == "V":  # V and A lean the same way, so tuck them together
            x0 -= (w - sx) // 2 - 1
    return px, x0 - gap, h


SIZES = [  # biggest first: window it needs, the name, the largest crosshair to put with it
    (110, 44, _wordmark(14, 16, 12, 4, 3, 3), 22),
    (72, 20, _wordmark(10, 11, 8, 3, 2, 2), 16),
    (0, 0, _wordmark(6, 6, 5, 2, 1, 1), 12),
]


# ---------------------------------------------------------------------------- drawing

def _crosshair(put, w, h2, cx, cy, s, ring, spin, ring_a, gap, tick_a, dot, dot_col, red, white, alpha):
    """The logo, `s` pixels from the centre to the tip of a tick."""
    half, dot_r = max(1, round(s * 0.081)), s * 0.155 * dot
    r_mid, r_half = s * 0.737 * ring, s * 0.116
    t0, t1 = round(s * 0.584) + gap, s + gap
    reach = max(t1, r_mid + r_half) + 1
    for y in range(max(0, int(cy - reach)), min(h2, int(cy + reach) + 1)):
        dy = y + 0.5 - cy
        for x in range(max(0, int(cx - reach)), min(w, int(cx + reach) + 1)):
            dx = x + 0.5 - cx
            r = math.hypot(dx, dy)
            if ring_a > 0:
                d = abs(r - r_mid) - r_half
                if d < 0.5:
                    a = (math.atan2(dy, dx) + spin) % (math.pi / 2)
                    d = max(d, -r * math.sin(min(a, math.pi / 2 - a) - 0.19))  # the gaps at the ticks
                    put(x, y, red, (0.5 - d) * ring_a * alpha)
            if tick_a > 0:
                along, across = max(abs(dx), abs(dy)), min(abs(dx), abs(dy))
                put(x, y, white, (0.5 - max(across - half, t0 - along, along - t1)) * tick_a * alpha)
            if dot > 0:
                put(x, y, dot_col, (0.5 + dot_r - r) * alpha)


def render(t, w, h, pal):
    """The animation at `t` seconds: h rows of w cells, each (character, colour, background).
    A None colour or background means the page shows through."""
    page, red, white = pal["page"], pal["accent"], pal["text"]
    h2 = h * 2
    px = [[None] * w for _ in range(h2)]
    cells = {}

    def put(x, y, col, a):
        if a > 0.02:
            px[y][x] = mix(px[y][x] or page, col, a)

    word, ww, wh, s_max = next((*z[2], z[3]) for z in SIZES if w >= z[0] and h >= z[1])
    rows = wh // 2 + 3  # the name, a gap, the rule and the tagline
    s = min(s_max, h - 4 - rows - 2)
    stays = s >= 7  # in a very short window the crosshair makes way for the name
    if not stays:
        s = min(s_max, h // 2 + 1)
    top = (h - rows - (s + 2 if stays else 0)) // 2
    lift = ease_io(span(t, *LIFT))
    cx, cy0 = w // 2, h
    cy = cy0 + ((top * 2 + s) - cy0) * lift if stays else cy0
    name_y = top + (s + 2 if stays else 0)
    name_x = (w - ww) // 2

    # shockwave: rings of ASCII leaving the shot, with an uneven, crackling tail
    dt = t - FIRE
    if 0 < dt < 0.85:
        far = math.hypot(w / 2, h)
        front = far * 1.15 * (1 - (1 - dt / 0.85) ** 2)
        tail, power = 5 + far * 0.16, 1 - (dt / 0.85) ** 1.5
        tick = int(t * 24)
        for y in range(h):
            dy = y * 2 + 1 - cy0
            for x in range(w):
                back = front - math.hypot(x + 0.5 - cx, dy)
                if 0 <= back < tail:
                    v = (1 - back / tail) ** 1.4 * power * (0.45 + 0.75 * noise(x, y, tick))
                    ch = WAVE[min(len(WAVE) - 1, int(v * len(WAVE)))]
                    if ch != " ":
                        cells[x, y] = ch, mix(page, mix(red, white, (v - 0.75) * 2), 0.15 + v)

    # crosshair: ticks slide in, the ring spins shut, then the shot kicks it open
    lock = ease_out(span(t, 0.0, 0.48))
    kick = math.exp(-dt * 9) * math.cos(dt * 15) if dt > 0 else 0.0
    flash = math.exp(-dt * 11) if dt > 0 else 0.0
    dot = ease_out(span(t, 0.28, 0.46)) * (1 + 1.1 * flash)
    alpha = 1.0 if stays else 1 - span(t, FIRE + 0.05, NAME + 0.1)
    if alpha > 0:
        _crosshair(put, w, h2, cx, cy, s,
                   ring=1 + 0.9 * (1 - ease_out(span(t, 0.08, 0.52))) + 0.10 * kick,
                   spin=(1 - ease_out(span(t, 0.08, 0.54))) * -2.2,
                   ring_a=span(t, 0.08, 0.34),
                   gap=(1 - lock) * s * 2.6 + kick * s * 0.38,
                   tick_a=span(t, 0.0, 0.16),
                   dot=dot, dot_col=mix(red, (255, 255, 255), flash * 1.4),
                   red=mix(red, (255, 255, 255), flash * 0.45), white=white, alpha=alpha)

    # the name: every cell flickers through ASCII before it settles, from the middle outwards
    if t > NAME:
        shine = -8 + (ww + wh + 16) * span(t, *SHINE)
        shining = SHINE[0] < t < SHINE[1]
        for row in range(wh // 2):
            for x in range(ww):
                hit = [(x, row * 2 + k) for k in (0, 1) if (x, row * 2 + k) in word]
                if not hit:
                    continue
                at = NAME + 0.34 * abs(x - ww / 2) / (ww / 2) + 0.10 * noise(x, row, 7)
                sx, sy = name_x + x, name_y + row
                if t < at or not (0 <= sx < w and 0 <= sy < h):
                    continue
                own = red if word[hit[0]] else white
                if t < at + 0.13:
                    n = noise(x, row, int(t * 30))
                    cells[sx, sy] = NOISE[int(n * len(NOISE))], mix(mix(page, red, 0.55), own, span(t, at, at + 0.13))
                    continue
                cells.pop((sx, sy), None)
                for lx, ly in hit:
                    glow = 1 - span(t, at + 0.13, at + 0.33)
                    if shining:
                        glow = max(glow, 1 - abs(lx + ly - shine) / 5)
                    px[sy * 2 + ly % 2][sx] = mix(own, (255, 255, 255), glow * 0.75)

    # the rule under the name grows out like the app's tab underline, then the tagline
    grow = ease_out(span(t, 1.12, 1.50))
    y = name_y + wh // 2 + 1
    if grow > 0 and y + 1 < h:
        reach, core = grow * ww / 2, grow * ww / 10
        for x in range(w):
            d = abs(x + 0.5 - w / 2)
            if d <= reach:
                cells[x, y] = ("━", red) if d <= core else ("─", pal["line"])
        shown = span(t, 1.24, 1.56) * (len(TAGLINE) / 2 + 4)
        x0 = (w - len(TAGLINE)) // 2
        for i, ch in enumerate(TAGLINE):
            d = shown - abs(i + 0.5 - len(TAGLINE) / 2)
            if d > 0 and ch != " " and 0 <= x0 + i < w:
                cells[x0 + i, y + 1] = ch, mix(white, red if ch == "·" else pal["muted"], d / 3)

    out, sink = [], span(t, *FADE)
    for y in range(h):
        up, down, line = px[y * 2], px[y * 2 + 1], []
        for x in range(w):
            a, b = up[x], down[x]
            if sink:
                a, b = a and mix(a, page, sink), b and mix(b, page, sink)
            if a and b:
                line.append(("█", a, None) if a == b else ("▀", a, b))
            elif a or b:
                line.append(("▀", a, None) if a else ("▄", b, None))
            elif (x, y) in cells:
                ch, col = cells[x, y]
                line.append((ch, mix(col, page, sink), None))
            else:
                line.append((" ", None, None))
        out.append(line)
    return out


def encode(row, page):
    """A rendered row as terminal text. `page` is the background escape code, or ''."""
    base = "\x1b[0m" + page
    out, was = [base], (None, None)
    for ch, f, b in row:
        if ch != " " and (f, b) != was:
            if b is None and was[1] is not None:
                out.append(base)
            out.append("\x1b[38;2;%d;%d;%dm" % f + ("\x1b[48;2;%d;%d;%dm" % b if b else ""))
            was = f, b
        elif ch == " " and was[1] is not None:
            out.append(base)
            was = None, None
        out.append(ch)
    return "".join(out)


# ---------------------------------------------------------------------------- playing it

def play(con, colors, page, app_frame):
    """Play on `con` (tui.Console), then wipe to app_frame() -> [line]. colors: tui.C, page: tui.BG["page"]."""
    pal = {k: rgb(colors[k]) for k in ("accent", "text", "muted", "line")}
    pal["page"] = rgb(page if con.page else "#0c0c0c")
    page_code = "\x1b[48;2;%d;%d;%dm" % pal["page"] if con.page else ""
    start, size, prev, skipped = time.perf_counter(), None, [], False
    while not skipped:
        now = time.perf_counter()
        t = now - start
        if t >= END:
            break
        w, h = con.dims()
        if (w, h) != size:
            size, prev = (w, h), [None] * h
            con.clear()
        rows = [encode(r, page_code) for r in render(t, w - 1, h, pal)]
        new = "".join(f"\x1b[{i + 1};1H{r}" for i, r in enumerate(rows) if r != prev[i])
        if new:  # ?2026 = show the whole frame at once, where the terminal can
            sys.stdout.write("\x1b[?2026h" + new + "\x1b[0m\x1b[?2026l")
            sys.stdout.flush()
        prev = rows
        while (left := now + 1 / FPS - time.perf_counter()) > 0:
            if con.wait_key(left) is not None:
                skipped = True
                break
    con.clear()
    if skipped:
        return
    lines, start = app_frame(), time.perf_counter()
    w, h = con.dims()
    scan = "\x1b[38;2;%d;%d;%dm" % pal["accent"] + "━" * (w - 1) + "\x1b[0m"
    while (t := time.perf_counter() - start) < WIPE:
        n = int(ease_io(t / WIPE) * h)
        con.draw(lines[:n] + [scan])
        if con.wait_key(1 / 60) is not None:
            break
