"""valset demo: the full valset screen running against a simulated VALORANT instead of Riot.

    python demo.py            (or: valset demo)

A fake lobby goes round and round: a few seconds in the menus (your session and the last
match's recap), agent select with players locking in one by one, the match itself, then the
result. Everything the Live tab can show turns up: a duo in your party, a premade trio on the
other side, a hidden name, a hidden level, a smurf, a possible win trader, win and loss
streaks, someone off their main, players you tagged "avoid" or "good", ranks and stats that
load in a little late.

Nothing touches your real data: player notes, the match cache and window options live in a
throwaway folder, and saving or loading settings is switched off. Keys on top of the usual:
    ]   jump to the next phase (menus -> agent select -> in game -> match over)
"""
from __future__ import annotations
import json
import random
import shutil
import tempfile
import threading
import time
import uuid
from pathlib import Path

import valset
from valset import AppError, Session

DEMO_DIR = Path(tempfile.gettempdir()) / "valset-demo"
ME = "00000000-0000-4000-8000-00000000dead"
MY_PARTY = "demo-party-you"
TIMES = {"menus": 20, "agent select": 40, "in game": 75}  # seconds per phase
MAP_PICKS = ["Ascent", "Bind", "Haven", "Split", "Lotus", "Sunset", "Icebox", "Breeze", "Pearl", "Abyss"]
SKIN_EVERY = 0.6  # share of players with a Vandal/Phantom skin

# --------------------------------------------------------------------------- name tables

# used only when valorant-api.com can't be reached, so the demo still runs offline
OFFLINE_AGENTS = ["Jett", "Sage", "Omen", "Sova", "Reyna", "Killjoy", "Breach", "Raze", "Skye", "Cypher",
                  "Viper", "Phoenix", "Brimstone", "Neon", "Fade", "Gekko", "Clove", "Iso", "Harbor", "Astra"]
OFFLINE_TIERS = ["Unranked", "Unused1", "Unused2"] + [f"{r} {n}" for r in
                 ("Iron", "Bronze", "Silver", "Gold", "Platinum", "Diamond", "Ascendant", "Immortal")
                 for n in (1, 2, 3)] + ["Radiant"]


def _uid(seed):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"valset-demo/{seed}"))


def ensure_tables():
    import tracker
    if not tracker.agents():
        tracker._static.update(
            agents={_uid(f"agent/{a}"): a for a in OFFLINE_AGENTS},
            agent_icons={_uid(f"agent/{a}"): None for a in OFFLINE_AGENTS})
    if not tracker.tiers():
        tracker._static.update(tiers={i: n for i, n in enumerate(OFFLINE_TIERS)},
                               tier_icons={i: None for i in range(len(OFFLINE_TIERS))})
    if not tracker.maps():
        tracker._static.update(maps={f"/Game/Maps/{m}/{m}": m for m in MAP_PICKS},
                               map_images={f"/Game/Maps/{m}/{m}": None for m in MAP_PICKS})
    if not tracker.skins():
        names = [f"{k} {w}" for k in ("Prime", "Reaver", "Oni", "Glitchpop", "Ion", "Sovereign") for w in ("Vandal", "Phantom")]
        tracker._static.update(skins={_uid(f"skin/{n}"): n for n in names},
                               skin_icons={_uid(f"skin/{n}"): None for n in names})


# --------------------------------------------------------------------------- the people

