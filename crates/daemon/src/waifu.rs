//! Waifu mascots for `codrop status`.
//!
//! Each folder picks one (`codrop waifu <name>`, persisted in `<dir>/.codrop/waifu`) and she acts
//! out the daemon's current [`Mood`]: sending, receiving, waiting, or disconnected.
//!
//! **How she's drawn** depends on the terminal:
//! - Terminals with an inline-image protocol (kitty, Ghostty, iTerm2, WezTerm) get real 2D
//!   illustrations — vector art from [`illust`], rasterized at the terminal's cell resolution and
//!   shown via [`gfx`].
//! - Other color terminals get the pixel-art sprite below.
//! - `NO_COLOR` gets a kaomoji; pipes get nothing (plain text stays plain).
//!
//! Users can add their own art: `<mood>.png` files in `<dir>/.codrop/waifus/<name>/` or
//! `~/.config/codrop/waifus/<name>/` (see [`Character`]).
//!
//! The fallback sprites are 24×24 pixel art drawn with half-block characters (`▀`: foreground = top pixel,
//! background = bottom pixel), so each terminal row carries two pixel rows and pixels come out
//! roughly square. A sprite is composed from layers: back hair → shared face/body → front hair →
//! the mood's expression + prop stamps. Characters share one body and one set of expressions;
//! what makes each distinct is her hair layers, her palette, and her lines.
//!
//! Grids use one character per pixel; ' ' is transparent. The palette letters are:
//!
//! | char | meaning            | char | meaning                |
//! |------|--------------------|------|------------------------|
//! | `K`  | line art           | `O`  | outfit                 |
//! | `S`  | skin               | `o`  | outfit accent / collar |
//! | `s`  | skin shade         | `R`  | ribbon / accessory     |
//! | `b`  | blush              | `M`  | open mouth             |
//! | `H`  | hair               | `P`  | envelope paper         |
//! | `h`  | hair shade         | `p`  | envelope seal          |
//! | `L`  | hair highlight     | `T`  | tears / rain           |
//! | `E`  | iris               | `Y`  | sparkles               |
//! | `e`  | iris (dark)        | `C`  | cloud                  |
//! | `W`  | eye shine          |      |                        |

pub mod gfx;
mod illust;

use std::collections::HashMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

/// Sprite width and height, in pixels.
pub const W: usize = 24;
pub const H: usize = 24;

/// How long after a send/receive the mascot keeps acting it out. Longer than the daemon's status
/// write interval (1s) so a single push is never missed between two `status` polls.
pub const RECENT_MS: i64 = 4_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Sending,
    Receiving,
    Waiting,
    Disconnected,
}

impl Mood {
    pub const ALL: [Mood; 4] = [
        Mood::Sending,
        Mood::Receiving,
        Mood::Waiting,
        Mood::Disconnected,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mood::Sending => "sending",
            Mood::Receiving => "receiving",
            Mood::Waiting => "waiting",
            Mood::Disconnected => "disconnected",
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// The mood for a daemon snapshot. No live peer → disconnected; otherwise whichever of
    /// send/receive happened most recently within [`RECENT_MS`], else waiting. Timestamps are
    /// unix ms, 0 meaning "never".
    pub fn derive(
        running: bool,
        connected: usize,
        last_sent_ms: i64,
        last_recv_ms: i64,
        now_ms: i64,
    ) -> Mood {
        if !running || connected == 0 {
            return Mood::Disconnected;
        }
        let recent = |t: i64| t > 0 && now_ms - t <= RECENT_MS;
        match (recent(last_sent_ms), recent(last_recv_ms)) {
            (true, true) if last_recv_ms >= last_sent_ms => Mood::Receiving,
            (true, _) => Mood::Sending,
            (false, true) => Mood::Receiving,
            (false, false) => Mood::Waiting,
        }
    }

    /// Text fallback for terminals without color (`NO_COLOR`).
    pub fn kaomoji(self) -> &'static str {
        match self {
            Mood::Sending => "(ﾉ>ω<)ﾉ ⌒[✉]",
            Mood::Receiving => "[✉] ⊂(◕‿◕)つ",
            Mood::Waiting => "(｡•ᴗ•｡) . . .",
            Mood::Disconnected => "(｡•́︿•̀｡)",
        }
    }
}

type Rgb = (u8, u8, u8);
type Grid = [&'static str; H];

/// Per-character colors. Everything not listed here (skin, line art, props) is shared.
struct Palette {
    hair: Rgb,
    hair_shade: Rgb,
    hair_light: Rgb,
    iris: Rgb,
    iris_dark: Rgb,
    outfit: Rgb,
    outfit_accent: Rgb,
    accessory: Rgb,
}

pub struct Waifu {
    pub name: &'static str,
    pub blurb: &'static str,
    /// Her 2D illustration (image-capable terminals).
    illust: &'static illust::Illust,
    hair_back: Grid,
    hair_front: Grid,
    palette: Palette,
    /// What she says in each mood, indexed like [`Mood::ALL`].
    lines: [&'static str; 4],
}

impl Waifu {
    /// Her signature color (hair) — used to tint her name.
    fn accent(&self) -> Rgb {
        self.palette.hair
    }

    fn color(&self, c: char) -> Option<Rgb> {
        let p = &self.palette;
        Some(match c {
            'K' => (59, 42, 51),
            'S' => (255, 228, 214),
            's' => (236, 186, 168),
            'b' => (255, 150, 170),
            'W' => (255, 255, 255),
            'M' => (214, 80, 100),
            'P' => (250, 248, 240),
            'p' => (230, 70, 80),
            'T' => (110, 190, 255),
            'Y' => (255, 215, 80),
            'C' => (150, 160, 178),
            'H' => p.hair,
            'h' => p.hair_shade,
            'L' => p.hair_light,
            'E' => p.iris,
            'e' => p.iris_dark,
            'O' => p.outfit,
            'o' => p.outfit_accent,
            'R' => p.accessory,
            _ => return None,
        })
    }
}

/// A small grid placed at (`x`, `y`) on top of a sprite — an eye, a mouth, a prop.
#[derive(Clone, Copy)]
struct Stamp {
    x: usize,
    y: usize,
    rows: &'static [&'static str],
}

const fn st(x: usize, y: usize, rows: &'static [&'static str]) -> Stamp {
    Stamp { x, y, rows }
}

// ── shared face + body ──────────────────────────────────────────────────────────────────────────

