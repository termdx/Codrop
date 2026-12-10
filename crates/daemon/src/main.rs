//! `codrop` — the live-sync daemon.
//!
//!   codrop run <dir> [--peer <endpoint-id>]   # watch + sync continuously
//!   codrop id  <dir>                           # print the dir's stable endpoint id
//!   codrop status [<dir>] [--watch]            # daemon state, acted out by the folder's waifu
//!
//! Fuses the phases into one process: watches `<dir>` (Phase 0), keeps the content-addressed
//! index (Phase 1), and syncs over iroh (Phase 2). Identity is a persisted key in
//! `<dir>/.codrop/endpoint.key`, so the EndpointId is stable across restarts.
//!
//! Connections are **symmetric**: every link (whether we dialed it or accepted it) both serves
//! the peer's requests and carries our pushes. So pointing one side at the other with a single
//! `--peer` gives **bidirectional** live sync — no need to configure both ends. The `--peer`
//! link auto-(re)connects in the background; on connect we pull the peer's files and push ours.
//!
//! Echo loops are impossible: an applied push lands in the index, so the watcher's `observe()`
//! of that write is a no-op (content-addressing).

mod picker;
mod upgrade;
mod waifu;

use anyhow::{anyhow, bail, Result};
use codrop_sync_engine::{Engine, FileRecord, Matcher};
use codrop_transport as net;
use iroh::endpoint::Connection;
use iroh::{Endpoint, EndpointId};
use notify::{RecursiveMode, Watcher};
use notify_debouncer_full::new_debouncer;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use waifu::{Mood, Style};

/// Snapshot the daemon writes to `<dir>/.codrop/status.json` for `status`/`stop` to read.
#[derive(Serialize, Deserialize)]
struct Status {
    pid: u32,
    endpoint_id: String,
    files: usize,
    peers: Vec<PeerStatus>,
    updated_ms: i64,
    /// Unix ms of our last push to a peer / of the last peer change applied here (0 = never).
    /// Defaulted so a status.json from an older daemon still parses.
    #[serde(default)]
    last_sent_ms: i64,
    #[serde(default)]
    last_recv_ms: i64,
}

#[derive(Serialize, Deserialize)]
struct PeerStatus {
    id: String,
    connected: bool,
}

/// Live connections to peers (inbound + the outbound `--peer` link).
type PeerSet = Arc<Mutex<Vec<Connection>>>;

/// Unix ms of our last push to any peer (0 = never) — the "sending" mood in `codrop status`.
type LastSent = Arc<AtomicI64>;

fn mark_sent(last_sent: &LastSent) {
    last_sent.store(now_ms(), Ordering::Relaxed);
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("run") => run(&args).await,
        Some("id") => id_cmd(&args),
        Some("pair") | Some("trust") => pair_cmd(&args),
        Some("ignore") => ignore_cmd(&args),
        Some("status") => status_cmd(&args).await,
        Some("waifu") => waifu_cmd(&args),
        Some("stop") => stop_cmd(&args),
        Some("upgrade") | Some("update") => upgrade::upgrade_cmd(&args),
        Some("--help") | Some("-h") | Some("help") | None => {
            print_help();
            Ok(())
        }
        Some("--version") | Some("-V") => {
            println!("codrop {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => {
            eprintln!("codrop: unknown command '{other}'\n");
            print_help();
            std::process::exit(2);
        }
    }
}

/// ASCII wordmark shown on `run` and `--help`.
const BANNER: &str = r#"
 ▄████▄   ▒█████  ▓█████▄  ██▀███   ▒█████   ██▓███
▒██▀ ▀█  ▒██▒  ██▒▒██▀ ██▌▓██ ▒ ██▒▒██▒  ██▒▓██░  ██▒
▒▓█    ▄ ▒██░  ██▒░██   █▌▓██ ░▄█ ▒▒██░  ██▒▓██░ ██▓▒
▒▓▓▄ ▄██▒▒██   ██░░▓█▄   ▌▒██▀▀█▄  ▒██   ██░▒██▄█▓▒ ▒
▒ ▓███▀ ░░ ████▓▒░░▒████▓ ░██▓ ▒██▒░ ████▓▒░▒██▒ ░  ░
░ ░▒ ▒  ░░ ▒░▒░▒░  ▒▒▓  ▒ ░ ▒▓ ░▒▓░░ ▒░▒░▒░ ▒▓▒░ ░  ░
  ░  ▒     ░ ▒ ▒░  ░ ▒  ▒   ░▒ ░ ▒░  ░ ▒ ▒░ ░▒ ░
░        ░ ░ ░ ▒   ░ ░  ░   ░░   ░ ░ ░ ░ ▒  ░░
░ ░          ░ ░     ░       ░         ░ ░
░                  ░"#;

