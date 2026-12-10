//! The interactive waifu picker behind `codrop waifu` on a terminal.
//!
//! Builds with the `tui` feature (the release binaries) get a full-screen OpenTUI overlay: the
//! cast down the left, the highlighted waifu acting out her moods on the right. Builds without it
//! (`cargo install codrop`, which can't fetch OpenTUI's native library) get a numbered prompt.

use crate::waifu::{self, Character, Choice, Mood};
use anyhow::Result;
use std::path::Path;

/// What the list's last entry stands for.
const OFF: &str = "off";

/// The name of `dir`'s current waifu, or `None` if it's set to off.
fn current_name(dir: &Path) -> Option<String> {
    match waifu::load_choice(dir) {
        Choice::On(ch) => Some(ch.name),
        Choice::Off => None,
    }
}

/// Entry `i` of the picker list: the cast in roster order, then "off".
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
fn entry_name(roster: &[Character], i: usize) -> &str {
    roster.get(i).map_or(OFF, |ch| ch.name.as_str())
}

/// Where the cursor starts: on the folder's current pick.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
fn start_index(roster: &[Character], current: Option<&str>) -> usize {
    match current {
        Some(name) => roster.iter().position(|c| c.name == name).unwrap_or(0),
        None => roster.len(),
    }
}

/// Read an answer to the numbered prompt: a list number or a name. `None` = not understood.
#[cfg_attr(feature = "tui", allow(dead_code))]
fn parse_answer(answer: &str, names: &[&str]) -> Option<usize> {
    let answer = answer.trim();
    if let Ok(n) = answer.parse::<usize>() {
        return (1..=names.len()).contains(&n).then(|| n - 1);
    }
    let answer = if answer.eq_ignore_ascii_case("none") {
        OFF
    } else {
        answer
    };
    names.iter().position(|n| n.eq_ignore_ascii_case(answer))
}

/// Let the user pick a waifu for `dir`. Returns her name (or `"off"`), or `None` if they backed
/// out. Call only when stdin and stdout are terminals.
#[cfg(not(feature = "tui"))]
pub fn pick(dir: &Path) -> Result<Option<String>> {
    use std::io::{BufRead, Write};

    let roster = waifu::roster(dir);
    let current = current_name(dir);
    let mut names: Vec<&str> = roster.iter().map(|c| c.name.as_str()).collect();
    names.push(OFF);
    let heart = |name: &str| {
        let is_current = current.as_deref().unwrap_or(OFF) == name;
        if is_current {
            " ♥"
        } else {
            ""
        }
    };

    if let Some(mut painter) = waifu::style().map(|style| waifu::Painter::new(style, false)) {
        let cards: Vec<(waifu::Art, String)> = roster
            .iter()
            .enumerate()
            .filter_map(|(i, ch)| {
                let art = painter.art(ch, Mood::Waiting, 0)?;
                let label = format!(
                    "{} {}{}",
                    i + 1,
                    ch.styled_name(painter.style),
                    heart(&ch.name)
                );
                Some((art, label))
            })
            .collect();
        if !cards.is_empty() {
            print!("{}", waifu::tile(&cards, waifu::term_width()));
            println!();
        }
    }
    for (i, name) in names.iter().enumerate() {
        let about = roster
            .get(i)
            .map_or_else(|| "plain-text status, no waifu".to_string(), |c| c.blurb());
        println!("  {:>2}. {:<8}{:<3}{about}", i + 1, name, heart(name));
    }

    let keep = current.as_deref().unwrap_or(OFF);
    let stdin = std::io::stdin();
    loop {
        print!(
            "\npick a waifu [1-{}, or a name; enter keeps {keep}]: ",
            names.len()
        );
        std::io::stdout().flush()?;
        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 || line.trim().is_empty() {
            return Ok(None);
        }
        match parse_answer(&line, &names) {
            Some(i) => return Ok(Some(names[i].to_string())),
            None => println!("codrop: no waifu '{}' — try a number", line.trim()),
        }
    }
}

/// Let the user pick a waifu for `dir`. Returns her name (or `"off"`), or `None` if they backed
/// out. Call only when stdin and stdout are terminals.
#[cfg(feature = "tui")]
pub fn pick(dir: &Path) -> Result<Option<String>> {
    tui::run(dir)
}

#[cfg(feature = "tui")]
mod tui {
    use super::*;
    use opentui::native::ImageProtocol;
    use opentui::prelude::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::time::Duration;

    /// Illustration size in cells. Cells are about 1:2, so 30×15 shows a square picture.
    const IMG_COLS: u16 = 30;
    const IMG_ROWS: u16 = 15;
    /// Rasterization size: sharp at that cell size on a HiDPI screen.
    const IMG_PX: u32 = 512;
    /// One animation step; the mood moves on every `MOOD_TICKS` steps unless the user picked one.
    const TICK: Duration = Duration::from_millis(420);
    const MOOD_TICKS: usize = 8;
    const HEART: Color = Color::rgb(255, 120, 170);

    /// A picture: (list entry, mood index, animation frame).
    type Frame = (usize, usize, usize);