const BODY: Grid = [
    "                        ",
    "                        ",
    "                        ",
    "                        ",
    "      SSSSSSSSSSSS      ",
    "     SSSSSSSSSSSSSS     ",
    "     SSSSSSSSSSSSSS     ",
    "     SSSSSSSSSSSSSS     ",
    "     SSSSSSSSSSSSSS     ",
    "     SSSSSSSSSSSSSS     ",
    "     SSSSSSSSSSSSSS     ",
    "     SSSSSSSSSSSSSS     ",
    "     SSSSSSSSSSSSSS     ",
    "      SSSSSSSSSSSS      ",
    "       SSSSSSSSSS       ",
    "        sSSSSSSs        ",
    "          ssss          ",
    "          ssss          ",
    "      OOOOoSSoOOOO      ",
    "    OOOOOOOooOOOOOOO    ",
    "   OOOOOOOOooOOOOOOOO   ",
    "  OOOOOOOOOooOOOOOOOOO  ",
    "  OOOOOOOOOooOOOOOOOOO  ",
    "  OOOOOOOOOooOOOOOOOOO  ",
];

// ── expressions (eyes at x=7 / x=14, y=9; mouth around x=10..13, y=12..14) ─────────────────────

const EYE_L: usize = 7;
const EYE_R: usize = 14;
const EYE_Y: usize = 9;

const EYE_OPEN: &[&str] = &["KKK", "WeE", "EEE", "EEE"];
const EYE_SPARKLE: &[&str] = &["KKK", "WeW", "EEE", "EYE"];
const EYE_HAPPY: &[&str] = &["   ", " K ", "K K"];
const EYE_BLINK: &[&str] = &["   ", "   ", "KKK"];
const EYE_SAD_L: &[&str] = &["  K", "KKK", "WeE", "EEE"];
const EYE_SAD_R: &[&str] = &["K  ", "KKK", "WeE", "EEE"];

const BLUSH: [Stamp; 2] = [st(5, 13, &["bb"]), st(17, 13, &["bb"])];

const MOUTH_SMILE: Stamp = st(10, 12, &["K  K", " KK "]);
const MOUTH_OPEN: Stamp = st(10, 12, &["KKKK", "KMMK", " KK "]);
const MOUTH_O: Stamp = st(11, 12, &["KK", "MM", "KK"]);
const MOUTH_FROWN: Stamp = st(10, 12, &[" KK ", "K  K"]);

// ── props ───────────────────────────────────────────────────────────────────────────────────────

const ENVELOPE: &[&str] = &["PPPPP", "pPPPp", "PpPpP", "PPpPP", "PPPPP"];

/// One frame of a mood: everything stamped on top of the body + hair.
type Frame = &'static [Stamp];

const SENDING: &[Frame] = &[
    &[
        st(EYE_L, EYE_Y, EYE_HAPPY),
        st(EYE_R, EYE_Y, EYE_HAPPY),
        BLUSH[0],
        BLUSH[1],
        MOUTH_OPEN,
        st(19, 8, ENVELOPE),
        st(17, 14, &["Y"]),
    ],
    &[
        st(EYE_L, EYE_Y, EYE_HAPPY),
        st(EYE_R, EYE_Y, EYE_HAPPY),
        BLUSH[0],
        BLUSH[1],
        MOUTH_OPEN,
        st(19, 1, ENVELOPE),
        st(21, 7, &["Y"]),
        st(20, 10, &["Y"]),
    ],
];

const RECEIVING: &[Frame] = &[
    &[
        st(EYE_L, EYE_Y, EYE_SPARKLE),
        st(EYE_R, EYE_Y, EYE_SPARKLE),
        BLUSH[0],
        BLUSH[1],
        MOUTH_O,
        st(0, 0, ENVELOPE),
        st(2, 6, &["Y"]),
    ],
    &[
        st(EYE_L, EYE_Y, EYE_SPARKLE),
        st(EYE_R, EYE_Y, EYE_SPARKLE),
        BLUSH[0],
        BLUSH[1],
        MOUTH_O,
        st(0, 7, ENVELOPE),
        st(1, 4, &["Y"]),
        st(3, 2, &["Y"]),
    ],
];

const WAITING: &[Frame] = &[
    &[
        st(EYE_L, EYE_Y, EYE_OPEN),
        st(EYE_R, EYE_Y, EYE_OPEN),
        BLUSH[0],
        BLUSH[1],
        MOUTH_SMILE,
        st(19, 2, &["Y"]),
    ],
    &[
        st(EYE_L, EYE_Y, EYE_OPEN),
        st(EYE_R, EYE_Y, EYE_OPEN),
        BLUSH[0],
        BLUSH[1],
        MOUTH_SMILE,
        st(19, 2, &["Y Y"]),
    ],
    &[
        st(EYE_L, EYE_Y, EYE_BLINK),
        st(EYE_R, EYE_Y, EYE_BLINK),
        BLUSH[0],
        BLUSH[1],
        MOUTH_SMILE,
        st(19, 2, &["Y Y Y"]),
    ],
];

const CLOUD: &[&str] = &[" CCC ", "CCCCC"];

const DISCONNECTED: &[Frame] = &[
    &[
        st(EYE_L, EYE_Y, EYE_SAD_L),
        st(EYE_R, EYE_Y, EYE_SAD_R),
        MOUTH_FROWN,
        st(7, 13, &["T"]),
        st(19, 0, CLOUD),
        st(19, 3, &["T  T"]),
    ],
    &[
        st(EYE_L, EYE_Y, EYE_SAD_L),
        st(EYE_R, EYE_Y, EYE_SAD_R),
        MOUTH_FROWN,
        st(7, 14, &["T"]),
        st(16, 13, &["T"]),
        st(19, 0, CLOUD),
        st(20, 4, &["T  T"]),
    ],
];

fn frames(mood: Mood) -> &'static [Frame] {
    match mood {
        Mood::Sending => SENDING,
        Mood::Receiving => RECEIVING,
        Mood::Waiting => WAITING,
        Mood::Disconnected => DISCONNECTED,
    }
}

// ── the cast ────────────────────────────────────────────────────────────────────────────────────

