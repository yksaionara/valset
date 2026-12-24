//! `valset <command>` from a terminal, for scripts and for sharing saves.
use crate::riot::get_session;
use crate::saves::{self, CATEGORIES};
use crate::util::*;
use crate::{people, updater};
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};

const HELP: &str = "valset                         open the window
valset demo                    the window on a simulated match
valset status                  who's signed in
valset save [name]             save this account's settings
valset list                    your saves
valset load <save> -y          load a save (number, id or name)
       [--only sens,crosshair,keybinds,audio,general,video]
valset undo -y                 undo the last load
valset delete <save> -y        delete a save
valset export <save> [file]    pack a save into a .zip to share
valset import <file>           add a save from a .zip
valset update                  look for a newer version
valset open                    open the saves folder
valset --version";

pub fn run(args: &[String]) -> i32 {
    // a windowed program has no console of its own; output that goes to a file or pipe stays there
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    match go(args) {
        Ok(m) => {
            println!("{m}");
            0
        }
        Err(e) => {
            eprintln!("{}", e.msg);
            1
        }
    }
}

fn go(args: &[String]) -> R<String> {
    let yes = args.iter().any(|a| a == "-y" || a == "--yes");
    let only = args.iter().position(|a| a == "--only");
    let end = only.unwrap_or(args.len());
    let words: Vec<&str> = args[1..end.max(1)].iter().map(|s| s.as_str()).filter(|a| *a != "-y" && *a != "--yes").collect();
    let me = || get_session().ok().map(|s| s.puuid);
    let need = || words.first().copied().map_or_else(|| err("Which save? See: valset list"), Ok);
    let sure = |what: &str| if yes { Ok(()) } else { err(format!("This will {what}. Add -y to go ahead.")) };
    match args[0].as_str() {
        "--version" => Ok(format!("valset {VERSION}")),
        "status" => {
            let s = get_session()?;
            let game = if game_running() { "open" } else { "closed" };
            Ok(format!("Signed in as {}\nVALORANT is {game}\n{} players met", s.display(), people::listing().len()))
        }
        "save" => saves::do_save(&words.join(" ")),
        "list" | "ls" => {
            let v = saves::all(me().as_deref());
            let line = |(i, x): (usize, &saves::Snap)| format!("{:>3}  {}  {}  ({})", i + 1, x.created.replace('T', " "), x.title(), x.account);
            Ok(if v.is_empty() { "No saves yet.".into() } else { v.iter().enumerate().map(line).collect::<Vec<_>>().join("\n") })
        }
        "load" | "restore" => {
            let x = saves::find(need()?, me().as_deref())?;
            let mut cats = vec![];
            for a in only.map(|i| &args[i + 1..]).unwrap_or(&[]).iter().filter(|a| !a.starts_with('-')) {
                for c in a.split(',').filter(|c| !c.is_empty()) {
                    match CATEGORIES.iter().find(|k| **k == c) {
                        Some(k) => cats.push(*k),
                        None => return err(format!("Unknown part \"{c}\". Use: {}", CATEGORIES.join(", "))),
                    }
                }
            }
            if only.is_some() && cats.is_empty() {
                return err(format!("Which parts? Use: {}", CATEGORIES.join(", ")));
            }
            sure(&format!("load \"{}\" onto {}", x.title(), get_session()?.display()))?;
            saves::do_load(&x.id, if cats.is_empty() { &CATEGORIES } else { &cats })
        }
        "undo" => {
            sure("put this account's settings back how they were before the last load")?;
            saves::do_undo()
        }
        "delete" | "rm" => {
            let x = saves::find(need()?, me().as_deref())?;
            sure(&format!("delete \"{}\" ({})", x.title(), x.account))?;
            saves::do_delete(&x.id)
        }
        "export" => {
            let x = saves::find(need()?, me().as_deref())?;
            let file = words.get(1).map_or_else(|| PathBuf::from(format!("valset_{}.zip", x.id)), PathBuf::from);
            saves::export(&x, &file)?;
            Ok(format!("Exported to {}", file.display()))
        }
        "import" => saves::import(Path::new(words.first().copied().unwrap_or(""))),
        "update" => Ok(match updater::check(true)? {
            Some(r) => format!("{} is out. Install it from Options in the valset window.", r.tag),
            None => "You have the newest version.".into(),
        }),
        "open" => {
            std::fs::create_dir_all(profiles())?;
            std::process::Command::new("explorer").arg(profiles()).spawn()?;
            Ok(String::new())
        }
        "help" | "--help" | "-h" => Ok(HELP.into()),
        x => err(format!("Unknown command \"{x}\".\n\n{HELP}")),
    }
}