fn banner() {
    // Only colorize on a real terminal — keep pipes and the detached daemon.log clean.
    if std::io::stdout().is_terminal() {
        const TEAL: &str = "\x1b[38;2;26;188;156m"; // solid letter blocks
        const LIGHT_TEAL: &str = "\x1b[38;2;130;220;205m"; // drop shadow
        const RESET: &str = "\x1b[0m";
        let color_of = |c: char| match c {
            '█' | '▓' | '▄' | '▀' | '▌' | '▐' => Some(TEAL),
            '▒' | '░' => Some(LIGHT_TEAL),
            _ => None,
        };
        let mut out = String::new();
        let mut cur: Option<&str> = None;
        for ch in BANNER.chars() {
            let want = color_of(ch);
            if want != cur {
                out.push_str(want.unwrap_or(RESET));
                cur = want;
            }
            out.push(ch);
        }
        if cur.is_some() {
            out.push_str(RESET);
        }
        println!("{out}");
    } else {
        println!("{BANNER}");
    }
    println!(
        "  live folder sync across your machines · v{}\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn print_help() {
    banner();
    print!(
        "\
A Dropbox for devs: zero-effort sync across your machines, over iroh.

USAGE:                        (<dir> is optional everywhere — defaults to the current directory)
    codrop run    [<dir>] [--peer <endpoint-id>] [--detach]
                                              Watch <dir> and sync with its paired peers
                                              (--detach / -d runs it in the background)
    codrop pair   [<dir>] <endpoint-id>       Pair <dir> with a peer (trust it + dial it)
    codrop ignore [<dir>] <file|subdir|glob>  Stop syncing matching paths (writes .codropignore)
    codrop id     [<dir>]                      Print <dir>'s stable endpoint id
    codrop status [<dir>] [--watch]            Daemon status: connected peers + sync state
                                              (--watch / -w keeps it live, animated)
    codrop stop   [<dir>]                      Stop the daemon running for <dir>
    codrop waifu  [<dir>]                      Pick the waifu shown by `status` (interactive)
    codrop waifu  [<dir>] <name>|off           Set it directly
    codrop waifu  list [<dir>]                 List the cast
    codrop waifu  show [<name>]               Preview a waifu's four moods
    codrop upgrade [--check]                   Update the `codrop` on your PATH to the latest
                                              release, via however it was installed (brew,
                                              cargo, installer); --check only reports
    codrop --help                             Show this help
    codrop --version                          Show the version

EXAMPLES:
    # from inside the folder you want to sync — no <dir> needed
    cd ~/code
    codrop id                                 # this folder's id
    codrop pair <other-endpoint-id>           # pair with the other machine (run on BOTH)
    codrop run                                # start syncing

    # or point at a folder explicitly (handy for scripts / remote dirs)
    codrop run ~/code --peer <other-endpoint-id>

NOTES:
    • Peers connect by EndpointId (a public key) — no IP addresses; works across NAT/relay.
    • Pairing is mutual: `codrop pair` on each side (or `run --peer <id>` as a one-shot shortcut).
      A daemon only talks to peers it's paired with; pairings persist in <dir>/.codrop/peers.
    • Pair every machine with every other for a full N-way mesh.
    • Ignores: node_modules/.git/target/dist/build/.next are skipped by default; add your own
      with `codrop ignore <pattern>` (or edit <dir>/.codropignore, gitignore syntax).
      Ignores are sender-side and sync between peers as .codropignore propagates.
    • State lives in <dir>/.codrop, added to .gitignore automatically.
    • `codrop status` shows the folder's waifu sending, receiving, waiting, or disconnected —
      a real image in Ghostty/kitty/WezTerm/iTerm2, pixel art elsewhere (CODROP_IMAGES=off to
      disable images). Custom art: <mood>.png files in ~/.config/codrop/waifus/<name>/.
"
    );
}

/// Print the stable endpoint id for `<dir>` without starting the daemon (generates the key on
/// first use). Use it to learn a folder's id for the other side's `--peer`.
fn id_cmd(args: &[String]) -> Result<()> {
    let dir = dir_or_cwd(args.get(2))?;
    std::fs::create_dir_all(&dir)?;
    let key = net::load_or_create_key(&dir.join(".codrop/endpoint.key"))?;
    // Creating .codrop here too → keep it consistent with `run` and out of git.
    codrop_sync_engine::ignore_state_in_git(&dir, &dir.join(".codrop"));
    println!("{}", key.public());
    Ok(())
}

/// Pair `<dir>` with a peer: remember its endpoint id so this daemon both trusts it (accepts its
/// connections) and dials it on `run`. Do this on each side, then just `codrop run`.
fn pair_cmd(args: &[String]) -> Result<()> {
    // `pair <id>` pairs the cwd; `pair <dir> <id>` pairs an explicit dir. The id is required, so
    // a lone argument is unambiguously the id.
    let rest: Vec<&String> = args.iter().skip(2).collect();
    let usage = || anyhow!("usage: codrop pair [<dir>] <endpoint-id>");
    let (dir, id_str) = match rest.as_slice() {
        [id] => (dir_or_cwd(None)?, id.as_str()),
        [d, id, ..] => (PathBuf::from(d.as_str()), id.as_str()),
        [] => return Err(usage()),
    };
    let id: EndpointId = id_str
        .parse()
        .map_err(|e| anyhow!("invalid endpoint id: {e}"))?;
    std::fs::create_dir_all(dir.join(".codrop"))?;
    pair_peer(&dir, id)?;
    println!("codrop: paired {} with {id}", dir.display());
    println!("  run `codrop run {}` to start syncing", dir.display());
    Ok(())
}

/// Add a pattern to `<dir>/.codropignore` so Codrop stops syncing matching paths. Accepts a
/// gitignore-style pattern (`*.log`, `.venv/`, `!keep.log`) or a file/subdir — a path under
/// `<dir>` is stored root-relative. Takes effect on the next `codrop run`.
fn ignore_cmd(args: &[String]) -> Result<()> {
    // `ignore <pattern>` targets the cwd; `ignore <dir> <pattern>` targets an explicit dir. The
    // pattern is required, so a lone argument is unambiguously the pattern.
    let rest: Vec<&String> = args.iter().skip(2).collect();
    let usage = || anyhow!("usage: codrop ignore [<dir>] <file|subdir|pattern>");
    let (dir, raw) = match rest.as_slice() {
        [pat] => (dir_or_cwd(None)?, pat.as_str()),
        [d, pat, ..] => (PathBuf::from(d.as_str()), pat.as_str()),
        [] => return Err(usage()),
    };
    std::fs::create_dir_all(&dir)?;
    // Normalize against the canonical root so tab-completed absolute paths become relative.
    let root = dir.canonicalize().unwrap_or(dir.clone());
    let pattern = codrop_sync_engine::normalize_pattern(&root, raw);
    if codrop_sync_engine::append_ignore(&root, &pattern)? {
        println!("codrop: ignoring '{pattern}' in {}", dir.display());
        println!(
            "  ({} updated — restart the daemon to apply)",
            codrop_sync_engine::IGNORE_FILE
        );
    } else {
        println!("codrop: already ignoring '{pattern}' in {}", dir.display());
    }
    Ok(())
}

/// The paired-peers file: endpoint ids this daemon trusts and dials.
fn peers_file(dir: &Path) -> PathBuf {
    dir.join(".codrop/peers")
}

/// Load the paired endpoint ids for `<dir>` (unknown/garbage lines are ignored).
fn load_peers(dir: &Path) -> Vec<EndpointId> {
    std::fs::read_to_string(peers_file(dir))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse::<EndpointId>().ok())
        .collect()
}