pub const WAIFUS: &[Waifu] = &[
    Waifu {
        name: "hikari",
        illust: &illust::HIKARI,
        blurb: "genki twin-tails; cheers on every sync",
        hair_back: [
            "                        ",
            "         HHHHHH         ",
            "       HHHHHHHHHH       ",
            "     HHHHHHHHHHHHHH     ",
            "    HHHHHHHHHHHHHHHH    ",
            "  hHHHHHHHHHHHHHHHHHHh  ",
            " hHHHHHHHHHHHHHHHHHHHHh ",
            "hHHHHHHHHHHHHHHHHHHHHHHh",
            "HHHHHHHHHHHHHHHHHHHHHHHH",
            "HHHhHHHHHHHHHHHHHHHHhHHH",
            "HHh HHHHHHHHHHHHHHHH hHH",
            "HHh HHHHHHHHHHHHHHHH hHH",
            "HHh  HHHHHHHHHHHHHH  hHH",
            "HHh                  hHH",
            "HHh                  hHH",
            "hHh                  hHh",
            "hHH                  HHh",
            " HH                  HH ",
            " hH                  Hh ",
            " hH                  Hh ",
            "  h                  h  ",
            "                        ",
            "                        ",
            "                        ",
        ],
        hair_front: [
            "                        ",
            "         HHHHHH         ",
            "       HHHHHLLHHH       ",
            "     HHHHHHHLLHHHHH     ",
            "    HHHHHHHHHHHHHHHH    ",
            "  RRHHHHHHHHHHHHHHHHRR  ",
            " RRRRHHHHHHHHHHHHHHRRRR ",
            "  RRHHhHHHHhHHHHhHHHRR  ",
            "    HHH H  HH  H HHH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    Hh            hH    ",
            "    h              h    ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
        ],
        palette: Palette {
            hair: (255, 150, 190),
            hair_shade: (222, 98, 150),
            hair_light: (255, 210, 228),
            iris: (240, 160, 60),
            iris_dark: (176, 92, 32),
            outfit: (252, 248, 250),
            outfit_accent: (255, 110, 150),
            accessory: (225, 40, 70),
        },
        lines: [
            "Sending your files~! Catch!",
            "Ooh, a delivery! Thank you~",
            "All synced! Ready when you are!",
            "Huh? Where did everyone go...?",
        ],
    },
    Waifu {
        name: "yuki",
        illust: &illust::YUKI,
        blurb: "calm silver-haired class rep",
        hair_back: [
            "                        ",
            "         HHHHHH         ",
            "       HHHHHHHHHH       ",
            "     HHHHHHHHHHHHHH     ",
            "    HHHHHHHHHHHHHHHH    ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "                        ",
            "                        ",
            "                        ",
        ],
        hair_front: [
            "                        ",
            "         HHHHHH         ",
            "       HHHLLHHHHH       ",
            "     HHHHLLHHHHHHHH     ",
            "    HHHHHHHHHHHHHHHH    ",
            "    HHHHHHHHHHHHHHHH    ",
            "    HHHHHHHHHHHHHRRH    ",
            "    hHHhhHHhhHHhhHHh    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "   HHH            HHH   ",
            "   HHH            HHH   ",
            "   HHh            hHH   ",
            "   Hh              hH   ",
            "   h                h   ",
            "                        ",
        ],
        palette: Palette {
            hair: (222, 228, 242),
            hair_shade: (160, 170, 198),
            hair_light: (255, 255, 255),
            iris: (90, 170, 235),
            iris_dark: (40, 90, 170),
            outfit: (40, 55, 100),
            outfit_accent: (235, 240, 250),
            accessory: (220, 60, 80),
        },
        lines: [
            "I'll deliver these right away.",
            "Your changes have arrived safely.",
            "Everything is in order. Standing by.",
            "The link is down... I'll keep watch.",
        ],
    },
    Waifu {
        name: "mochi",
        illust: &illust::MOCHI,
        blurb: "sleepy bob-cut; snack enthusiast",
        hair_back: [
            "                        ",
            "         HHHHHH         ",
            "       HHHHHHHHHH       ",
            "     HHHHHHHHHHHHHH     ",
            "    HHHHHHHHHHHHHHHH    ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   HHHHHHHHHHHHHHHHHH   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "    hhhh        hhhh    ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
        ],
        hair_front: [
            "             HH         ",
            "         HHHHHH         ",
            "       HHHHHHLLHH       ",
            "     HHHHHHHHLLHHHH     ",
            "    HHHHHHHHHHHHHHHH    ",
            "    HHHHHHHHHHHHHHRH    ",
            "    HHHHHHHHHHHHHRRR    ",
            "    HHHhHHHHHHHhHHRH    ",
            "    HHH hHHH    hHHH    ",
            "    HH    h       HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    Hh            hH    ",
            "    h              h    ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
        ],
        palette: Palette {
            hair: (150, 95, 60),
            hair_shade: (106, 64, 40),
            hair_light: (198, 142, 96),
            iris: (90, 190, 110),
            iris_dark: (40, 120, 60),
            outfit: (246, 196, 92),
            outfit_accent: (255, 250, 236),
            accessory: (110, 200, 255),
        },
        lines: [
            "Mmh... sending, sending...",
            "Ooh, snacks-- I mean, files!",
            "Zzz... all synced... zzz...",
            "No peers... nap time, I guess.",
        ],
    },
    Waifu {
        name: "kuro",
        illust: &illust::KURO,
        blurb: "tsundere catgirl, nya",
        hair_back: [
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "    HHHHHHHHHHHHHHHH    ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "   hHHHHHHHHHHHHHHHHh   ",
            "    hHHHHHHHHHHHHHHh    ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
        ],
        hair_front: [
            "    H              H    ",
            "    HH    HHHH    HH    ",
            "    HbH HHHHHHHH HbH    ",
            "    HbbHHHHHHHHHHbbH    ",
            "    HHHHHHHHHHHHHHHH    ",
            "    HHHHHLLHHHHHHHHH    ",
            "    HHHHHHHHHHHHHHHH    ",
            "    HHhHHHHhHHHhHHHH    ",
            "    HH hH  Hh  Hh HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    HH            HH    ",
            "    Hh            hH    ",
            "     h            h     ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
            "                        ",
        ],
        palette: Palette {
            hair: (72, 66, 94),
            hair_shade: (46, 41, 62),
            hair_light: (132, 122, 164),
            iris: (255, 195, 50),
            iris_dark: (200, 120, 20),
            outfit: (128, 88, 190),
            outfit_accent: (232, 222, 246),
            accessory: (255, 195, 50),
        },
        lines: [
            "F-fine, I'll send them. Not for you!",
            "Hmph. Got your files, nya.",
            "...I'm NOT waiting for you or anything.",
            "They left?! W-whatever. I don't care.",
        ],
    },
];

pub fn find(name: &str) -> Option<&'static Waifu> {
    WAIFUS.iter().find(|w| w.name.eq_ignore_ascii_case(name))
}

pub fn default_waifu() -> &'static Waifu {
    &WAIFUS[0]
}

// ── characters: the built-in cast, plus custom PNG art ──────────────────────────────────────────

/// A waifu as the user sees her: a built-in, a built-in whose art the user replaced, or a fully
/// custom one. Custom art is a folder named after her holding `sending.png`, `receiving.png`,
/// `waiting.png` and `disconnected.png` (missing moods fall back to `waiting.png`, then any of
/// them), plus an optional `lines.txt` — what she says in each mood, one line each, same order.
/// Folders are looked up in `<dir>/.codrop/waifus/` first, then `~/.config/codrop/waifus/`.
pub struct Character {
    pub name: String,
    builtin: Option<&'static Waifu>,
    custom: Option<PathBuf>,
    custom_lines: Vec<String>,
}

