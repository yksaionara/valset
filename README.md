<img src="assets/logo.png" width="96" alt="valset logo">

# valset (beta)

A live VALORANT match tracker plus a settings saver, in one small window made to be read at a glance mid-game: plain type, one colour for what matters, and nothing you don't read. You only need the Riot Client open.

- **Ranked only:** the board, tonight's score, recent games and met players all come from competitive matches. Other modes are skipped.
- **Live match:** rank, RR, peak rank, win rate, K/D, HS%, recent form, parties (duo / trio / stacks) and Vandal and Phantom skins for all ten players, without clicking anyone. It fills in by itself when you hit agent select.
- **Rank-up and derank games:** a mark on anyone, on either team, whose rank could change in this very match.
- **Player hints:** win and loss streaks, possible smurfs, possible win traders, players off their main agent, and a rough team edge.
- **Players you've met:** valset remembers who was in your matches. Tag someone *good* or *avoid*, write a note, and it shows up (with a warning for *avoid*) the next time you're in a game together.
- **Your session:** tonight's ranked wins, losses and RR, your rank progress, and a recap card after every match. When a match ranks you up, you climb the rank list.
- **You:** how many games the next rank is away, whether your RR is climbing, your best hours, who you win with, and which agent to pick (in agent select too).
- **Tray score:** tonight's RR next to the clock.
- **Dodge:** a button in agent select, plus a hotkey that works from inside the game.
- **Settings saves:** save and load your settings per Riot account, without opening, closing and reopening the game. Before a load it shows exactly what would change.
- **Appear offline:** friends don't see you're on or in a game, the way [Deceive](https://github.com/molenzwiebel/deceive) does it, built in.
- **Updates itself** from this repo's releases, every time it starts.
- **Looks:** six to pick from in Options, from the original monospaced one to big, high-contrast type.
- **Whole loadouts:** pick a player and press **L** (or click **loadout**) for every gun's skin and buddy, their card and sprays.
- **Agent mastery and side:** each agent picture has the player's mastery level in its corner, and the top bar says whether your team starts on attack or defense.
- **Discord status:** your map, live round score, agent and rank on your Discord profile, then the result after each match (turn it off in Options).
- **Closes to the tray:** the X keeps it running next to the clock; right-click the icon to quit.
- **Demo mode:** `valset demo` runs the whole screen on a simulated match, so you can look around without a game running.

> **Beta.** It works, but it isn't perfect yet. valset backs up the account before every load, and **Undo the last load** puts it back.

**Try it without a game:** run `valset demo`. A made-up lobby goes from the menus to agent select, the match and the result, over and over, and `]` (or the **Skip** button) skips to the next part. It uses a throwaway copy of your notes and saves, so nothing real changes.

## What it saves

| Part | Where it lives |
| --- | --- |
| Sensitivity, keybinds, crosshair, audio, general | Riot's cloud settings for the account |
| Video (resolution, window mode, graphics) | `GameUserSettings.ini` on this PC |

Some settings belong to the PC rather than the account, like your mic or headset device and your monitor. Those are never copied, so they stay as they are on the account you load onto.

## Use it

1. Download **`valset-setup.exe`** from the [latest release](https://github.com/yksaionara/valset/releases) and run it. It installs just for you (no admin prompt) and adds valset to the Start menu, plus a desktop shortcut if you want one.
2. Open the Riot Client and log in.
3. Open **valset** from the Start menu.

Rather not install anything? Download **`valset.exe`** instead and put it in its own folder; your saves go in a `profiles` folder next to it. Uninstall from **Settings › Apps**. It asks whether to keep your saves (they're kept by default).

Windows SmartScreen may warn you because the exe isn't signed. Click **More info**, then **Run anyway**.

The window has one size, picked so all ten players and one player's details fit with nothing to scroll. It follows Windows' display scaling, and gets a little smaller if your screen can't fit it. Put it anywhere: valset remembers the spot.

### Reading the board

Your team is on top, the enemy team under it. Every row has the player's agent, name, rank, RR, K/D, headshot %, win %, whether they won or lost their last 3 ranked games (newest first), and their Vandal and Phantom. Default guns are grey.

K/D and headshot % are from their **last 15 ranked games**, and win % is for their whole act. Riot has no total for K/D and headshots, so valset downloads each game: Riot hands out about 55 of those every two minutes, so a full lobby takes a few minutes. The numbers show from a player's first 3 games, without a colour, and settle as the rest come in (hover to see how many are in). Their whole act keeps adding up in the background: hover K/D or headshot % to see it. Players you've met before load faster. Blue numbers are good, grey ones are bad. Your own name is blue.

The bottom of the window shows everything about one player: rank progress, last matches, how many of their last 10 they won, the names of their skins, and buttons to write a note or mark them. That's you until you **click a player**. **Hover** anything for a short explanation. Messages show on the bottom line, so they never cover anything.

Next to the RR, two arrows show who has something at stake in this match:

| Mark | It means |
| --- | --- |
| `▲` | At 80 RR or more: a win could rank them up |
| `▼` | At 0 RR with no rank shield left: a loss drops them a rank |

Someone at 0 RR in the first tier of a rank (Gold 1, Platinum 1 and so on) can have shields that save them from dropping. valset reads how many are left, and only shows the mark when there are none. Win and loss sizes vary, so *rank up* is a good guess rather than a promise.

Labels on a player:

| Label | It means |
| --- | --- |
| `AVOID` / `GOOD` | You marked them that way |
| `WIN TRADER?` | Died 10 or more times more than they killed in at least 2 losses out of their last 3 games, or 4 out of their last 10 |
| `SMURF?` | A new account (low level, or few ranked games ever) with a rank, win rate or last 15 games too good for it. Hover it to see why |
| `DUO` / `TRIO` / `5-STACK` | Queued together with the players on the same line at the left edge |
| `MET BEFORE` | They've been in one of your matches |
| `WON LAST 3` / `LOST LAST 3` | On a streak |
| `MAINS JETT` | The agent they usually play, when it's not the one they're on |

*Smurf* and *win trader* are hints, not proof. **Win chance** is a rough guess from rank, K/D and win rate.

Only as many labels as fit are shown, the most important first.

### Keys

The five tabs are **Live**, **You**, **Players**, **Saves** and **Options**. Everything works with the mouse.

| Key | Does |
| --- | --- |
| `1` `2` `3` `4` `5` / `Tab` | Live · You · Players · Saves · Options |
| `↑` `↓` | Pick a player or a row |
| `Enter` | Save, load, change or open the highlighted row |
| `N` | Write a note on the picked player |
| `T` | Tag the picked player: good → avoid → none |
| `D` | Dodge (ranked agent select only, asks Y to confirm) |
| `Del` | Delete the highlighted save, or clear a player's note and tag |
| `D` | On a save: make it the default, or stop |
| `U` | Undo the last load (Saves) |
| `/` | Search players (Players) |
| `R` | Refresh your session (Live, between matches) |
| `Esc` | Cancel a question, go back to your own details |
| `Q` | Quit |

### Between matches

In the menus, Live shows your rank among the ones around it, how far the next one is, your last ranked match, and tonight's games with the RR each one gave. "Tonight" is your run of ranked games with no break longer than 2½ hours. The top bar keeps tonight's score on every screen.

### You

**You** (`2`) adds up your last 100 ranked games:

- **Next rank:** about how many games it takes at your win rate and RR per game, with a lucky and an unlucky guess. It's a forecast, not a promise.
- **RR health:** what you gain and lose per game, and the win rate you need to climb.
- **Best hours, who you win with, your agents:** win rates with the number of games behind them. Under 8 games shows a dash.

In agent select, your agents show where the enemy team will be. Agents your teammates have aren't suggested.

valset writes your games down in `profiles\games-<account>.json`. Riot only shares the RR of your newest games, so the forecast gets better as you play.

### Tray score

While valset is open, an icon next to the clock shows tonight's RR: blue when you're up, light when you're down. Hover for the full score, click to bring valset back. While valset is closed to the tray the icon is always there, even with this off. Windows may put it behind the **^** arrow; drag it out to keep it in view. Turn it off in **Options**.

### Notes and tags

Pick a player and press **N** to write a note, or click **Good** or **WinTrader/avoid** to mark them. The next time they're in your match it shows on their row, and an *avoid* tag also pops up a warning, in agent select too, so you still have time to dodge.

**Players** (`3`) lists everyone you've met, tagged players first. Your notes stay on this PC in `profiles\players.json`, next to your saves. Players who hide their name show as their agent; valset never shows or stores the name they hid.

### Staying out of your game's way

valset is a native Windows program written in Rust. It draws its own window without a browser or the GPU, and only when something changes or moves (the animations run at up to 60 frames a second while the game is open, and you can turn them off in **Options**). In the menus it asks the Riot Client on your PC whether a match has started, so it doesn't use the internet at all until agent select. Once a match has loaded it adds up everyone's act in the background, checks now and then for the match ending, and reads the ranks again every 3 minutes in case Riot was late with someone's last game. Finished matches, everyone's act totals and pictures are kept on disk, so players and agents you've already seen load instantly.

### Parties

Players joined by a line at the left edge queued together. **Your own party is exact:** it comes straight from Riot's party service, whether or not your duo is on your friends list, and nobody else is ever added to it. Friends in other parties come live from the Riot Client. For everyone else, valset looks through their last 25 games of any mode, the way Valorant Tracker does: Riot's match details record who was in whose party, so two players who queued together recently and are on the same team now are almost always queuing together again. Riot doesn't tell anyone who strangers are queued with until the match ends, so every tracker has to work it out from past games. Being random teammates before doesn't count.

The only stack it can't see is one that hasn't queued together in its last 25 games. Those players show no line.

### Dodging

In agent select, press **D** and then **Y**, or press the hotkey (default **Ctrl+Shift+D**) **twice within 3 seconds**. The first press beeps, so one slip can't dodge you. You can change the hotkey or turn it off in Options.

Dodging gets Riot's normal penalty: **you lose RR in competitive and get a queue cooldown**, the same as quitting agent select any other way.

### Appear offline

Click **open and appear offline** when the Riot Client is closed, or **appear offline** in the menus (it's in **Options** too). The Riot Client restarts by itself, so close VALORANT first. After that **hidden** shows at the top: click it to switch between offline and online, no restart needed.

- Lobby and match chat work as normal, and you can invite friends. They can't invite you while you're hidden.
- Riot chat runs through valset while you're hidden, so keep it open (the tray is fine). If it restarts, chat reconnects by itself.
- It only counts for that run of the Riot Client. Opened any other way, friends see you as usual.
- It works like [Deceive](https://github.com/molenzwiebel/deceive) by molenzwiebel and uses the certificate and address that project provides (`mln.cx` and `deceive-localhost.molenzwiebel.xyz`, which leads back to your own PC). If those go away, this stops working until valset is updated.

### Updates

Every time valset starts it checks this repo's [releases](https://github.com/yksaionara/valset/releases) (one small request to GitHub). When a newer one is out it installs it straight away: it downloads the new `valset.exe`, checks it against the SHA-256 checksum GitHub lists for it, swaps it in and restarts. The top bar shows how far along it is. Your saves and options are untouched. If anything fails, the old exe stays as it was and **update** at the top tries again. Offline, it carries on with the version you have.

### Settings

**Save:** go to **Saves** (`4`), click **+ Save my settings**, type a name (or just press Enter).

**Load:** close VALORANT, pick a save and click **Load**. valset lists each part (sensitivity, crosshair, keybinds, audio, general, video) with how many settings would change, and ticks just the parts that differ. Click a part to change that, then confirm. Your current settings are backed up first, and **U** undoes the load (the backup is kept for your last load only).

**One save per name:** saving an account again under the same name replaces the old save instead of adding a copy. Automatic backups work the same way: one per account, listed as *Before your last load*.

**An account that never opened VALORANT:** sign in to it in the Riot Client and load a save. valset stores the settings at Riot and makes the account's video folder on this PC, so there's no need to open the game first. There's nothing to back up, so that first load can't be undone.

**A default save:** pick a save and click **make default** (D). When you sign in to an account that never opened VALORANT, valset loads that save onto it by itself, as long as VALORANT is closed. An account that already has settings at Riot, or a VALORANT folder on this PC, is never touched. Saving again under the same name keeps it the default.

**Copy settings from one account to another:** save on account 1, switch to account 2 in the Riot Client, and load it. Saves from other accounts say which account they came from.

## Commands

```
valset demo                    the window on a simulated match (] skips ahead)
valset demo match              the same, but it opens on a match and waits for ]
valset status                  who's signed in
valset save main               save this account's settings
valset list                    your saves
valset load 1 -y --only sens,keybinds
valset undo -y                 undo the last load
valset delete 1 -y
valset export 1 main.zip       share a save
valset import main.zip
valset update                  look for a newer version
valset --version
```

## Releasing (for the maintainer)

1. Set `version` in `Cargo.toml`, e.g. `version = "0.6.0-beta"`, run `cargo build` so `Cargo.lock` follows, and commit both.
2. Tag that commit with the same version and push the tag:
   ```
   git tag v0.6.0-beta
   git push origin main v0.6.0-beta
   ```
3. The **release** GitHub Action (`.github/workflows/release.yml`) checks that the tag matches the version, runs the tests and `build.ps1`, and publishes the release with `valset-setup.exe` and `valset.exe`. A tag with a dash (`-beta`) becomes a pre-release. Every copy of valset sees it on its next start.

Edit the release notes on GitHub afterwards if you like. The first few lines show up in valset's Options screen.

To build on your own PC, run `.\build.ps1`. It puts `valset.exe` and `valset-setup.exe` in `dist\`. It needs [Rust](https://rustup.rs), and the setup needs [Inno Setup 6](https://jrsoftware.org/isdl.php); use `.\build.ps1 -NoSetup` for just the exe.

## Notes

- Your saves stay on your PC in the `profiles` folder next to valset.exe. Nothing gets uploaded anywhere apart from your own Riot settings.
- valset never asks for your password. It uses the login the Riot Client already has.
- Names and pictures come from the public [valorant-api.com](https://valorant-api.com). Players who hide their name in game show up as their agent here too.
- After you close the Riot Client's window it can stay in the background, signed out of everything. valset says it's asleep, and **open riot client** wakes it.
- If the Riot Client has been running for days it can lose its sign-in while the game keeps working. valset then says so. Sign in to the Riot Client again (or restart it) to fix it.
- It's Windows only.
- This is a fan project and isn't made or endorsed by Riot Games. Use it at your own risk.