/// Add `id` to the paired-peers file (idempotent, persisted).
fn pair_peer(dir: &Path, id: EndpointId) -> Result<()> {
    let mut peers = load_peers(dir);
    if peers.contains(&id) {
        return Ok(());
    }
    peers.push(id);
    let body: String = peers.iter().map(|i| format!("{i}\n")).collect();
    if let Some(parent) = peers_file(dir).parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(peers_file(dir), body)?;
    Ok(())
}

/// Read the daemon's published status for `<dir>` and print peers + sync state, acted out by the
/// folder's waifu. `--watch` redraws it live until ctrl-c.
async fn status_cmd(args: &[String]) -> Result<()> {
    let rest = &args[2.min(args.len())..];
    let watch = rest.iter().any(|a| a == "--watch" || a == "-w");
    let dir = dir_or_cwd(rest.iter().find(|a| !a.starts_with('-')))?;
    if watch {
        return watch_status(&dir).await;
    }
    let (mood, info) = status_report(&dir)?;
    let mut painter = waifu::style().map(|style| waifu::Painter::new(style, false));
    print!("{}", present(painter.as_mut(), &dir, mood, 0, info));
    Ok(())
}

/// The daemon's current mood plus the plain status text for `<dir>`.
fn status_report(dir: &Path) -> Result<(Mood, Vec<String>)> {
    let status = match read_status(dir)? {
        Some(s) => s,
        None => {
            let line = format!("codrop: not running for {} (no daemon)", dir.display());
            return Ok((Mood::Disconnected, vec![line]));
        }
    };
    if !pid_alive(status.pid) {
        let line = format!(
            "codrop: not running ({} — last pid {} is gone)",
            dir.display(),
            status.pid
        );
        return Ok((Mood::Disconnected, vec![line]));
    }

    let now = now_ms();
    let age = (now - status.updated_ms).max(0) / 1000;
    let mut lines = vec![
        format!("codrop: running (pid {})", status.pid),
        format!("  endpoint id: {}", status.endpoint_id),
        format!("  tracking:    {} files", status.files),
        format!("  status:      live ({age}s ago)"),
    ];
    if status.peers.is_empty() {
        lines.push("  peers:       none connected".to_string());
    } else {
        lines.push(format!("  peers:       {} connected", status.peers.len()));
        for p in &status.peers {
            let mark = if p.connected { "●" } else { "○" };
            lines.push(format!("    {mark} {}", p.id));
        }
    }
    let mood = Mood::derive(
        true,
        status.peers.len(),
        status.last_sent_ms,
        status.last_recv_ms,
        now,
    );
    Ok((mood, lines))
}