# name, tag, tier, rr, peak, level (None: hidden), kd, hs, form, main agent, archetype
POOL = [
    ("Kiwi", "duo", 14, 61, 15, 212, 1.12, 24, "WLW", "Sage", "friend"),
    ("Sl0wHands", "000", 12, 20, 13, 88, 0.71, 14, "LLLL", "Reyna", "avoid"),
    ("mochi", "cat", 13, 45, 16, 340, 1.05, 21, "WLL", "Killjoy", "good"),
    ("tapdancer", "7777", 0, 0, 14, 156, None, None, "", None, "unranked"),
    ("Hollowpoint", "NA1", 15, 82, 15, 97, 1.31, 27, "WWWW", "Raze", "hot"),
    ("brimbo", "smoke", 11, 5, 12, 64, 0.88, 17, "LWL", "Brimstone", ""),
    ("Glasswing", "777", 13, 70, 14, 401, 0.97, 20, "WLW", "Jett", "offmain"),
    ("nightowl", "EUW", 13, 33, 15, None, 1.09, 22, "WWL", "Omen", "hidelevel"),
    ("pocketsand", "lol", 14, 12, 14, 129, 1.18, 25, "LWW", "Sova", "trio"),
    ("pocketlint", "lol", 12, 90, 13, 118, 0.92, 19, "LWW", "Viper", "trio"),
    ("pocketwatch", "lol", 15, 40, 16, 203, 1.25, 26, "LWW", "Fade", "trio"),
    ("fresh_acct", "x1", 19, 44, 19, 23, 1.92, 34, "WWW", "Jett", "smurf"),
    ("quietstorm", "ghost", 14, 55, 15, 260, 1.15, 23, "LWL", "Cypher", "incognito"),
    ("tiltproof", "zen", 12, 77, 13, 75, 1.0, 19, "WLW", "Skye", ""),
    ("Paperplane", "fly", 13, 8, 13, 188, 0.94, 18, "LLW", "Breach", ""),
    ("wallbang", "pls", 14, 30, 15, 142, 1.21, 29, "WLW", "Neon", ""),
    ("snackbreak", "afk", 11, 66, 12, 51, 0.79, 15, "LLL", "Phoenix", ""),
    ("echo", "echo", 15, 2, 16, 310, 1.08, 24, "WWL", "Astra", ""),
    ("throwbot", "4you", 13, 15, 16, 140, 0.25, 12, "LLW", "Chamber", "trader"),
]


class Player:
    def __init__(self, row):
        (self.name, self.tag, self.tier, self.rr, self.peak, self.level, self.kd, self.hs, self.form,
         self.main, self.kind) = row
        self.puuid = _uid(f"player/{self.name}")
        self.wins = random.randint(8, 40) if self.tier else 0
        self.games = self.wins + random.randint(5, 35) if self.tier else 0
        self.incognito = self.kind == "incognito"
        self.history = []  # [{MatchID, GameStartTime, QueueID}], newest first
        self.skins = {}


# --------------------------------------------------------------------------- the world