    struct State {
        roster: Vec<Character>,
        current: Option<String>,
        sel: Cell<usize>,
        mood: Cell<usize>,
        /// The user chose a mood with ←/→, so stop cycling.
        pinned: Cell<bool>,
        tick: Cell<usize>,
        /// Rasterized pictures by (entry, mood, frame).
        pngs: RefCell<HashMap<Frame, Option<Vec<u8>>>>,
        /// What the image widget shows now, so unchanged ticks skip re-decoding.
        shown: Cell<Option<Frame>>,
        /// The answer, set just before quitting.
        picked: RefCell<Option<String>>,
    }

    impl State {
        fn count(&self) -> usize {
            self.roster.len() + 1
        }

        fn is_current(&self, i: usize) -> bool {
            self.current.as_deref().unwrap_or(OFF) == entry_name(&self.roster, i)
        }

        fn mood(&self) -> Mood {
            Mood::ALL[self.mood.get()]
        }

        fn step_sel(&self, by: isize) {
            let n = self.count() as isize;
            self.sel
                .set(((self.sel.get() as isize + by).rem_euclid(n)) as usize);
        }

        fn step_mood(&self, by: isize) {
            let n = Mood::ALL.len() as isize;
            self.mood
                .set(((self.mood.get() as isize + by).rem_euclid(n)) as usize);
            self.pinned.set(true);
        }

        fn choose(&self, cx: &mut Cx<'_>) {
            *self.picked.borrow_mut() = Some(entry_name(&self.roster, self.sel.get()).to_string());
            cx.quit();
        }
    }

    fn rgb((r, g, b): (u8, u8, u8)) -> Color {
        Color::rgb(r, g, b)
    }

    struct Widgets {
        card: View,
        rows: Vec<Text>,
        image: ImageView,
        name: Text,
        blurb: Text,
        quote: Text,
        moods: Text,
    }

    impl Widgets {
        fn render(&self, st: &State, theme: &Theme) {
            let sel = st.sel.get();
            let ch = st.roster.get(sel);
            let accent = ch.map_or(theme.muted, |c| rgb(c.accent()));
            self.card.border_color(accent);

            for (i, row) in self.rows.iter().enumerate() {
                let name = entry_name(&st.roster, i);
                let heart = if st.is_current(i) { " ♥" } else { "" };
                let row_accent = st.roster.get(i).map_or(theme.muted, |c| rgb(c.accent()));
                if i == sel {
                    row.set_text(vec![
                        format!("▸ {name}").fg(row_accent).bold(),
                        heart.fg(HEART),
                    ]);
                } else {
                    row.set_text(vec![
                        format!("  {name}").fg(theme.foreground),
                        heart.fg(HEART),
                    ]);
                }
            }

            let Some(ch) = ch else {
                self.image.image(None);
                st.shown.set(None);
                self.name.set_text(vec![
                    "Off".fg(theme.muted).bold(),
                    "  (－‸－) zzZ".fg(theme.muted),
                ]);
                self.blurb
                    .set_text("No waifu — `codrop status` shows plain text.");
                self.quote.set_text("");
                self.moods.set_text("");
                return;
            };

            let mood = st.mood();
            let sparkle = if st.tick.get().is_multiple_of(2) {
                "✦"
            } else {
                "✧"
            };
            self.name.set_text(vec![
                waifu::capitalize(&ch.name).fg(accent).bold(),
                format!("  {sparkle}").fg(accent),
            ]);
            self.blurb.set_text(ch.blurb());
            self.quote
                .set_text(format!("“{}”", ch.line(mood)).fg(theme.foreground).italic());
            let mut spans = Vec::new();
            for (i, m) in Mood::ALL.iter().enumerate() {
                if i > 0 {
                    spans.push(" · ".fg(theme.muted));
                }
                spans.push(if *m == mood {
                    m.label().fg(accent).bold().underline()
                } else {
                    m.label().fg(theme.muted)
                });
            }
            self.moods.set_text(spans);

            let frame = st.tick.get() % ch.frame_count(mood);
            let key = (sel, st.mood.get(), frame);
            if st.shown.get() != Some(key) {
                let mut pngs = st.pngs.borrow_mut();
                let png = pngs
                    .entry(key)
                    .or_insert_with(|| ch.png(mood, frame, IMG_PX));
                match png {
                    Some(png) if self.image.load(png).is_ok() => {}
                    _ => {
                        self.image.image(None);
                    }
                }
                st.shown.set(Some(key));
            }
        }
    }

    /// Follow codrop's own image rules (`CODROP_IMAGES`, no images under tmux/screen): kitty when
    /// we know the terminal speaks it, text half-blocks when images are off, otherwise let
    /// OpenTUI probe the terminal (it also knows Sixel).
    fn image_protocol() -> ImageProtocol {
        use waifu::gfx;
        match gfx::detect() {
            Some(gfx::Protocol::Kitty) => ImageProtocol::Kitty,
            Some(gfx::Protocol::Iterm) => ImageProtocol::Auto,
            None if gfx::blocked() => ImageProtocol::Blocks,
            None => ImageProtocol::Auto,
        }
    }