/// What a fully custom waifu says when her folder has no `lines.txt`.
const GENERIC_LINES: [&str; 4] = [
    "Sending your files!",
    "New files, coming in!",
    "All synced. Waiting for changes~",
    "Disconnected... nobody's here.",
];

impl Character {
    pub fn line(&self, mood: Mood) -> String {
        let i = mood.index();
        match (self.custom_lines.get(i), self.builtin) {
            (Some(line), _) => line.clone(),
            (None, Some(w)) => w.lines[i].to_string(),
            (None, None) => GENERIC_LINES[i].to_string(),
        }
    }

    pub fn blurb(&self) -> String {
        match (&self.custom, self.builtin) {
            (Some(dir), Some(w)) => format!("{} (custom art: {})", w.blurb, dir.display()),
            (Some(dir), None) => format!("custom art: {}", dir.display()),
            (None, Some(w)) => w.blurb.to_string(),
            (None, None) => String::new(),
        }
    }

    /// Her signature color (a built-in's hair; pink for fully custom waifus).
    pub fn accent(&self) -> (u8, u8, u8) {
        self.builtin.map_or((255, 150, 190), Waifu::accent)
    }

    /// Her picture for `mood` as PNG bytes: custom art as-is, or the built-in illustration
    /// rasterized at `px`×`px` (animation `frame`, wrapping).
    #[cfg_attr(not(feature = "tui"), allow(dead_code))]
    pub fn png(&self, mood: Mood, frame: usize, px: u32) -> Option<Vec<u8>> {
        match (self.custom_png(mood), self.builtin) {
            (Some(path), _) => std::fs::read(path).ok(),
            (None, Some(w)) => {
                let frame = frame % illust::frame_count(mood);
                gfx::png(&illust::svg(w.illust, mood, frame), px).ok()
            }
            (None, None) => None,
        }
    }

    /// Her name, bold and tinted in her signature color.
    pub fn styled_name(&self, style: Style) -> String {
        let name = capitalize(&self.name);
        let accent = self.accent();
        match style {
            Style::Plain => name,
            _ => format!("\x1b[1m{}{name}{RESET}", sgr(style, 38, accent)),
        }
    }

    /// The PNG to show for `mood`, if she has custom art.
    fn custom_png(&self, mood: Mood) -> Option<PathBuf> {
        let dir = self.custom.as_ref()?;
        std::iter::once(mood)
            .chain([Mood::Waiting])
            .chain(Mood::ALL)
            .map(|m| dir.join(format!("{}.png", m.label())))
            .find(|p| p.is_file())
    }

    /// How many animation frames she has for `mood`.
    pub fn frame_count(&self, mood: Mood) -> usize {
        if self.custom_png(mood).is_some() {
            1
        } else {
            illust::frame_count(mood)
        }
    }
}

/// Where custom art folders live, most specific first.
fn custom_roots(dir: &Path) -> Vec<PathBuf> {
    let mut roots = vec![dir.join(".codrop/waifus")];
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    if let Some(config) = config {
        roots.push(config.join("codrop/waifus"));
    }
    roots
}

fn has_art(dir: &Path) -> bool {
    Mood::ALL
        .iter()
        .any(|m| dir.join(format!("{}.png", m.label())).is_file())
}

/// Names are folder names — keep them to a safe charset (no `/`, no `..`) and off the reserved
/// words the `waifu` command uses.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "off" | "none" | "show" | "list" | "pick")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Look up a waifu by name for `<dir>`: built-in, custom, or a built-in with custom art.
pub fn resolve(dir: &Path, name: &str) -> Option<Character> {
    if !valid_name(name) {
        return None;
    }
    let builtin = find(name);
    let custom = custom_roots(dir)
        .into_iter()
        .map(|root| root.join(name))
        .find(|d| has_art(d));
    if builtin.is_none() && custom.is_none() {
        return None;
    }
    let custom_lines = custom
        .as_ref()
        .and_then(|d| std::fs::read_to_string(d.join("lines.txt")).ok())
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(4)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    Some(Character {
        name: builtin.map_or_else(|| name.to_string(), |w| w.name.to_string()),
        builtin,
        custom,
        custom_lines,
    })
}

/// Everyone available for `<dir>`: the built-ins, then custom waifus (alphabetically).
pub fn roster(dir: &Path) -> Vec<Character> {
    let mut names: Vec<String> = WAIFUS.iter().map(|w| w.name.to_string()).collect();
    let mut custom: Vec<String> = custom_roots(dir)
        .iter()
        .filter_map(|root| std::fs::read_dir(root).ok())
        .flatten()
        .flatten()
        .filter(|e| has_art(&e.path()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n) && find(n).is_none())
        .collect();
    custom.sort();
    custom.dedup();
    names.extend(custom);
    names.iter().filter_map(|n| resolve(dir, n)).collect()
}

pub fn roster_names(dir: &Path) -> String {
    roster(dir)
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

// ── per-folder choice ───────────────────────────────────────────────────────────────────────────

/// Which mascot a folder shows (`codrop waifu <name>`), or none (`codrop waifu off`).
pub enum Choice {
    On(Character),
    Off,
}

fn choice_file(dir: &Path) -> PathBuf {
    dir.join(".codrop/waifu")
}

/// The folder's chosen mascot; the default waifu when none was picked (or she's gone).
pub fn load_choice(dir: &Path) -> Choice {
    let raw = std::fs::read_to_string(choice_file(dir)).unwrap_or_default();
    match raw.trim() {
        "off" => Choice::Off,
        name => Choice::On(
            resolve(dir, name)
                .or_else(|| resolve(dir, default_waifu().name))
                .expect("built-ins always resolve"),
        ),
    }
}

pub fn save_choice(dir: &Path, choice: &Choice) -> std::io::Result<()> {
    let body = match choice {
        Choice::On(c) => c.name.as_str(),
        Choice::Off => "off",
    };
    std::fs::create_dir_all(dir.join(".codrop"))?;
    std::fs::write(choice_file(dir), format!("{body}\n"))
}

// ── rendering ───────────────────────────────────────────────────────────────────────────────────

/// How (and whether) to draw art on stdout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// 24-bit color half-block art.
    TrueColor,
    /// Half-block art quantized to the xterm 256-color palette.
    Ansi256,
    /// A terminal that asked for no color (`NO_COLOR`): kaomoji only.
    Plain,
}