class World:
    """One simulated Riot account in a never-ending queue. Every getter moves the clock on."""

    def __init__(self):
        import tracker
        self.t = tracker
        self.lock = threading.RLock()
        self.agents = {name: u for u, name in tracker.agents().items()}
        self.maps = [u for u, name in tracker.maps().items() if name in MAP_PICKS] or list(tracker.maps())
        skins = tracker.skins()
        self.skin_ids = {w: [u for u, n in skins.items() if n.endswith(" " + w) and not n.startswith("Standard")]
                         for w, _ in tracker.SHOWN_WEAPONS}
        self.pool = [Player(r) for r in POOL]
        self.by_id = {p.puuid: p for p in self.pool}
        self.me = Player(("You", "DEMO", 13, 48, 15, 166, 1.04, 22, "", "Omen", "me"))
        self.me.puuid = ME
        self.by_id[ME] = self.me
        self.details = {}
        self.match = None
        self.rr = {}  # your match id -> RR earned
        self.n = 0
        for p in self.pool + [self.me]:
            p.skins = self._pick_skins()
        self._past_games()
        self._tonight()
        self.phase, self.until, self.match = "menus", time.time() + 8, None

    # ---- setup

    def _pick_skins(self):
        out = {}
        for weapon, wid in self.t.SHOWN_WEAPONS:
            ids = self.skin_ids.get(weapon) or []
            if ids and random.random() < SKIN_EVERY:
                out[wid] = {"Sockets": {self.t.SKIN_SOCKET: {"Item": {"ID": random.choice(ids)}}}}
        return out

    def _agent(self, name=None, taken=()):
        """An agent's uuid: `name` if it's free, else a random one. `taken`: uuids already picked."""
        names = [n for n, u in self.agents.items() if u not in taken]
        if name in names:
            return self.agents[name]
        return self.agents[random.choice(names)] if names else ""

    def _filler(self, i):
        return _uid(f"filler/{self.n}/{i}/{random.random()}")

    def _finished(self, mid, start, roster, blue_won, rounds=None):
        """Store a finished match. roster: [(puuid, team, agent uuid, party id, kd, hs)]."""
        rounds = rounds or random.randint(19, 24)
        win_r = 13
        lose_r = rounds - 13 if rounds - 13 < 13 else 11
        players, shots = [], {}
        for pu, team, agent, party, kd, hs in roster:
            deaths = random.randint(17, 22) if kd and kd < 0.4 else random.randint(11, 19)
            kills = max(2, round(deaths * (kd or random.uniform(0.6, 1.4)) * random.uniform(0.8, 1.2)))
            hits = kills * random.randint(5, 8)
            head = round(hits * (hs or random.randint(14, 30)) / 100)
            legs = round(hits * 0.06)
            shots[pu] = [head, hits - head - legs, legs]
            players.append({"subject": pu, "teamId": team, "characterId": agent, "partyId": party,
                            "stats": {"kills": kills, "deaths": deaths, "assists": random.randint(2, 10),
                                      "score": round(kills * random.uniform(190, 260) / max(1, deaths) * deaths
                                                     + random.randint(800, 1800)),
                                      "roundsPlayed": win_r + lose_r}})
        self.details[mid] = {
            "v": self.t.MATCH_FORMAT,
            "matchInfo": {"mapId": random.choice(self.maps) if not self.match else self.match["map_id"],
                          "queueID": "competitive", "gameStartMillis": start},
            "players": players,
            "teams": [{"teamId": "Blue", "won": blue_won, "roundsWon": win_r if blue_won else lose_r},
                      {"teamId": "Red", "won": not blue_won, "roundsWon": lose_r if blue_won else win_r}],
            "shots": shots}

    def _past_games(self):
        """Three recent comp games per player, so K/D, HS%, streaks, mains and old parties show."""
        now = int(time.time() * 1000)
        groups = {}
        for p in self.pool:
            groups.setdefault(p.kind if p.kind == "trio" else p.puuid, []).append(p)
        for members in groups.values():
            lead = members[0]
            for i, res in enumerate(lead.form[:3]):
                mid = _uid(f"past/{lead.name}/{i}")
                start = now - (i + 1) * 86400000 - random.randint(0, 40000000)
                party = f"party-{mid}" if len(members) > 1 else None
                taken, roster = [], []
                for m in members:
                    a = self._agent(m.main, taken)
                    taken.append(a)
                    roster.append((m.puuid, "Blue", a, party or f"solo-{m.puuid}", m.kd, m.hs))
                roster += [(self._filler(j), "Blue" if j < 5 - len(members) else "Red", self._agent(), None, None, None)
                           for j in range(10 - len(members))]
                self._finished(mid, start, roster, res == "W")
                for m in members:
                    m.history.append({"MatchID": mid, "GameStartTime": start, "QueueID": "competitive"})

    def _tonight(self):
        """Three games earlier tonight for you, so the session strip and recap have something."""
        now = int(time.time() * 1000)
        for i, (won, rr) in enumerate([(True, 21), (False, -17), (True, 18)]):
            mid = _uid(f"tonight/{i}/{now}")
            start = now - (40 + 45 * i) * 60000
            mates = random.sample(self.pool, 4)
            roster = [(ME, "Blue", self._agent("Omen"), MY_PARTY, 1.05, 22)]
            roster += [(m.puuid, "Blue" if j < 4 and j % 2 == 0 else "Red", self._agent(m.main), None, m.kd, m.hs)
                       for j, m in enumerate(mates)]
            roster += [(self._filler(j), "Blue" if j < 2 else "Red", self._agent(), None, None, None) for j in range(5)]
            self._finished(mid, start, roster, won)
            self.me.history.append({"MatchID": mid, "GameStartTime": start, "QueueID": "competitive"})
            self.rr[mid] = rr

    # ---- the match cycle

    def _new_match(self):
        self.n += 1
        friend = next(p for p in self.pool if p.kind == "friend")
        trio = [p for p in self.pool if p.kind == "trio"]
        rest = [p for p in self.pool if p.kind not in ("friend", "trio")]
        random.shuffle(rest)
        # the first two lobbies show every case between them; later ones are mixed up
        kinds = {1: (["avoid", "good", "trader"], ["smurf", "incognito"]),
                 2: (["unranked", "hot", "offmain"], ["hidelevel"])}.get(self.n)
        if kinds:
            allies = [friend] + [p for p in rest if p.kind in kinds[0]]
            enemies = (trio if self.n == 1 else []) + [p for p in rest if p.kind in kinds[1]]
            enemies += [p for p in rest if p not in allies + enemies][:5 - len(enemies)]
        else:
            allies = [friend] + rest[:3]
            enemies = (trio if self.n % 2 else []) + rest[3:]
        allies, enemies = allies[:4], enemies[:5]
        allies = [self.me] + allies
        taken = {"Blue": [], "Red": []}
        players = []
        for team, side in (("Blue", allies), ("Red", enemies)):
            for p in side:
                # the off-main player never gets their main, so the board flags it
                avoid = taken[team] + ([self.agents.get(p.main)] if p.kind == "offmain" else [])
                a = self._agent(None if p.kind == "offmain" else p.main, avoid)
                taken[team].append(a)
                players.append({"p": p, "team": team, "agent": a, "lock": random.uniform(4, TIMES["agent select"] - 8)})
        self.match = {"mid": _uid(f"live/{self.n}/{time.time()}"), "map_id": random.choice(self.maps),
                      "players": players, "start": None}

    def _advance(self):
        now = time.time()
        if now < self.until:
            return
        if self.phase == "menus":
            self._new_match()
            self.phase, self.until = "agent select", now + TIMES["agent select"]
            self.match["select_at"] = now
        elif self.phase == "agent select":
            self.phase, self.until = "in game", now + TIMES["in game"]
            self.match["start"] = int(now * 1000)
        else:
            self._end_match()
            self.phase, self.until = "menus", now + TIMES["menus"]

    def _end_match(self):
        m = self.match
        won = random.random() < 0.55
        roster = [(x["p"].puuid, x["team"], x["agent"], MY_PARTY if x["p"].kind in ("me", "friend") else None,
                   x["p"].kd, x["p"].hs) for x in m["players"]]
        self._finished(m["mid"], m["start"], roster, won, random.randint(17, 25))
        gain = random.randint(15, 24) if won else -random.randint(12, 21)
        self.rr[m["mid"]] = gain
        self.me.history.insert(0, {"MatchID": m["mid"], "GameStartTime": m["start"], "QueueID": "competitive"})
        self.me.rr += gain
        if self.me.rr >= 100:
            self.me.tier, self.me.rr = self.me.tier + 1, self.me.rr - 100
        elif self.me.rr < 0:
            self.me.tier, self.me.rr = self.me.tier - 1, self.me.rr + 100
        self.me.wins += won
        self.me.games += 1

    def state(self):
        with self.lock:
            self._advance()
            return self.phase

    def skip(self):
        with self.lock:
            self._advance()
            self.until = 0
            self._advance()
            return self.phase

    def dodge(self):
        with self.lock:
            if self.state() != "agent select":
                raise AppError("You can only dodge during agent select.")
            self.phase, self.until = "menus", time.time() + TIMES["menus"]

    def rows(self, in_game):
        m, now = self.match, time.time()
        out = []
        for x in m["players"]:
            if not in_game and x["team"] != "Blue":
                continue
            locked = in_game or now - m["select_at"] >= x["lock"] or x["p"] is self.me and now - m["select_at"] > 3
            p = x["p"]
            out.append({"puuid": p.puuid, "team": x["team"], "agent": x["agent"] if locked else "",
                        "incognito": p.incognito, "level": p.level})
        return out