    pub(super) fn run(dir: &Path) -> anyhow::Result<Option<String>> {
        let roster = waifu::roster(dir);
        let current = current_name(dir);
        let sel = start_index(&roster, current.as_deref());
        let st = Rc::new(State {
            roster,
            current,
            sel: Cell::new(sel),
            mood: Cell::new(
                Mood::ALL
                    .iter()
                    .position(|m| *m == Mood::Waiting)
                    .unwrap_or(0),
            ),
            pinned: Cell::new(false),
            tick: Cell::new(0),
            pngs: RefCell::new(HashMap::new()),
            shown: Cell::new(None),
            picked: RefCell::new(None),
        });

        let app = App::new(AppOptions::default().with_title("codrop · pick your waifu"))?;
        let theme = app.theme();
        app.root()
            .justify(Justify::Center)
            .align_items(Align::Center);

        let rows: Vec<Text> = (0..st.count())
            .map(|_| Text::new(&app, "").mouse_pointer(MousePointer::POINTER))
            .collect();
        let list = View::new(&app).column().width(16);
        for row in &rows {
            list.child(row);
        }
        let image = ImageView::new(&app)
            .size(IMG_COLS, IMG_ROWS)
            .protocol(image_protocol());
        let name = Text::new(&app, "");
        let blurb = Text::new(&app, "").fg(theme.muted).wrap(WrapMode::Word);
        let quote = Text::new(&app, "").wrap(WrapMode::Word);
        let moods = Text::new(&app, "");
        let detail = View::new(&app)
            .column()
            .gap(1)
            .width(46)
            .align_items(Align::Center)
            .child(&image)
            .child(&name)
            .child(&blurb)
            .child(&quote)
            .child(&moods);
        let card = View::new(&app)
            .border(BorderStyle::Rounded)
            .title(" ♡ pick your waifu ♡ ")
            .title_alignment(Alignment::Center)
            .bottom_title(" ↑↓ choose · ←→ mood · enter pick · esc cancel ")
            .bottom_title_alignment(Alignment::Center)
            .padding_x(3)
            .padding_y(1)
            .row()
            .gap(3)
            .child(&list)
            .child(&detail);
        app.root().add(&card);

        let ui = Rc::new(Widgets {
            card,
            rows,
            image,
            name,
            blurb,
            quote,
            moods,
        });
        ui.render(&st, &theme);

        for (i, row) in ui.rows.iter().enumerate() {
            let (st, ui) = (st.clone(), ui.clone());
            row.on_click(move |cx, _| {
                if st.sel.get() == i {
                    st.choose(cx);
                } else {
                    st.sel.set(i);
                    ui.render(&st, &theme);
                }
            });
        }

        app.set_interval(TICK, {
            let (st, ui) = (st.clone(), ui.clone());
            move |_cx| {
                let tick = st.tick.get() + 1;
                st.tick.set(tick);
                if !st.pinned.get() && tick.is_multiple_of(MOOD_TICKS) {
                    st.mood.set((st.mood.get() + 1) % Mood::ALL.len());
                }
                ui.render(&st, &theme);
            }
        });

        app.on_key({
            let (st, ui) = (st.clone(), ui.clone());
            move |cx, key| {
                if key.matches("up") || key.matches("k") {
                    st.step_sel(-1);
                } else if key.matches("down") || key.matches("j") || key.matches("tab") {
                    st.step_sel(1);
                } else if key.matches("left") || key.matches("h") {
                    st.step_mood(-1);
                } else if key.matches("right") || key.matches("l") {
                    st.step_mood(1);
                } else if key.matches("enter") || key.matches("space") {
                    st.choose(cx);
                    return;
                } else if key.matches("escape") || key.matches("q") {
                    cx.quit();
                    return;
                } else if let KeyCode::Char(c) = key.code {
                    match c.to_digit(10).map(|d| d as usize) {
                        Some(d) if (1..=st.count()).contains(&d) => st.sel.set(d - 1),
                        _ => return,
                    }
                } else {
                    return;
                }
                ui.render(&st, &theme);
            }
        });

        app.run()?;
        let picked = st.picked.borrow().clone();
        Ok(picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_by_number_or_name() {
        let names = ["hikari", "yuki", "mochi", "kuro", OFF];
        assert_eq!(parse_answer("1", &names), Some(0));
        assert_eq!(parse_answer(" 5\n", &names), Some(4));
        assert_eq!(parse_answer("0", &names), None);
        assert_eq!(parse_answer("6", &names), None);
        assert_eq!(parse_answer("Mochi", &names), Some(2));
        assert_eq!(parse_answer("none", &names), Some(4));
        assert_eq!(parse_answer("nobody", &names), None);
    }

    #[test]
    fn cursor_starts_on_the_current_pick() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = waifu::roster(tmp.path());
        assert_eq!(start_index(&roster, Some("mochi")), 2);
        assert_eq!(start_index(&roster, None), roster.len());
        assert_eq!(entry_name(&roster, roster.len()), OFF);
        assert_eq!(start_index(&roster, Some("gone")), 0);
    }
}