/// Dress up `info` with the folder's waifu acting out `mood`: her picture beside the text on a
/// color terminal, a kaomoji line under NO_COLOR, and `info` untouched when piped (no `painter`)
/// or after `codrop waifu off`. Every line ends in a newline.
fn present(
    painter: Option<&mut waifu::Painter>,
    dir: &Path,
    mood: Mood,
    frame: usize,
    info: Vec<String>,
) -> String {
    // On a terminal, clear each line's leftovers (for `--watch` redraws); pipes stay plain.
    let eol = if painter.is_some() { "\x1b[K\n" } else { "\n" };
    let plain = |lines: Vec<String>| {
        lines
            .iter()
            .map(|l| format!("{l}{eol}"))
            .collect::<String>()
    };
    let (Some(painter), waifu::Choice::On(ch)) = (painter, waifu::load_choice(dir)) else {
        return plain(info);
    };
    let name = ch.styled_name(painter.style);
    let Some(art) = painter.art(&ch, mood, frame) else {
        // Style::Plain: a kaomoji instead of art.
        let mut out = vec![
            format!("{}  {name}: {}", mood.kaomoji(), ch.line(mood)),
            String::new(),
        ];
        out.extend(info);
        return plain(out);
    };
    let (dim, reset) = (waifu::DIM, waifu::RESET);
    let mut text = vec![
        format!("{name} {dim}·{reset} {}", mood.label()),
        format!("{dim}“{}”{reset}", ch.line(mood)),
        String::new(),
    ];
    text.extend(info);
    waifu::beside(&art, &text)
}

/// `status --watch`: redraw the status (and the waifu's animation) in place until ctrl-c. Re-reads
/// the folder's waifu each frame, so `codrop waifu <name>` elsewhere swaps her in live.
async fn watch_status(dir: &Path) -> Result<()> {
    use std::io::Write;
    let Some(style) = waifu::style() else {
        return Err(anyhow!("codrop status --watch needs a terminal"));
    };
    const TICK: Duration = Duration::from_millis(250);
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    let mut painter = waifu::Painter::new(style, true);
    let mut out = std::io::stdout();
    print!("\x1b[?25l\x1b[2J"); // hide the cursor, clear the screen
    let mut tick = 0usize;
    let result: Result<()> = loop {
        let (mood, mut info) = status_report(dir)
            .unwrap_or_else(|e| (Mood::Disconnected, vec![format!("codrop: {e}")]));
        info.push(String::new());
        info.push("watching — ctrl-c to stop".to_string());
        // A resize moves things around: make the painter redraw the image.
        painter.layout_salt = waifu::term_width();
        // Animation advances every other tick (~2 fps); the data refreshes every tick.
        let body = present(Some(&mut painter), dir, mood, tick / 2, info);
        // Lines arrive pre-cleared (never over the art); also clear anything left below from a
        // taller previous frame.
        let frame = format!("\x1b[H{body}\x1b[J");
        if let Err(e) = out.write_all(frame.as_bytes()).and_then(|_| out.flush()) {
            break Err(e.into());
        }
        tick = tick.wrapping_add(1);
        tokio::select! {
            _ = &mut ctrl_c => break Ok(()),
            _ = tokio::time::sleep(TICK) => {}
        }
    };
    print!("{}\x1b[?25h", painter.cleanup()); // free old frames, restore the cursor
    println!();
    result
}

/// `codrop waifu …`: list the cast, preview one, or pick the one `status` shows for `<dir>`.
fn waifu_cmd(args: &[String]) -> Result<()> {
    let rest: Vec<&str> = args.iter().skip(2).map(String::as_str).collect();
    let cwd = dir_or_cwd(None)?;
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    match rest.as_slice() {
        [] if interactive => waifu_pick(&cwd),
        [] | ["list"] => waifu_list(&cwd),
        ["list", dir, ..] => waifu_list(Path::new(dir)),
        ["pick"] => waifu_pick(&cwd),
        ["pick", dir, ..] => waifu_pick(Path::new(dir)),
        ["show"] => match waifu::load_choice(&cwd) {
            waifu::Choice::On(ch) => waifu_show(&ch),
            waifu::Choice::Off => waifu_show(&find_waifu(&cwd, waifu::default_waifu().name)?),
        },
        ["show", name, ..] => waifu_show(&find_waifu(&cwd, name)?),
        // A lone argument is a waifu name — unless it names no waifu but an existing directory,
        // in which case pick (or, piped, list) for that folder.
        [x] if parse_choice(&cwd, x).is_err() && Path::new(x).is_dir() => {
            if interactive {
                waifu_pick(Path::new(x))
            } else {
                waifu_list(Path::new(x))
            }
        }
        [name] => waifu_set(&cwd, parse_choice(&cwd, name)?),
        [dir, name, ..] => {
            let dir = Path::new(dir);
            waifu_set(dir, parse_choice(dir, name)?)
        }
    }
}