# --------------------------------------------------------------------------- fake Riot API

def make_api_class(world):
    import tracker

    def lag(lo=0.15, hi=0.9):  # ranks and stats trickle in like they do for real
        time.sleep(random.uniform(lo, hi))

    class DemoApi(tracker.Api):
        def __init__(self, s):
            self.s, self._act, self.map_id, self._details = s, "demo-act", None, {}

        def call(self, *a, **k):
            return None

        def match(self):
            phase = world.state()
            if phase == "menus":
                return None, None, None, None, []
            m = world.match
            self.map_id = m["map_id"]
            return (phase, m["mid"], tracker.maps().get(m["map_id"], "?"), "competitive",
                    world.rows(phase == "in game"))

        def my_party(self):
            friend = next(p for p in world.pool if p.kind == "friend")
            return {ME: MY_PARTY, friend.puuid: MY_PARTY}

        def in_agent_select(self):
            return world.state() == "agent select"

        def dodge(self):
            world.dodge()

        def loadouts(self, phase, mid, players):
            return {p["puuid"]: world.by_id[p["puuid"]].skins for p in players if p["puuid"] in world.by_id}

        def names(self, puuids):
            return {pu: f"{world.by_id[pu].name}#{world.by_id[pu].tag}" for pu in puuids if pu in world.by_id}

        def mmr(self, puuid):
            lag()
            p = world.by_id.get(puuid)
            if not p:
                return None
            return {"tier": p.tier, "rr": p.rr, "peak": max(p.peak, p.tier), "wins": p.wins, "games": p.games}

        def history_full(self, puuid, n, queue=None):
            p = world.by_id.get(puuid)
            return list(p.history[:n]) if p else []

        def rr_updates(self, puuid, n=15):
            return dict(world.rr) if puuid == ME else {}

        def details(self, mid):
            lag(0.1, 0.5)
            return world.details.get(mid)

    return DemoApi