/// The style for stdout, or `None` when it isn't a terminal — pipes, scripts and the detached
/// daemon's log keep their plain output. `CLICOLOR_FORCE=1` forces art even when piped.
pub fn style() -> Option<Style> {
    let env_set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty() && v != "0");
    let forced = env_set("CLICOLOR_FORCE");
    if !forced && !std::io::stdout().is_terminal() {
        return None;
    }
    if env_set("NO_COLOR") {
        return Some(Style::Plain);
    }
    let colorterm = std::env::var("COLORTERM").unwrap_or_default();
    if colorterm.contains("truecolor") || colorterm.contains("24bit") {
        Some(Style::TrueColor)
    } else {
        Some(Style::Ansi256)
    }
}

type Pixels = [[Option<Rgb>; W]; H];

/// Compose `waifu`'s pixel sprite acting out `mood`; `frame` cycles through the mood's animation.
fn compose(waifu: &Waifu, mood: Mood, frame: usize) -> Pixels {
    let mut px: Pixels = [[None; W]; H];
    let mut paint = |x0: usize, y0: usize, rows: &[&str]| {
        for (dy, row) in rows.iter().enumerate() {
            for (dx, c) in row.chars().enumerate() {
                let (x, y) = (x0 + dx, y0 + dy);
                if x < W && y < H {
                    if let Some(rgb) = waifu.color(c) {
                        px[y][x] = Some(rgb);
                    }
                }
            }
        }
    };
    paint(0, 0, &waifu.hair_back);
    paint(0, 0, &BODY);
    paint(0, 0, &waifu.hair_front);
    let frames = frames(mood);
    for s in frames[frame % frames.len()] {
        paint(s.x, s.y, s.rows);
    }
    px
}

/// Shrink a decoded image to a `W`×`H` sprite (centered, aspect kept; mostly-transparent cells
/// stay transparent) — the pixel fallback for custom art.
fn downsample(img: &resvg::tiny_skia::Pixmap) -> Pixels {
    let mut px: Pixels = [[None; W]; H];
    let (iw, ih) = (img.width() as usize, img.height() as usize);
    let scale = iw.max(ih) as f32 / W as f32;
    let (ox, oy) = (
        (W as f32 - iw as f32 / scale) / 2.0,
        (H as f32 - ih as f32 / scale) / 2.0,
    );
    let data = img.data(); // premultiplied RGBA
    for (y, row) in px.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            let sx0 = (((x as f32 - ox) * scale).max(0.0) as usize).min(iw);
            let sy0 = (((y as f32 - oy) * scale).max(0.0) as usize).min(ih);
            let sx1 = (((x as f32 + 1.0 - ox) * scale).ceil().max(0.0) as usize).min(iw);
            let sy1 = (((y as f32 + 1.0 - oy) * scale).ceil().max(0.0) as usize).min(ih);
            let mut sum = [0u64; 4];
            let mut n = 0u64;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let i = (sy * iw + sx) * 4;
                    for (k, s) in sum.iter_mut().enumerate() {
                        *s += data[i + k] as u64;
                    }
                    n += 1;
                }
            }
            if n == 0 || sum[3] * 2 < n * 255 {
                continue; // outside the image, or mostly transparent
            }
            let un = |c: u64| ((c * 255) / sum[3]).min(255) as u8;
            *cell = Some((un(sum[0]), un(sum[1]), un(sum[2])));
        }
    }
    px
}

/// Render a sprite as `H / 2` half-block lines, each exactly `W` columns wide.
fn render_pixels(px: &Pixels, style: Style) -> Vec<String> {
    let fg = |c: Rgb| sgr(style, 38, c);
    let bg = |c: Rgb| sgr(style, 48, c);
    (0..H / 2)
        .map(|row| {
            let mut line = String::new();
            for x in 0..W {
                let (top, bottom) = (px[row * 2][x], px[row * 2 + 1][x]);
                match (top, bottom) {
                    (None, None) => line.push(' '),
                    (Some(t), None) => line.push_str(&format!("{}▀{RESET}", fg(t))),
                    (None, Some(b)) => line.push_str(&format!("{}▄{RESET}", fg(b))),
                    (Some(t), Some(b)) if t == b => line.push_str(&format!("{}█{RESET}", fg(t))),
                    (Some(t), Some(b)) => line.push_str(&format!("{}{}▀{RESET}", fg(t), bg(b))),
                }
            }
            line
        })
        .collect()
}

/// `waifu`'s pixel sprite in `mood` as terminal lines (the fallback when images aren't supported).
#[cfg(test)]
fn render(waifu: &Waifu, mood: Mood, frame: usize, style: Style) -> Vec<String> {
    render_pixels(&compose(waifu, mood, frame), style)
}

// ── painting: images where the terminal supports them, pixel sprites elsewhere ──────────────────

/// How many terminal rows tall a waifu is drawn (same as the pixel sprite).
pub const ART_ROWS: usize = H / 2;

/// A drawn waifu, ready to lay out: `cols`×`rows` cells.
pub struct Art {
    pub cols: usize,
    pub rows: usize,
    body: ArtBody,
}

enum ArtBody {
    /// Pixel sprite: one string per row.
    Lines(Vec<String>),
    /// Inline image: an escape that draws the whole image at the cursor without moving it.
    /// Empty when the image is already on screen (`status --watch`).
    Image(String),
}

impl Art {
    /// What to print at the start of terminal row `i` of the art.
    fn row(&self, i: usize) -> &str {
        match &self.body {
            ArtBody::Lines(lines) => lines.get(i).map_or("", String::as_str),
            ArtBody::Image(esc) if i == 0 => esc,
            ArtBody::Image(_) => "",
        }
    }

    fn is_image(&self) -> bool {
        matches!(self.body, ArtBody::Image(_))
    }
}

/// A rendered image, kept so redraws don't re-rasterize (and, for kitty, don't re-upload).
struct Rendered {
    png: Vec<u8>,
    cols: usize,
    kitty_id: Option<u32>,
}

/// Draws waifus for one command's output. In `live` mode (`status --watch`, which redraws in
/// place) it only re-emits an image when it changed, and swaps kitty placements cleanly.
pub struct Painter {
    pub style: Style,
    proto: Option<gfx::Protocol>,
    cell: (f32, f32),
    live: bool,
    cache: HashMap<String, Rendered>,
    next_id: u32,
    /// Live mode: (key, kitty id) of the image currently on screen.
    shown: Option<(String, Option<u32>)>,
    /// Live mode: changes when the layout moves (e.g. terminal resized), forcing a redraw.
    pub layout_salt: usize,
}

impl Painter {
    pub fn new(style: Style, live: bool) -> Self {
        let proto = match style {
            Style::Plain => None,
            _ => gfx::detect(),
        };
        Painter {
            style,
            proto,
            cell: gfx::cell_size(),
            live,
            cache: HashMap::new(),
            next_id: kitty_id_base(),
            shown: None,
            layout_salt: 0,
        }
    }