/// The interactive picker: an OpenTUI overlay in release builds, a numbered prompt otherwise.
fn waifu_pick(dir: &Path) -> Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("the waifu picker needs a terminal — use `codrop waifu <name>` instead");
    }
    if !dir.is_dir() {
        bail!("no such folder: {}", dir.display());
    }
    match picker::pick(dir)? {
        Some(name) => waifu_set(dir, parse_choice(dir, &name)?),
        None => {
            let kept = match waifu::load_choice(dir) {
                waifu::Choice::On(ch) => ch.name,
                waifu::Choice::Off => "off".to_string(),
            };
            println!("codrop: no change — {} keeps {kept}", dir.display());
            Ok(())
        }
    }
}

fn find_waifu(dir: &Path, name: &str) -> Result<waifu::Character> {
    waifu::resolve(dir, name).ok_or_else(|| {
        anyhow!(
            "unknown waifu '{name}' (choose from: {}, or off)",
            waifu::roster_names(dir)
        )
    })
}

fn parse_choice(dir: &Path, name: &str) -> Result<waifu::Choice> {
    match name {
        "off" | "none" => Ok(waifu::Choice::Off),
        _ => find_waifu(dir, name).map(waifu::Choice::On),
    }
}

fn waifu_set(dir: &Path, choice: waifu::Choice) -> Result<()> {
    waifu::save_choice(dir, &choice)?;
    // Creating .codrop here too → keep it consistent with `run` and out of git.
    codrop_sync_engine::ignore_state_in_git(dir, &dir.join(".codrop"));
    let ch = match choice {
        waifu::Choice::Off => {
            println!(
                "codrop: waifu off for {} — `codrop status` shows plain text",
                dir.display()
            );
            return Ok(());
        }
        waifu::Choice::On(ch) => ch,
    };
    let text = vec![
        format!("codrop: {} now watches over {}", ch.name, dir.display()),
        format!("  see her moods: codrop waifu show {}", ch.name),
        "  see her live:  codrop status --watch".to_string(),
    ];
    let mut painter = waifu::style().map(|style| waifu::Painter::new(style, false));
    match painter.as_mut().and_then(|p| p.art(&ch, Mood::Sending, 0)) {
        Some(art) => {
            let style = painter.as_ref().map_or(Style::Plain, |p| p.style);
            let (dim, reset) = (waifu::DIM, waifu::RESET);
            let mut t = vec![
                ch.styled_name(style),
                format!("{dim}“{}”{reset}", ch.line(Mood::Sending)),
                String::new(),
            ];
            t.extend(text);
            print!("{}", waifu::beside(&art, &t));
        }
        None => text.iter().for_each(|l| println!("{l}")),
    }
    Ok(())
}

fn waifu_list(dir: &Path) -> Result<()> {
    let current = match waifu::load_choice(dir) {
        waifu::Choice::On(ch) => Some(ch.name),
        waifu::Choice::Off => None,
    };
    let roster = waifu::roster(dir);
    if let Some(mut painter) = waifu::style().map(|style| waifu::Painter::new(style, false)) {
        let cards: Vec<(waifu::Art, String)> = roster
            .iter()
            .filter_map(|ch| {
                let art = painter.art(ch, Mood::Waiting, 0)?;
                let mark = if current.as_deref() == Some(&ch.name) {
                    " ♥"
                } else {
                    ""
                };
                Some((art, format!("{}{mark}", ch.styled_name(painter.style))))
            })
            .collect();
        if !cards.is_empty() {
            print!("{}", waifu::tile(&cards, waifu::term_width()));
            println!();
        }
    }
    println!(
        "codrop waifus for {} (current: {}):",
        dir.display(),
        current.as_deref().unwrap_or("off")
    );
    for ch in &roster {
        let mark = if current.as_deref() == Some(&ch.name) {
            "♥"
        } else {
            " "
        };
        println!("  {mark} {:<8} {}", ch.name, ch.blurb());
    }
    println!();
    println!("  pick:    codrop waifu               (interactive picker)");
    println!("           codrop waifu <name>        (or `off` for plain status)");
    println!("  preview: codrop waifu show <name>");
    println!("  custom:  put sending/receiving/waiting/disconnected.png in");
    println!("           ~/.config/codrop/waifus/<name>/ (or <dir>/.codrop/waifus/<name>/)");
    Ok(())
}

fn waifu_show(ch: &waifu::Character) -> Result<()> {
    let mut painter = waifu::style().map(|style| waifu::Painter::new(style, false));
    let style = painter.as_ref().map(|p| p.style);
    let title = match style {
        Some(style) => ch.styled_name(style),
        None => waifu::capitalize(&ch.name),
    };
    println!("{title} — {}\n", ch.blurb());
    if let Some(painter) = painter.as_mut() {
        let cards: Vec<(waifu::Art, String)> = Mood::ALL
            .iter()
            .filter_map(|&mood| Some((painter.art(ch, mood, 0)?, mood.label().to_string())))
            .collect();
        if !cards.is_empty() {
            print!("{}", waifu::tile(&cards, waifu::term_width()));
            println!();
        }
    }
    for mood in Mood::ALL {
        let face = if style == Some(Style::Plain) {
            format!("{}  ", mood.kaomoji())
        } else {
            String::new()
        };
        println!("  {:<13} {face}“{}”", mood.label(), ch.line(mood));
    }
    Ok(())
}