# --------------------------------------------------------------------------- wiring it up

def install():
    """Point valset at the simulated world. Call before building the screen."""
    import app
    import people
    import tracker
    import tui

    if DEMO_DIR.exists():
        shutil.rmtree(DEMO_DIR, ignore_errors=True)
    (DEMO_DIR / "matches").mkdir(parents=True, exist_ok=True)

    # your real notes, cache, options and saves stay as they are: the Saves tab shows a copy
    if valset.PROFILES.exists():
        shutil.copytree(valset.PROFILES, DEMO_DIR / "profiles",
                        ignore=shutil.ignore_patterns("players.json", "players.tmp"))
    valset.PROFILES = DEMO_DIR / "profiles"
    people.FILE, people.PROFILES, people._data = DEMO_DIR / "players.json", DEMO_DIR, None
    tracker.MATCH_CACHE = DEMO_DIR / "matches"
    prefs = app.load_prefs()
    prefs["auto_update"] = False
    app.PREFS_FILE = DEMO_DIR / "valset-window.json"
    app.PREFS_FILE.write_text(json.dumps(prefs, indent=2), encoding="utf-8")

    ensure_tables()
    world = World()
    session = Session(puuid=ME, name="You", tag="DEMO", region="na", port="0", access_token="demo",
                      entitlements="demo", pp_host="demo.invalid")
    tracker.Api = make_api_class(world)
    app.get_session = lambda: session
    app.game_running = lambda: True
    tracker.my_loop_state = lambda puuid: {"menus": "MENUS", "agent select": "PREGAME"}.get(world.state(), "INGAME")
    tracker.party_ids = lambda: tracker.Api(session).my_party()

    def off(*a, **k):
        raise AppError("Saving and loading settings is off in the demo, so your account isn't touched.")
    for name in ("do_save", "do_load", "do_undo", "do_delete", "do_diff"):
        setattr(app, name, off)

    # players you already know, so the board's notes, tags and "avoid" warning show
    by_kind = {p.kind: p for p in world.pool}
    for kind, note, presses in (("avoid", "throws when losing, trash talks", 2), ("good", "great comms, duo again?", 1)):
        p = by_kind[kind]
        people.record("demo-old-match", int(time.time() * 1000) - 3 * 86400000,
                      [{"puuid": p.puuid, "same_team": True, "agent": p.main, "map": "Ascent",
                        "name": f"{p.name}#{p.tag}", "won": kind == "good"}])
        people.set_note(p.puuid, note)
        for _ in range(presses):
            people.cycle_tag(p.puuid)

    # the screen: a DEMO band under the tabs, with a clickable ] to move the simulation on
    head = tui.TUI.header
    def header(self, w):
        left = (" " + tui.paint(" DEMO ", tui.C["ink"], True, tui.C["info"]) + "  " +
            tui.paint("Simulated match, nothing here is real.  ", tui.C["info"]) +
            tui.paint(f"Now: {world.phase}, next phase in {max(0, int(world.until - time.time()))}s   ", tui.C["muted"]))
        k = tui.keys_line([("]", "skip to next phase", "]", "primary")], lead="")
        x0 = tui.vlen(left)
        line = tui.Line(tui.band(left + k, w - 1, tui.BG["stripe"]), [(x0 + a, x0 + b, act) for a, b, act in k.spans])
        return head(self, w) + [line]
    tui.TUI.header = header

    on_key = tui.TUI.on_key
    def demo_key(self, ch):
        if ch == "]" and not self.dialog:
            phase = world.skip()
            self.toast(f"Demo: skipped to {phase}. The board catches up within a few seconds.", "info")
            return True
        return on_key(self, ch)
    tui.TUI.on_key = demo_key

    # the countdown in the demo band ticks once a second
    threading.Thread(target=_tick_clock, args=(world,), daemon=True).start()
    return world


_live = None


def _tick_clock(world):
    while True:
        time.sleep(1)
        if _live is not None:
            _live.bump()


def run():
    global _live
    install()
    import tui
    screen = tui.TUI()
    _live = screen.live
    screen.toast("Demo mode: a simulated match. Press ] to jump to the next phase.", "info")
    screen.run()


if __name__ == "__main__":
    try:
        run()
    except AppError as e:
        print(e)