    /// `ch` acting out `mood` (animation `frame`), or `None` under [`Style::Plain`].
    pub fn art(&mut self, ch: &Character, mood: Mood, frame: usize) -> Option<Art> {
        if self.style == Style::Plain {
            return None;
        }
        let frame = frame % ch.frame_count(mood);
        if let Some(proto) = self.proto {
            if let Some(art) = self.image_art(ch, mood, frame, proto) {
                return Some(art);
            }
        }
        let px = match (ch.custom_png(mood), ch.builtin) {
            (Some(path), _) => std::fs::read(path)
                .ok()
                .and_then(|bytes| resvg::tiny_skia::Pixmap::decode_png(&bytes).ok())
                .map(|img| downsample(&img))?,
            (None, Some(w)) => compose(w, mood, frame),
            (None, None) => return None,
        };
        Some(Art {
            cols: W,
            rows: ART_ROWS,
            body: ArtBody::Lines(render_pixels(&px, self.style)),
        })
    }

    fn image_art(
        &mut self,
        ch: &Character,
        mood: Mood,
        frame: usize,
        proto: gfx::Protocol,
    ) -> Option<Art> {
        let rows = ART_ROWS;
        let custom = ch.custom_png(mood);
        let key = match &custom {
            Some(path) => format!("{}|{}", ch.name, path.display()),
            None => format!("{}|{}|{frame}", ch.name, mood.label()),
        };
        if !self.cache.contains_key(&key) {
            let (png, w, h) = match (&custom, ch.builtin) {
                (Some(path), _) => {
                    let bytes = std::fs::read(path).ok()?;
                    let img = resvg::tiny_skia::Pixmap::decode_png(&bytes).ok()?;
                    let (w, h) = (img.width(), img.height());
                    (bytes, w, h)
                }
                (None, Some(w)) => {
                    // Rasterize at the size it'll be shown, so it's crisp but not oversized.
                    let px = (rows as f32 * self.cell.1).round().clamp(192.0, 768.0) as u32;
                    (
                        gfx::png(&illust::svg(w.illust, mood, frame), px).ok()?,
                        px,
                        px,
                    )
                }
                (None, None) => return None,
            };
            let cols = (rows as f32 * self.cell.1 * w as f32 / h as f32 / self.cell.0)
                .round()
                .max(1.0) as usize;
            let rendered = Rendered {
                png,
                cols,
                kitty_id: None,
            };
            self.cache.insert(key.clone(), rendered);
        }

        let live_key = format!("{key}|{}", self.layout_salt);
        let unchanged = self.live && self.shown.as_ref().is_some_and(|(k, _)| *k == live_key);
        let previous = self.shown.as_ref().and_then(|(_, id)| *id);
        let next_id = &mut self.next_id;
        let r = self.cache.get_mut(&key)?;
        let cols = r.cols;
        let mut esc = String::new();
        if !unchanged {
            match proto {
                gfx::Protocol::Kitty => {
                    let id = match r.kitty_id {
                        Some(id) => id,
                        None => {
                            let id = *next_id;
                            *next_id += 1;
                            esc.push_str(&gfx::kitty_transmit(id, &r.png));
                            r.kitty_id = Some(id);
                            id
                        }
                    };
                    if self.live {
                        if let Some(prev) = previous {
                            esc.push_str(&gfx::kitty_hide(prev));
                        }
                    }
                    esc.push_str(&gfx::kitty_place(id, cols, rows));
                }
                gfx::Protocol::Iterm => esc.push_str(&gfx::iterm_inline(&r.png, cols, rows)),
            }
            if self.live {
                self.shown = Some((live_key, r.kitty_id));
            }
        }
        Some(Art {
            cols,
            rows,
            body: ArtBody::Image(esc),
        })
    }

    /// Escapes to run on exit from live mode: free every uploaded image except the one on screen.
    pub fn cleanup(&self) -> String {
        let shown = self.shown.as_ref().and_then(|(_, id)| *id);
        self.cache
            .values()
            .filter_map(|r| r.kitty_id)
            .filter(|id| Some(*id) != shown)
            .map(gfx::kitty_free)
            .collect()
    }
}

/// A starting kitty image id unlikely to collide with ids from earlier runs: images persist in the
/// terminal (and its scrollback) after we exit, and re-uploading under a used id would repaint
/// those old placements.
fn kitty_id_base() -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ d.as_secs())
        .unwrap_or(0);
    let seed = nanos ^ ((std::process::id() as u64) << 20);
    (seed % 4_000_000) as u32 * 1000 + 1
}

// ── layout ──────────────────────────────────────────────────────────────────────────────────────

const GAP: usize = 3;

/// Column-absolute cursor move (1-based).
fn goto_col(col: usize) -> String {
    format!("\x1b[{}G", col + 1)
}

/// Make room for `rows` rows below the cursor before drawing an image there (so it can't be
/// clipped at the bottom of the screen), returning to the start.
fn reserve(rows: usize) -> String {
    if rows == 0 {
        return String::new();
    }
    format!("{}\x1b[{rows}A", "\n".repeat(rows))
}

/// `art` with `text` vertically centered to its right — or `text` below it when the terminal is
/// too narrow for both. Every line ends in clear-to-end-of-line + newline; the clear always happens
/// to the right of the art, since iTerm2-style images live in the cells and would be erased.
pub fn beside(art: &Art, text: &[String]) -> String {
    let text_w = text.iter().map(|l| visible_width(l)).max().unwrap_or(0);
    let stacked = art.cols + GAP + text_w > term_width();
    let (top, text_col) = if stacked {
        (art.rows + 1, 0)
    } else {
        (art.rows.saturating_sub(text.len()) / 2, art.cols + GAP)
    };
    let total = art.rows.max(top + text.len());
    let mut out = if art.is_image() {
        reserve(total)
    } else {
        String::new()
    };
    for i in 0..total {
        out.push('\r');
        out.push_str(art.row(i));
        if let Some(t) = i.checked_sub(top).and_then(|j| text.get(j)) {
            out.push_str(&goto_col(text_col));
            out.push_str(t);
        } else if i < art.rows {
            out.push_str(&goto_col(art.cols)); // step past the art before clearing
        }
        out.push_str("\x1b[K\n");
    }
    out
}