/// Stop the daemon running for `<dir>` (SIGTERM to its recorded pid).
fn stop_cmd(args: &[String]) -> Result<()> {
    let dir = dir_or_cwd(args.get(2))?;
    let pid = match read_status(&dir)? {
        Some(s) => s.pid,
        None => {
            println!("codrop: not running for {} (no daemon)", dir.display());
            return Ok(());
        }
    };
    let status_path = dir.join(".codrop/status.json");
    if !pid_alive(pid) {
        println!("codrop: not running (pid {pid} already gone)");
        let _ = std::fs::remove_file(&status_path);
        return Ok(());
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    let _ = std::fs::remove_file(&status_path);
    println!("codrop: stopped (pid {pid})");
    Ok(())
}

fn read_status(dir: &Path) -> Result<Option<Status>> {
    match std::fs::read_to_string(dir.join(".codrop/status.json")) {
        Ok(data) => Ok(Some(
            serde_json::from_str(&data).map_err(|e| anyhow!("corrupt status file: {e}"))?,
        )),
        Err(_) => Ok(None),
    }
}

/// True if a process with `pid` exists (signal 0 probe). Assumes same-user ownership.
fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// Periodically publish the daemon's live status to `<state>/status.json`.
/// Every second, so `status --watch` catches a send/receive while the waifu still acts it out.
fn spawn_status_writer(
    state_dir: PathBuf,
    endpoint: Endpoint,
    engine: Arc<Engine>,
    peers: PeerSet,
    last_sent: LastSent,
) {
    tokio::spawn(async move {
        loop {
            let snapshot = snapshot_status(&endpoint, &engine, &peers, &last_sent).await;
            let _ = write_status(&state_dir, &snapshot);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

async fn snapshot_status(
    endpoint: &Endpoint,
    engine: &Engine,
    peers: &PeerSet,
    last_sent: &LastSent,
) -> Status {
    let mut set = peers.lock().await;
    set.retain(|c| c.close_reason().is_none());
    let mut seen = HashSet::new();
    let peer_list: Vec<PeerStatus> = set
        .iter()
        .map(|c| c.remote_id().to_string())
        .filter(|id| seen.insert(id.clone())) // dedup (inbound + outbound to same peer)
        .map(|id| PeerStatus {
            id,
            connected: true,
        })
        .collect();
    drop(set);

    let files = engine.file_count().unwrap_or(0);

    Status {
        pid: std::process::id(),
        endpoint_id: endpoint.id().to_string(),
        files,
        peers: peer_list,
        updated_ms: now_ms(),
        last_sent_ms: last_sent.load(Ordering::Relaxed),
        last_recv_ms: engine.last_applied_ms(),
    }
}

fn write_status(state_dir: &Path, status: &Status) -> Result<()> {
    let tmp = state_dir.join("status.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(status)?)?;
    std::fs::rename(&tmp, state_dir.join("status.json"))?;
    Ok(())
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The directory a command operates on: the explicitly-given path, or the current working
/// directory when omitted. Lets every command be run from inside the synced folder with no
/// `<dir>` argument (git-style), while an explicit path still works for scripting/remote dirs.
fn dir_or_cwd(explicit: Option<&String>) -> Result<PathBuf> {
    match explicit {
        Some(p) => Ok(PathBuf::from(p)),
        None => {
            std::env::current_dir().map_err(|e| anyhow!("cannot determine current directory: {e}"))
        }
    }
}

/// Positional (non-flag) args after the subcommand: skips `--detach`/`-d` and consumes the value
/// after `--peer`, so `codrop run` and `codrop run --detach` correctly fall back to the cwd.
fn positionals(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip_next = false;
    for a in args.iter().skip(2) {
        if skip_next {
            skip_next = false;
            continue;
        }
        match a.as_str() {
            "--detach" | "-d" => {}
            "--peer" => skip_next = true,
            _ => out.push(a.clone()),
        }
    }
    out
}

/// Re-spawn this binary as a detached background process (new session, output to a log file),
/// then return so the parent exits. The child is given an explicit absolute `<dir>` (and `--peer`
/// if any) so it never has to re-resolve the cwd from a different working directory.
fn detach(dir: &Path, peer: Option<EndpointId>) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let dir = dir.canonicalize()?;
    let mut child_args = vec!["run".to_string(), dir.to_string_lossy().into_owned()];
    if let Some(id) = peer {
        child_args.push("--peer".to_string());
        child_args.push(id.to_string());
    }

    let state = dir.join(".codrop");
    std::fs::create_dir_all(&state)?;
    let log_path = state.join("daemon.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let log_err = log.try_clone()?;

    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.args(&child_args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid() is async-signal-safe and runs in the forked child before exec,
        // giving it a new session so it survives the terminal/shell closing.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let child = cmd.spawn()?;
    println!("codrop: running detached (pid {})", child.id());
    println!("  logs:  {}", log_path.display());
    println!("  id:    codrop id {}", dir.display());
    println!("  stop:  kill {}", child.id());
    Ok(())
}

async fn run(args: &[String]) -> Result<()> {
    // Resolve the target dir (first positional, else the cwd) and the optional --peer id up front,
    // so --detach can hand the child a fully-explicit argv.
    let pos = positionals(args);
    let dir = dir_or_cwd(pos.first())?;
    let peer: Option<EndpointId> = match args.iter().position(|a| a == "--peer") {
        Some(i) => Some(
            args.get(i + 1)
                .ok_or_else(|| anyhow!("--peer needs an endpoint id"))?
                .parse()
                .map_err(|e| anyhow!("invalid endpoint id: {e}"))?,
        ),
        None => None,
    };

    // --detach: re-spawn ourselves as a background process and return, before any heavy init.
    if args.iter().any(|a| a == "--detach" || a == "-d") {
        return detach(&dir, peer);
    }

    banner();
    std::fs::create_dir_all(&dir)?;
    let root = dir.canonicalize()?;

    // `--peer <id>` is shorthand for "pair this id, then run" — it's added to the peers file.
    if let Some(id) = peer {
        pair_peer(&dir, id)?;
    }

    // Paired peers: the accept loop trusts them, and we dial each of them (a full mesh forms
    // when every device is paired with the others).
    let paired = load_peers(&root);
    let trusted = Arc::new(paired.clone());

    // Ignore policy = built-in defaults + <root>/.codropignore, loaded once. Built on the
    // canonical root so it matches the absolute paths the watcher and scan hand it.
    let matcher = Arc::new(Matcher::load(&root));

    let engine = Arc::new(Engine::open(&root, root.join(".codrop"))?);
    let indexed = scan(&engine, &matcher, &root)?;

    let key = net::load_or_create_key(&root.join(".codrop/endpoint.key"))?;
    let endpoint = net::endpoint_with_key(key).await?;
    println!("codrop: watching {} ({indexed} files)", root.display());
    println!("  endpoint id: {}", endpoint.id());
    println!("  paired with {} peer(s)", paired.len());

    let peers: PeerSet = Arc::new(Mutex::new(Vec::new()));
    let last_sent: LastSent = Arc::new(AtomicI64::new(0));

    spawn_accept_loop(
        endpoint.clone(),
        engine.clone(),
        peers.clone(),
        trusted.clone(),
    );
    for &pid in &paired {
        spawn_peer_link(
            endpoint.clone(),
            engine.clone(),
            peers.clone(),
            last_sent.clone(),
            pid,
        );
    }
    spawn_status_writer(
        root.join(".codrop"),
        endpoint.clone(),
        engine.clone(),
        peers.clone(),
        last_sent.clone(),
    );

    // File watcher on a dedicated thread; events bridged to this async loop.
    let (raw_tx, raw_rx) = std::sync::mpsc::channel();
    let mut debouncer = new_debouncer(Duration::from_millis(400), None, raw_tx)?;
    debouncer.watcher().watch(&root, RecursiveMode::Recursive)?;
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
    std::thread::spawn(move || {
        for events in raw_rx.into_iter().flatten() {
            for event in events {
                for path in &event.event.paths {
                    let _ = ev_tx.send(path.clone());
                }
            }
        }
    });

    println!("live. ctrl-c to stop.");
    while let Some(path) = ev_rx.recv().await {
        if is_ignored(&matcher, &path) {
            continue;
        }

        // lstat (don't follow symlinks): a symlink is observed as a link, not its target; a real
        // directory event carries no record of its own (its files fire their own events).
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                // regular file or symlink → create/modify
                let obs = match engine.observe(&path) {
                    Ok(o) => o,
                    Err(e) => {
                        eprintln!("observe {}: {e}", path.display());
                        continue;
                    }
                };
                if !obs.changed {
                    continue; // unchanged content/mode/target (incl. just-applied pushes) → no echo
                }
                println!("changed: {} ({})", obs.path, describe(&obs.hash));
                let Some(rec) = engine.index().get(&obs.path)? else {
                    continue;
                };
                broadcast(&peers, &last_sent, &rec).await;
            }
            Err(_) => {
                // gone → possible deletion of a tracked file → tombstone + propagate
                match engine.observe_delete(&path) {
                    Ok(Some(tomb)) => {
                        println!("deleted: {}", tomb.path);
                        broadcast(&peers, &last_sent, &tomb).await;
                    }
                    Ok(None) => {} // not a tracked live file (dir, temp, already gone)
                    Err(e) => eprintln!("observe_delete {}: {e}", path.display()),
                }
            }
        }
    }

    Ok(())
}

/// Accept inbound connections from **trusted** peers only, register each, and serve it.
fn spawn_accept_loop(
    endpoint: Endpoint,
    engine: Arc<Engine>,
    peers: PeerSet,
    trusted: Arc<Vec<EndpointId>>,
) {
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let engine = engine.clone();
            let peers = peers.clone();
            let trusted = trusted.clone();
            tokio::spawn(async move {
                if let Ok(conn) = incoming.await {
                    let id = conn.remote_id();
                    if !trusted.contains(&id) {
                        eprintln!(
                            "rejected untrusted peer {} (codrop trust to allow)",
                            id.fmt_short()
                        );
                        conn.close(0u32.into(), b"untrusted");
                        return;
                    }
                    println!("peer connected: {}", id.fmt_short());
                    peers.lock().await.push(conn.clone());
                    if let Err(e) = net::serve_connection(engine, conn).await {
                        eprintln!("serve error ({}): {e}", id.fmt_short());
                    }
                }
            });
        }
    });
}

/// Keep the outbound `--peer` link alive: (re)connect, converge, register, and serve it.
fn spawn_peer_link(
    endpoint: Endpoint,
    engine: Arc<Engine>,
    peers: PeerSet,
    last_sent: LastSent,
    peer: EndpointId,
) {
    tokio::spawn(async move {
        loop {
            // Drop dead links, then connect if we don't already have a live one to `peer`.
            let connected = {
                let mut set = peers.lock().await;
                set.retain(|c| c.close_reason().is_none());
                set.iter().any(|c| c.remote_id() == peer)
            };
            if !connected {
                if let Ok(conn) = net::connect(&endpoint, peer).await {
                    println!("connected to peer {}", peer.fmt_short());
                    // Serve our side FIRST — push_all is now a notification, so the peer fetches
                    // chunks back over this connection while we're still inside push_all.
                    peers.lock().await.push(conn.clone());
                    {
                        let engine = engine.clone();
                        let conn = conn.clone();
                        tokio::spawn(async move {
                            if let Err(e) = net::serve_connection(engine, conn).await {
                                eprintln!("serve error ({}): {e}", peer.fmt_short());
                            }
                        });
                    }
                    match net::pull_over(&engine, &conn).await {
                        Ok(stats) => println!("  initial pull: {stats:?}"),
                        Err(e) => eprintln!("  initial pull failed: {e}"),
                    }
                    if let Err(e) = push_all(&engine, &conn, &last_sent).await {
                        eprintln!("  initial push failed: {e}");
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

/// Notify every live peer of a changed record; prune any connections that have closed. The
/// peer pulls only the chunks it's missing.
async fn broadcast(peers: &PeerSet, last_sent: &LastSent, rec: &FileRecord) {
    let conns: Vec<Connection> = peers.lock().await.clone();
    if !conns.is_empty() {
        mark_sent(last_sent);
    }
    let mut pushed = 0;
    for conn in &conns {
        match net::push(conn, rec).await {
            Ok(()) => pushed += 1,
            Err(e) => eprintln!("  push to {} failed: {e}", conn.remote_id().fmt_short()),
        }
    }
    peers.lock().await.retain(|c| c.close_reason().is_none());
    if pushed > 0 {
        println!("  -> pushed to {pushed} peer(s)");
    }
}

/// Notify a peer of every locally-indexed record (initial convergence). The peer pulls only the
/// chunks it lacks, and skips content it already has.
async fn push_all(engine: &Engine, conn: &Connection, last_sent: &LastSent) -> Result<()> {
    for rec in engine.local_records()? {
        mark_sent(last_sent);
        net::push(conn, &rec).await?;
    }
    Ok(())
}

fn is_ignored(matcher: &Matcher, path: &Path) -> bool {
    matcher.is_ignored(path, path.is_dir())
}

/// Short label for an observation's content: the hash prefix for a file, or `symlink` for a link
/// (whose hash is empty). Avoids slicing an empty string.
fn describe(hash: &str) -> String {
    if hash.is_empty() {
        "symlink".to_string()
    } else {
        hash[..12.min(hash.len())].to_string()
    }
}

/// Recursively observe every file under `root` (skipping ignored dirs) into the index. Uses the
/// entry's own file type (never follows symlinks), so a symlink is observed as a link and a
/// symlink-to-directory is not descended into.
fn scan(engine: &Engine, matcher: &Matcher, root: &Path) -> Result<usize> {
    let mut count = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // A live tree churns while we walk it (editors, browsers, iCloud): entries can vanish
        // between readdir and stat, and some files just aren't readable. One odd entry must
        // never kill the daemon — skip it with a warning. Only the root itself is fatal.
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if dir == root => return Err(e.into()),
            Err(e) => {
                eprintln!("scan: skipping {}: {e}", dir.display());
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else { continue };
            let Ok(ftype) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            let is_dir = ftype.is_dir(); // false for a symlink, even one pointing at a dir
            if matcher.is_ignored(&path, is_dir) {
                continue;
            }
            if ftype.is_symlink() || ftype.is_file() {
                match engine.observe(&path) {
                    Ok(_) => count += 1,
                    Err(e) => eprintln!("scan: skipping {}: {e}", path.display()),
                }
            } else if is_dir {
                stack.push(path);
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_from_an_older_daemon_still_parses() {
        let old = r#"{"pid":1,"endpoint_id":"x","files":2,"peers":[],"updated_ms":3}"#;
        let s: Status = serde_json::from_str(old).unwrap();
        assert_eq!((s.last_sent_ms, s.last_recv_ms), (0, 0));
    }
}