/// Cards (art + a centered label under it) laid out left to right, wrapping to fit `max_w`.
pub fn tile(cards: &[(Art, String)], max_w: usize) -> String {
    let cw = cards.iter().map(|(a, _)| a.cols).max().unwrap_or(W);
    let rows = cards.iter().map(|(a, _)| a.rows).max().unwrap_or(0);
    let per_row = ((max_w + GAP) / (cw + GAP)).max(1);
    let mut out = String::new();
    for (n, chunk) in cards.chunks(per_row).enumerate() {
        if n > 0 {
            out.push('\n');
        }
        if chunk.iter().any(|(a, _)| a.is_image()) {
            out.push_str(&reserve(rows + 1));
        }
        for i in 0..rows {
            out.push('\r');
            for (j, (art, _)) in chunk.iter().enumerate() {
                out.push_str(&goto_col(j * (cw + GAP)));
                out.push_str(art.row(i));
            }
            // Clear only past the last card (clearing over an image would erase it).
            out.push_str(&goto_col((chunk.len() - 1) * (cw + GAP) + cw));
            out.push_str("\x1b[K\n");
        }
        out.push('\r');
        for (j, (_, label)) in chunk.iter().enumerate() {
            out.push_str(&goto_col(j * (cw + GAP)));
            out.push_str(&center(label, cw));
        }
        out.push_str("\x1b[K\n");
    }
    out
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

pub const RESET: &str = "\x1b[0m";
pub const DIM: &str = "\x1b[2m";

/// An SGR color escape: `base` 38 = foreground, 48 = background.
fn sgr(style: Style, base: u8, (r, g, b): Rgb) -> String {
    match style {
        Style::Ansi256 => format!("\x1b[{base};5;{}m", to_ansi256(r, g, b)),
        _ => format!("\x1b[{base};2;{r};{g};{b}m"),
    }
}

/// Nearest xterm-256 color: the 6×6×6 cube or the 24-step gray ramp, whichever is closer.
fn to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| {
        (0..6)
            .min_by_key(|&i| (LEVELS[i] as i32 - v as i32).abs())
            .unwrap()
    };
    let (ri, gi, bi) = (near(r), near(g), near(b));
    let cube = (LEVELS[ri], LEVELS[gi], LEVELS[bi]);
    let avg = (r as u32 + g as u32 + b as u32) / 3;
    let gi_ramp = ((avg.saturating_sub(8)) / 10).min(23) as u8;
    let gray = 8 + gi_ramp * 10;
    let dist = |(cr, cg, cb): (u8, u8, u8)| {
        let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
        d(cr, r) + d(cg, g) + d(cb, b)
    };
    if dist((gray, gray, gray)) < dist(cube) {
        232 + gi_ramp
    } else {
        16 + 36 * ri as u8 + 6 * gi as u8 + bi as u8
    }
}

/// Visible width of a string, ignoring SGR escapes.
pub fn visible_width(s: &str) -> usize {
    let mut width = 0;
    let mut in_escape = false;
    for c in s.chars() {
        match (in_escape, c) {
            (false, '\x1b') => in_escape = true,
            (true, 'm') => in_escape = false,
            (true, _) => {}
            (false, _) => width += 1,
        }
    }
    width
}

/// `text` centered in `w` columns (by visible width).
pub fn center(text: &str, w: usize) -> String {
    let pad = w.saturating_sub(visible_width(text)) / 2;
    format!("{}{text}", " ".repeat(pad))
}

/// Width of the controlling terminal (stdout), or 80 if unknown.
pub fn term_width() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: TIOCGWINSZ only writes into the winsize struct we pass.
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0
            && ws.ws_col > 0
        {
            return ws.ws_col as usize;
        }
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(80)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: &str = " KSsbHhLEeWOoRMPpTYC";

    fn check_grid(what: &str, rows: &[&str]) {
        for (y, row) in rows.iter().enumerate() {
            assert_eq!(row.chars().count(), W, "{what}: row {y} is not {W} wide");
            for c in row.chars() {
                assert!(KNOWN.contains(c), "{what}: unknown pixel {c:?} in row {y}");
            }
        }
    }

    #[test]
    fn grids_are_well_formed() {
        check_grid("BODY", &BODY);
        for w in WAIFUS {
            check_grid(&format!("{} back", w.name), &w.hair_back);
            check_grid(&format!("{} front", w.name), &w.hair_front);
        }
    }

    #[test]
    fn stamps_fit_and_use_known_pixels() {
        for mood in Mood::ALL {
            assert!(!frames(mood).is_empty(), "{mood:?} has no frames");
            for frame in frames(mood) {
                for s in *frame {
                    assert!(s.y + s.rows.len() <= H, "{mood:?}: stamp overflows bottom");
                    for row in s.rows {
                        assert!(s.x + row.chars().count() <= W, "{mood:?}: stamp overflows");
                        assert!(row.chars().all(|c| KNOWN.contains(c)));
                    }
                }
            }
        }
    }

    #[test]
    fn every_waifu_has_a_line_per_mood_and_a_unique_name() {
        let mut seen = std::collections::HashSet::new();
        for w in WAIFUS {
            assert!(seen.insert(w.name), "duplicate waifu {}", w.name);
            assert_eq!(w.name, w.name.to_lowercase());
            assert_ne!(w.name, "off");
            for mood in Mood::ALL {
                assert!(!w.lines[mood.index()].is_empty());
            }
        }
    }

    #[test]
    fn render_is_fixed_size() {
        for w in WAIFUS {
            for mood in Mood::ALL {
                for f in 0..frames(mood).len() {
                    for style in [Style::TrueColor, Style::Ansi256] {
                        let lines = render(w, mood, f, style);
                        assert_eq!(lines.len(), H / 2);
                        assert!(lines.iter().all(|l| visible_width(l) == W));
                    }
                }
            }
        }
    }

    #[test]
    fn mood_derivation() {
        let now = 1_000_000;
        assert_eq!(Mood::derive(false, 3, now, now, now), Mood::Disconnected);
        assert_eq!(Mood::derive(true, 0, now, now, now), Mood::Disconnected);
        assert_eq!(Mood::derive(true, 1, 0, 0, now), Mood::Waiting);
        assert_eq!(Mood::derive(true, 1, now - 500, 0, now), Mood::Sending);
        assert_eq!(Mood::derive(true, 1, 0, now - 500, now), Mood::Receiving);
        // both recent → the latest wins
        assert_eq!(
            Mood::derive(true, 1, now - 100, now - 900, now),
            Mood::Sending
        );
        assert_eq!(
            Mood::derive(true, 1, now - 900, now - 100, now),
            Mood::Receiving
        );
        // stale activity → back to waiting
        let stale = now - RECENT_MS - 1;
        assert_eq!(Mood::derive(true, 1, stale, stale, now), Mood::Waiting);
    }

    #[test]
    fn choice_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert_eq!(
            on_name(load_choice(d)).as_deref(),
            Some(default_waifu().name)
        );
        save_choice(d, &Choice::On(resolve(d, "kuro").unwrap())).unwrap();
        assert_eq!(on_name(load_choice(d)).as_deref(), Some("kuro"));
        save_choice(d, &Choice::Off).unwrap();
        assert_eq!(on_name(load_choice(d)), None);
        std::fs::write(d.join(".codrop/waifu"), "nobody\n").unwrap();
        assert_eq!(
            on_name(load_choice(d)).as_deref(),
            Some(default_waifu().name)
        );
    }

    fn on_name(c: Choice) -> Option<String> {
        match c {
            Choice::On(ch) => Some(ch.name),
            Choice::Off => None,
        }
    }

    /// A 2×1 red PNG, for custom-art tests.
    fn tiny_png() -> Vec<u8> {
        let mut img = resvg::tiny_skia::Pixmap::new(2, 1).unwrap();
        img.fill(resvg::tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        img.encode_png().unwrap()
    }

    #[test]
    fn custom_waifus_from_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let art = d.join(".codrop/waifus/aoi");
        std::fs::create_dir_all(&art).unwrap();
        std::fs::write(art.join("waiting.png"), tiny_png()).unwrap();
        std::fs::write(art.join("lines.txt"), "Off you go!\nWelcome home!\n").unwrap();

        let aoi = resolve(d, "aoi").expect("custom waifu resolves");
        assert!(roster(d).iter().any(|c| c.name == "aoi"));
        // Missing moods fall back to waiting.png; missing lines to the generic ones.
        assert_eq!(aoi.custom_png(Mood::Sending), Some(art.join("waiting.png")));
        assert_eq!(aoi.line(Mood::Sending), "Off you go!");
        assert_eq!(aoi.line(Mood::Waiting), GENERIC_LINES[2]);
        // Unknown names and path tricks don't resolve.
        assert!(resolve(d, "nobody").is_none());
        assert!(resolve(d, "../aoi").is_none());
        // Custom art on a built-in's name overrides her art but keeps her lines.
        std::fs::create_dir_all(d.join(".codrop/waifus/kuro")).unwrap();
        std::fs::write(d.join(".codrop/waifus/kuro/sending.png"), tiny_png()).unwrap();
        let kuro = resolve(d, "kuro").unwrap();
        assert!(kuro.custom_png(Mood::Sending).is_some());
        assert_eq!(kuro.line(Mood::Sending), find("kuro").unwrap().lines[0]);
    }

    #[test]
    fn downsample_keeps_aspect_and_transparency() {
        let px = downsample(&resvg::tiny_skia::Pixmap::decode_png(&tiny_png()).unwrap());
        // 2×1 image → full width, middle half of the rows; the rest stays transparent.
        assert_eq!(px[H / 2][0], Some((255, 0, 0)));
        assert_eq!(px[0][0], None);
        assert_eq!(px[H - 1][W - 1], None);
    }

    #[test]
    fn every_illustration_renders() {
        for w in WAIFUS {
            for mood in Mood::ALL {
                for f in 0..illust::frame_count(mood) {
                    let img = gfx::rasterize(&illust::svg(w.illust, mood, f), 64)
                        .unwrap_or_else(|e| panic!("{} {mood:?} #{f}: {e}", w.name));
                    let opaque = img.pixels().iter().filter(|p| p.alpha() > 0).count();
                    assert!(
                        opaque > 64 * 64 / 3,
                        "{} {mood:?} #{f} is mostly empty",
                        w.name
                    );
                }
            }
        }
    }

    /// Replay a layout's escapes, tracking the cursor: returns the (row, col) of every image drawn
    /// and of every clear-to-end-of-line.
    type Positions = Vec<(i64, i64)>;

    fn replay(out: &str) -> (Positions, Positions) {
        let (mut row, mut col) = (0i64, 0i64);
        let (mut images, mut clears) = (vec![], vec![]);
        let mut rest = out;
        while let Some(c) = rest.chars().next() {
            if let Some(after) = rest.strip_prefix("\x1b_G") {
                images.push((row, col)); // our fake image escape; doesn't move the cursor
                rest = &after[after.find("\x1b\\").unwrap() + 2..];
            } else if let Some(after) = rest.strip_prefix("\x1b[") {
                let end = after.find(|c: char| c.is_ascii_alphabetic()).unwrap();
                let n: i64 = after[..end].parse().unwrap_or(1);
                match &after[end..=end] {
                    "A" => row -= n,
                    "G" => col = n - 1,
                    "K" => clears.push((row, col)),
                    _ => {}
                }
                rest = &after[end + 1..];
            } else {
                match c {
                    '\n' => row += 1,
                    '\r' => col = 0,
                    _ => col += 1,
                }
                rest = &rest[c.len_utf8()..];
            }
        }
        (images, clears)
    }

    fn fake_image(cols: usize, rows: usize) -> Art {
        Art {
            cols,
            rows,
            body: ArtBody::Image("\x1b_Gfake\x1b\\".into()),
        }
    }

    /// No clear-to-end-of-line may start inside an image's cells.
    fn assert_clears_spare_images(out: &str, cols: usize, rows: usize) {
        let (images, clears) = replay(out);
        assert!(!images.is_empty());
        for (r, c) in clears {
            for &(ir, ic) in &images {
                let on_image_row = r >= ir && r < ir + rows as i64;
                assert!(
                    !(on_image_row && c < ic + cols as i64),
                    "clear at row {r} col {c} erases the image at ({ir}, {ic})"
                );
            }
        }
    }

    #[test]
    fn layout_never_clears_over_images() {
        let text: Vec<String> = (0..3).map(|i| format!("line {i}")).collect();
        assert_clears_spare_images(&beside(&fake_image(10, 6), &text), 10, 6);
        assert_clears_spare_images(&beside(&fake_image(10, 6), &[]), 10, 6);
        let cards: Vec<(Art, String)> = (0..5)
            .map(|i| (fake_image(10, 6), format!("card {i}")))
            .collect();
        assert_clears_spare_images(&tile(&cards, 40), 10, 6);
    }

    #[test]
    fn layout_places_text_beside_pixel_art() {
        let art = Art {
            cols: 2,
            rows: 2,
            body: ArtBody::Lines(vec!["ab".into(), "cd".into()]),
        };
        let out = beside(&art, &["hi".to_string()]);
        // One text line, centered on a 2-row art → on row 0, at column 2 + GAP.
        assert_eq!(out, "\rab\x1b[6Ghi\x1b[K\n\rcd\x1b[3G\x1b[K\n");
    }

    #[test]
    fn ansi256_maps_extremes() {
        assert_eq!(to_ansi256(0, 0, 0), 16);
        assert_eq!(to_ansi256(255, 255, 255), 231);
        assert_eq!(to_ansi256(255, 0, 0), 196);
    }
}
