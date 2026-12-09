//! Vector illustrations of the built-in waifus, composed as SVG and rasterized with `resvg`.
//!
//! Every character is drawn on the same 256×256 canvas from the same skeleton, so the moods can
//! be shared: back hair → neck → outfit → face (+ the shadow her bangs cast on it) → the mood's
//! eyes and mouth → front hair → over-hair details (brows, tears) → the mood's prop. A character
//! only supplies what makes her *her*: hair, outfit, accessories, eye colors and pupil shape.
//!
//! Fragments reference two gradients each character defines in her `defs`: `#hair` (bangs and
//! locks) and `#iris`.

use super::Mood;

pub struct Illust {
    /// Gradient definitions: must define `#hair` and `#iris`.
    pub defs: &'static str,
    /// Drawn behind everything: back hair, tails, ears.
    pub back: &'static str,
    /// Shoulders and outfit (drawn over the shared neck).
    pub outfit: &'static str,
    /// Path data for the shadow her bangs cast on her forehead (clipped to the face).
    pub shadow: &'static str,
    /// Bangs, side locks, shine and hair accessories.
    pub front: &'static str,
    /// Cat-like slit pupils instead of round ones.
    pub slit_pupils: bool,
}

const FACE: &str = "M80,100 C78,150 98,182 128,192 C158,182 178,150 176,100 C176,60 80,60 80,100 Z";

const COMMON_DEFS: &str = r##"
<linearGradient id="skin" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#FFEDE3"/><stop offset="1" stop-color="#FFE0D2"/>
</linearGradient>"##;

const NECK: &str = r##"
<path d="M112,174 L112,210 L144,210 L144,174 Z" fill="#FFE0D2"/>
<path d="M112,178 Q128,198 144,178 L144,190 Q128,206 112,190 Z" fill="#F4BFAA"/>"##;

const INK: &str = "#3A1E2A";

/// Number of animation frames for a mood (`status --watch` cycles through them).
pub fn frame_count(mood: Mood) -> usize {
    match mood {
        Mood::Waiting => 3,
        _ => 2,
    }
}

/// The full SVG document for `il` acting out `mood` (animation frame `frame`, wrapping).
pub fn svg(il: &Illust, mood: Mood, frame: usize) -> String {
    let frame = frame % frame_count(mood);
    let (eyes, mouth, blush) = match (mood, frame) {
        (Mood::Sending, _) => (Eyes::Happy, MOUTH_OPEN, Blush::Strong),
        (Mood::Receiving, _) => (Eyes::Sparkle, MOUTH_O, Blush::Strong),
        (Mood::Waiting, 2) => (Eyes::Closed, MOUTH_SMILE, Blush::Soft),
        (Mood::Waiting, _) => (Eyes::Open, MOUTH_SMILE, Blush::Soft),
        (Mood::Disconnected, _) => (Eyes::Teary, MOUTH_WOBBLE, Blush::None),
    };
    let mut s = String::with_capacity(16 * 1024);
    s.push_str(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256"><defs>"#);
    s.push_str(COMMON_DEFS);
    s.push_str(&format!(
        r#"<clipPath id="faceclip"><path d="{FACE}"/></clipPath>"#
    ));
    s.push_str(il.defs);
    s.push_str("</defs>");
    s.push_str(il.back);
    s.push_str(NECK);
    s.push_str(il.outfit);
    s.push_str(&format!(
        r##"<path d="{FACE}" fill="url(#skin)" stroke="#D9A08C" stroke-width="2"/>
<g clip-path="url(#faceclip)"><path d="{}" fill="#F7C6B3"/></g>"##,
        il.shadow
    ));
    s.push_str(&blush.svg());
    s.push_str(r##"<path d="M127,161 l1.5,1.5" stroke="#D99080" stroke-width="2" stroke-linecap="round"/>"##);
    s.push_str(&both_eyes(&eyes.svg(il.slit_pupils)));
    s.push_str(mouth);
    s.push_str(il.front);
    if mood == Mood::Disconnected {
        s.push_str(&both_eyes(SAD_BROW));
        s.push_str(&tears(frame));
    }
    s.push_str(&prop(mood, frame));
    s.push_str("</svg>");
    s
}

/// A left-eye drawing plus its mirror image as the right eye (mirrored about x = 128).
fn both_eyes(left: &str) -> String {
    format!(r#"<g>{left}</g><g transform="translate(256,0) scale(-1,1)">{left}</g>"#)
}

// ── faces ───────────────────────────────────────────────────────────────────────────────────────

enum Eyes {
    Open,
    Sparkle,
    Happy,
    Closed,
    Teary,
}

impl Eyes {
    /// The left eye (centered near x=104, y=144); the right one is its mirror image.
    fn svg(&self, slit: bool) -> String {
        let pupil = if slit {
            r##"<ellipse cx="105" cy="149" rx="2" ry="8.5" fill="#2A1020" opacity="0.85"/>"##
        } else {
            r##"<ellipse cx="105" cy="150" rx="5" ry="6.5" fill="#2A1020" opacity="0.8"/>"##
        };
        let lash = format!(
            r##"<path d="M91,141 C96,132 112,129 119,136 L117,138.5 C110,133.5 99,134.5 93.5,142.5 Z" fill="{INK}"/>
<path d="M92.5,140.5 L86.5,137 L92,137.5" fill="{INK}" stroke="{INK}" stroke-width="1.5" stroke-linejoin="round"/>"##
        );
        let base = format!(
            r##"<ellipse cx="104" cy="146" rx="12" ry="14.5" fill="#FFFFFF"/>
<ellipse cx="105" cy="147.5" rx="10.5" ry="13.5" fill="url(#iris)" stroke="#000" stroke-opacity="0.35" stroke-width="1.5"/>
{pupil}"##
        );
        let lower = r##"<path d="M96,159 Q105,162 114,158" fill="none" stroke="#B07A6E" stroke-width="1.6" stroke-linecap="round"/>"##;
        match self {
            Eyes::Open => format!(
                r##"{base}
<circle cx="101" cy="140" r="3.6" fill="#FFFFFF"/>
<circle cx="110" cy="155" r="1.8" fill="#FFFFFF"/>
<circle cx="109.5" cy="143" r="1.1" fill="#FFFFFF"/>
{lash}{lower}"##
            ),
            Eyes::Sparkle => format!(
                r##"{base}
<path d="M101,135 Q102,141 108,142 Q102,143 101,149 Q100,143 94,142 Q100,141 101,135 Z" fill="#FFFFFF"/>
<circle cx="110" cy="155" r="2.2" fill="#FFFFFF"/>
<circle cx="110" cy="146" r="1.3" fill="#FFFFFF"/>
{lash}{lower}"##
            ),
            Eyes::Teary => format!(
                r##"{base}
<circle cx="101" cy="141" r="4" fill="#FFFFFF"/>
<circle cx="109" cy="144" r="1.6" fill="#FFFFFF"/>
<circle cx="99.5" cy="154" r="2" fill="#FFFFFF"/>
<circle cx="111" cy="153" r="1.3" fill="#FFFFFF"/>
<path d="M94,156 Q105,163 116,155" fill="none" stroke="#A8E0FF" stroke-width="3" stroke-linecap="round" opacity="0.9"/>
{lash}"##
            ),
            Eyes::Happy => format!(
                r##"<path d="M93,151 Q104,137 115,151" fill="none" stroke="{INK}" stroke-width="3.4" stroke-linecap="round"/>
<path d="M94,149 L88.5,147.5" stroke="{INK}" stroke-width="2.2" stroke-linecap="round"/>"##
            ),
            Eyes::Closed => format!(
                r##"<path d="M93,147 Q104,156 115,147" fill="none" stroke="{INK}" stroke-width="3.2" stroke-linecap="round"/>
<path d="M94.5,149 L89,151.5" stroke="{INK}" stroke-width="2" stroke-linecap="round"/>
<path d="M99,152 L96,156" stroke="{INK}" stroke-width="1.6" stroke-linecap="round"/>"##
            ),
        }
    }
}

/// Worried brows, drawn over the bangs (an anime convention).
const SAD_BROW: &str = r##"<path d="M95,118 Q104,117 112,112" fill="none" stroke="#3A1E2A" stroke-width="2" stroke-linecap="round" opacity="0.9"/>"##;

enum Blush {
    None,
    Soft,
    Strong,
}

impl Blush {
    fn svg(&self) -> String {
        let (opacity, rx) = match self {
            Blush::None => return String::new(),
            Blush::Soft => (0.4, 11),
            Blush::Strong => (0.6, 13),
        };
        format!(
            r##"<ellipse cx="90" cy="166" rx="{rx}" ry="5.5" fill="#FF8FA8" opacity="{opacity}"/>
<ellipse cx="166" cy="166" rx="{rx}" ry="5.5" fill="#FF8FA8" opacity="{opacity}"/>
<g stroke="#FF6F90" stroke-width="1.4" stroke-linecap="round" opacity="0.8">
<path d="M84,168 l4,-5"/><path d="M89,168 l4,-5"/><path d="M94,168 l4,-5"/>
<path d="M160,168 l4,-5"/><path d="M165,168 l4,-5"/><path d="M170,168 l4,-5"/></g>"##
        )
    }
}

const MOUTH_SMILE: &str = r##"<path d="M120,173 Q128,179 136,173" fill="none" stroke="#7A3040" stroke-width="2.2" stroke-linecap="round"/>"##;
const MOUTH_OPEN: &str = r##"<path d="M117,170 Q128,172 139,170 Q137,186 128,187 Q119,186 117,170 Z" fill="#B83A52" stroke="#7A3040" stroke-width="1.8" stroke-linejoin="round"/>
<path d="M121,182 Q128,176 135,182 Q131,187 128,187 Q125,187 121,182 Z" fill="#F28C9A"/>"##;
const MOUTH_O: &str = r##"<ellipse cx="128" cy="177" rx="5" ry="6.5" fill="#B83A52" stroke="#7A3040" stroke-width="1.8"/>"##;
const MOUTH_WOBBLE: &str = r##"<path d="M119,179 Q123,173 128,176 Q133,173 137,179" fill="none" stroke="#7A3040" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"##;

/// Tear streams running down her cheeks; they grow on the second frame.
fn tears(frame: usize) -> String {
    let len = if frame == 0 { 10 } else { 18 };
    format!(
        r##"<g fill="#A8E0FF" stroke="#6CC0F0" stroke-width="1">
<path d="M95,160 q-4,{len} 0,{len} q4,0 0,-{len} Z"/>
<path d="M161,160 q-4,{len} 0,{len} q4,0 0,-{len} Z"/></g>"##
    )
}

// ── props ───────────────────────────────────────────────────────────────────────────────────────

fn prop(mood: Mood, frame: usize) -> String {
    match (mood, frame) {
        (Mood::Sending, 0) => format!(
            "{}{}{}",
            speed_lines(208, 156),
            envelope(218, 146, -14.0),
            sparkle(236, 118, 6.0, "#FFE066")
        ),
        (Mood::Sending, _) => format!(
            "{}{}{}{}",
            speed_lines(206, 76),
            envelope(216, 64, -28.0),
            sparkle(188, 100, 6.0, "#FFE066"),
            sparkle(240, 104, 4.0, "#FFFFFF")
        ),
        (Mood::Receiving, 0) => format!(
            "{}{}",
            envelope(42, 34, 14.0),
            sparkle(70, 16, 6.0, "#FFE066")
        ),
        (Mood::Receiving, _) => format!(
            "{}{}{}",
            envelope(42, 70, 6.0),
            sparkle(18, 40, 6.0, "#FFE066"),
            sparkle(70, 44, 4.0, "#FFFFFF")
        ),
        (Mood::Waiting, 1) => format!("{}{}", note(226, 44, 1.0), note(200, 74, 0.7)),
        (Mood::Waiting, _) => note(220, 62, 1.0),
        (Mood::Disconnected, _) => cloud(212, 40, frame),
    }
}

fn envelope(x: i32, y: i32, rot: f32) -> String {
    format!(
        r##"<g transform="translate({x},{y}) rotate({rot})">
<rect x="-19" y="-13" width="38" height="26" rx="3" fill="#FFFDF6" stroke="#B0907A" stroke-width="2"/>
<path d="M-19,-11 L0,4 L19,-11" fill="none" stroke="#B0907A" stroke-width="2" stroke-linejoin="round"/>
<path d="M0,10 C-8,4 -8,-2 -4,-2 C-2,-2 0,0 0,2 C0,0 2,-2 4,-2 C8,-2 8,4 0,10 Z" fill="#FF5C7A"/></g>"##
    )
}

fn speed_lines(x: i32, y: i32) -> String {
    format!(
        r##"<g stroke="#FFFFFF" stroke-width="2.5" stroke-linecap="round" opacity="0.75">
<path d="M{} {} l-18,10"/><path d="M{} {} l-24,12"/><path d="M{} {} l-16,8"/></g>"##,
        x - 20,
        y + 4,
        x - 14,
        y + 14,
        x - 4,
        y + 20
    )
}

fn sparkle(x: i32, y: i32, r: f32, color: &str) -> String {
    format!(
        r##"<path transform="translate({x},{y})" d="M0,-{r} Q0,0 {r},0 Q0,0 0,{r} Q0,0 -{r},0 Q0,0 0,-{r} Z" fill="{color}"/>"##
    )
}

fn note(x: i32, y: i32, scale: f32) -> String {
    format!(
        r##"<g transform="translate({x},{y}) scale({scale})" fill="#FFD25A" stroke="#C98A10" stroke-width="1.5">
<ellipse cx="0" cy="0" rx="7" ry="5" transform="rotate(-20)"/>
<path d="M6,-2 L6,-30 C14,-26 20,-20 16,-12" fill="none" stroke="#FFD25A" stroke-width="3" stroke-linecap="round"/></g>"##
    )
}

fn cloud(x: i32, y: i32, frame: usize) -> String {
    let d = if frame == 0 { 0 } else { 12 };
    format!(
        r##"<g transform="translate({x},{y})">
<g fill="#9AA3B5" stroke="#6E7790" stroke-width="2">
<circle cx="-14" cy="4" r="11"/><circle cx="14" cy="4" r="11"/><circle cx="0" cy="-6" r="15"/></g>
<rect x="-24" y="0" width="48" height="14" rx="7" fill="#9AA3B5"/>
<g fill="#7CC6FF">
<path d="M-12,{a} q-3,6 0,8 q3,-2 0,-8 Z"/><path d="M4,{b} q-3,6 0,8 q3,-2 0,-8 Z"/><path d="M18,{c} q-3,6 0,8 q3,-2 0,-8 Z"/></g></g>"##,
        a = 22 + d,
        b = 30 - d / 2,
        c = 24 + d
    )
}

// ── the cast ────────────────────────────────────────────────────────────────────────────────────

pub const HIKARI: Illust = Illust {
    slit_pupils: false,
    defs: r##"
<linearGradient id="hair" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#FFB0CF"/><stop offset="1" stop-color="#F27FB0"/></linearGradient>
<linearGradient id="iris" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#6E3212"/><stop offset="0.5" stop-color="#E0892E"/><stop offset="1" stop-color="#FFD98A"/></linearGradient>"##,
    back: r##"
<g fill="url(#hair)" stroke="#B9467C" stroke-width="2" stroke-linejoin="round">
  <path d="M72,72 C34,74 12,118 16,168 C19,204 34,232 54,248 C46,222 42,196 48,168 C54,140 66,116 84,100 Z"/>
  <path d="M184,72 C222,74 244,118 240,168 C237,204 222,232 202,248 C210,222 214,196 208,168 C202,140 190,116 172,100 Z"/>
</g>
<g fill="none" stroke="#DE6296" stroke-width="2" stroke-linecap="round" opacity="0.8">
  <path d="M46,100 C30,132 30,176 42,214"/><path d="M60,96 C46,128 44,170 50,206"/>
  <path d="M210,100 C226,132 226,176 214,214"/><path d="M196,96 C210,128 212,170 206,206"/>
</g>
<path d="M66,122 C58,66 90,30 128,30 C166,30 198,66 190,122 L186,168 C160,176 96,176 70,168 Z" fill="#E56A9E" stroke="#B9467C" stroke-width="2"/>"##,
    outfit: r##"
<path d="M30,256 C34,226 62,210 104,204 L152,204 C194,210 222,226 226,256 Z" fill="#FFFAFC" stroke="#C9A7B8" stroke-width="2"/>
<g fill="#FF7FAA" stroke="#C9507E" stroke-width="2" stroke-linejoin="round">
  <path d="M104,203 C96,216 84,224 64,228 C80,240 104,244 128,230 Z"/>
  <path d="M152,203 C160,216 172,224 192,228 C176,240 152,244 128,230 Z"/>
</g>
<g fill="none" stroke="#FFFFFF" stroke-width="2">
  <path d="M76,229 C92,236 108,236 122,230"/><path d="M180,229 C164,236 148,236 134,230"/>
</g>
<g fill="#E8304E" stroke="#A01E38" stroke-width="1.8" stroke-linejoin="round">
  <path d="M126,232 L118,256 L126,250 L130,256 Z"/>
  <path d="M128,230 C116,218 104,222 106,232 C108,242 118,240 128,230 Z"/>
  <path d="M128,230 C140,218 152,222 150,232 C148,242 138,240 128,230 Z"/>
  <circle cx="128" cy="230" r="5"/>
</g>"##,
    shadow: "M70,128 C76,120 82,114 90,110 L94,128 C100,118 106,112 112,108 L116,126 C122,114 126,108 130,102 C134,110 140,118 146,124 L150,104 C156,110 162,116 166,124 L170,106 C176,112 180,120 184,130 L184,60 L70,60 Z",
    front: r##"
<g fill="url(#hair)" stroke="#B9467C" stroke-width="2" stroke-linejoin="round">
  <path d="M72,126 C66,70 96,36 128,36 C160,36 190,70 184,126 C180,116 176,108 170,102 L166,122 C160,110 154,102 146,96 L144,118 C138,106 132,98 128,90 C124,100 118,108 112,114 L108,98 C102,104 96,112 92,122 L88,102 C82,108 76,116 72,126 Z"/>
  <path d="M78,98 C70,126 70,158 80,186 C84,170 88,150 90,116 Z"/>
  <path d="M178,98 C186,126 186,158 176,186 C172,170 168,150 166,116 Z"/>
</g>
<g fill="none" stroke="#DE6296" stroke-width="1.6" stroke-linecap="round">
  <path d="M120,44 C112,62 108,82 106,100"/><path d="M138,44 C146,62 150,80 152,96"/>
  <path d="M100,52 C90,70 86,90 86,108"/><path d="M158,52 C168,70 172,90 172,108"/>
</g>
<g fill="none" stroke="#FFE4EF" stroke-width="5" stroke-linecap="round">
  <path d="M92,66 C100,58 106,55 112,54"/><path d="M122,52 L130,52"/><path d="M142,54 C150,56 156,60 162,66"/>
</g>
<g fill="#E8304E" stroke="#A01E38" stroke-width="1.8" stroke-linejoin="round">
  <path d="M72,74 C56,58 46,64 50,78 C54,90 64,86 72,74 Z"/>
  <path d="M72,74 C84,58 96,62 92,76 C88,88 78,86 72,74 Z"/>
  <circle cx="72" cy="74" r="5.5"/>
  <path d="M184,74 C168,58 158,64 162,78 C166,90 176,86 184,74 Z"/>
  <path d="M184,74 C196,58 208,62 204,76 C200,88 190,86 184,74 Z"/>
  <circle cx="184" cy="74" r="5.5"/>
</g>"##,
};

pub const YUKI: Illust = Illust {
    slit_pupils: false,
    defs: r##"
<linearGradient id="hair" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#F6F8FF"/><stop offset="1" stop-color="#C9D1E8"/></linearGradient>
<linearGradient id="iris" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#1A3A78"/><stop offset="0.5" stop-color="#4C9BE0"/><stop offset="1" stop-color="#C2EEFF"/></linearGradient>"##,
    back: r##"
<path d="M62,120 C54,62 90,30 128,30 C166,30 202,62 194,120 L210,256 L46,256 Z" fill="#B4BDD8" stroke="#7D87A8" stroke-width="2" stroke-linejoin="round"/>
<g fill="none" stroke="#98A2C2" stroke-width="2" stroke-linecap="round">
  <path d="M66,140 L58,240"/><path d="M190,140 L198,240"/><path d="M74,170 L70,240"/><path d="M182,170 L186,240"/>
</g>"##,
    outfit: r##"
<path d="M30,256 C34,226 62,210 104,204 L152,204 C194,210 222,226 226,256 Z" fill="#2B3A6B" stroke="#18224A" stroke-width="2"/>
<path d="M108,205 L128,242 L148,205 Z" fill="#F2F4FA"/>
<g fill="none" stroke="#FFFFFF" stroke-width="2.2" stroke-linecap="round">
  <path d="M100,206 L124,250"/><path d="M94,210 L118,254"/>
  <path d="M156,206 L132,250"/><path d="M162,210 L138,254"/>
</g>
<g fill="#D8344A" stroke="#961E30" stroke-width="1.8" stroke-linejoin="round">
  <path d="M128,238 L112,256 L122,256 Z"/><path d="M128,238 L144,256 L134,256 Z"/>
  <path d="M128,236 C118,228 108,230 110,238 C112,246 120,244 128,236 Z"/>
  <path d="M128,236 C138,228 148,230 146,238 C144,246 136,244 128,236 Z"/>
  <circle cx="128" cy="237" r="4.5"/>
</g>"##,
    shadow: "M70,130 L80,128 L88,122 L96,130 L104,124 L112,131 L120,124 L128,131 L136,124 L144,131 L152,124 L160,130 L168,122 L176,128 L186,130 L186,60 L70,60 Z",
    front: r##"
<g fill="url(#hair)" stroke="#7D87A8" stroke-width="2" stroke-linejoin="round">
  <path d="M72,124 C66,70 96,36 128,36 C160,36 190,70 184,124 L176,122 L168,114 L160,123 L152,116 L144,124 L136,116 L128,124 L120,116 L112,124 L104,116 L96,123 L88,114 L80,122 Z"/>
  <path d="M76,100 C68,140 66,190 70,238 L92,238 C88,196 86,150 92,114 Z"/>
  <path d="M180,100 C188,140 190,190 186,238 L164,238 C168,196 170,150 164,114 Z"/>
</g>
<g fill="none" stroke="#A9B2CE" stroke-width="1.6" stroke-linecap="round">
  <path d="M112,44 C104,66 102,90 104,114"/><path d="M144,44 C152,66 154,90 152,114"/>
  <path d="M128,40 L128,114"/><path d="M80,140 L80,230"/><path d="M176,140 L176,230"/>
</g>
<g fill="none" stroke="#FFFFFF" stroke-width="5" stroke-linecap="round">
  <path d="M90,68 C98,60 106,56 114,55"/><path d="M124,53 L132,53"/><path d="M142,55 C150,57 158,62 166,70"/>
</g>
<g fill="#E04456" stroke="#9A2232" stroke-width="1.2">
  <rect x="158" y="86" width="22" height="5" rx="2.5" transform="rotate(-28 169 88)"/>
  <rect x="160" y="96" width="22" height="5" rx="2.5" transform="rotate(-28 171 98)"/>
</g>"##,
};

pub const MOCHI: Illust = Illust {
    slit_pupils: false,
    defs: r##"
<linearGradient id="hair" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#B9845A"/><stop offset="1" stop-color="#8E5C38"/></linearGradient>
<linearGradient id="iris" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#1E5A2E"/><stop offset="0.5" stop-color="#4CB56A"/><stop offset="1" stop-color="#CBF5AA"/></linearGradient>"##,
    back: r##"
<path d="M64,124 C58,62 94,32 128,32 C162,32 198,62 192,124 C194,152 190,172 180,184 C150,192 106,192 76,184 C66,172 62,152 64,124 Z" fill="#76492A" stroke="#4E2E1A" stroke-width="2"/>"##,
    outfit: r##"
<path d="M30,256 C34,226 62,210 104,204 L152,204 C194,210 222,226 226,256 Z" fill="#F2C14E" stroke="#B98A22" stroke-width="2"/>
<path d="M84,208 C96,196 160,196 172,208 C160,220 96,220 84,208 Z" fill="#D9A637" stroke="#B98A22" stroke-width="2"/>
<path d="M108,206 C114,214 142,214 148,206 L144,202 L112,202 Z" fill="#FFE0D2"/>
<g fill="none" stroke="#FFF6E0" stroke-width="3" stroke-linecap="round">
  <path d="M114,214 C112,226 110,236 112,246"/><path d="M142,214 C144,226 146,236 144,246"/>
</g>
<g fill="#FFF6E0" stroke="#B98A22" stroke-width="1.2">
  <rect x="108" y="244" width="8" height="10" rx="2"/><rect x="140" y="244" width="8" height="10" rx="2"/>
</g>"##,
    shadow: "M70,128 C80,116 92,114 100,118 C110,124 120,122 128,114 C138,124 152,124 160,112 C170,116 180,122 186,130 L186,60 L70,60 Z",
    front: r##"
<g fill="url(#hair)" stroke="#4E2E1A" stroke-width="2" stroke-linejoin="round">
  <path d="M128,38 C120,16 136,4 152,10 C140,14 134,22 136,38 Z"/>
  <path d="M70,126 C64,64 96,38 128,38 C160,38 192,64 186,126 C182,114 176,106 166,100 C162,112 152,118 140,110 C132,118 118,118 110,106 C100,114 90,112 86,102 C78,108 74,118 70,126 Z"/>
  <path d="M70,110 C62,144 66,172 84,188 L98,184 C86,166 82,140 88,114 Z"/>
  <path d="M186,110 C194,144 190,172 172,188 L158,184 C170,166 174,140 168,114 Z"/>
</g>
<g fill="none" stroke="#6E4428" stroke-width="1.6" stroke-linecap="round">
  <path d="M116,46 C108,64 106,84 110,104"/><path d="M144,46 C152,62 158,80 162,98"/>
  <path d="M76,130 C74,150 78,168 88,180"/><path d="M180,130 C182,150 178,168 168,180"/>
</g>
<g fill="none" stroke="#E6BC92" stroke-width="5" stroke-linecap="round">
  <path d="M90,68 C98,60 106,56 114,55"/><path d="M142,55 C150,57 158,62 166,70"/>
</g>
<path transform="translate(168,92) rotate(12)" d="M0,-10 L3,-3 L10,-3 L4,2 L6,10 L0,5 L-6,10 L-4,2 L-10,-3 L-3,-3 Z" fill="#7CCBFF" stroke="#3E8FC8" stroke-width="1.5" stroke-linejoin="round"/>"##,
};

pub const KURO: Illust = Illust {
    slit_pupils: true,
    defs: r##"
<linearGradient id="hair" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#555070"/><stop offset="1" stop-color="#34304A"/></linearGradient>
<linearGradient id="iris" x1="0" y1="0" x2="0" y2="1">
  <stop offset="0" stop-color="#8A4A00"/><stop offset="0.5" stop-color="#F0A81E"/><stop offset="1" stop-color="#FFE58A"/></linearGradient>"##,
    back: r##"
<path d="M62,120 C56,62 92,32 128,32 C164,32 200,62 194,120 L200,214 L56,214 Z" fill="#2A2638" stroke="#141018" stroke-width="2" stroke-linejoin="round"/>
<g stroke="#141018" stroke-width="2" stroke-linejoin="round">
  <path d="M80,90 L74,20 L124,56 Z" fill="url(#hair)"/>
  <path d="M176,90 L182,20 L132,56 Z" fill="url(#hair)"/>
</g>
<g fill="#FFB3C9">
  <path d="M86,74 L84,36 L112,58 Z"/><path d="M170,74 L172,36 L144,58 Z"/>
</g>"##,
    outfit: r##"
<path d="M30,256 C34,226 62,210 104,204 L152,204 C194,210 222,226 226,256 Z" fill="#7E58BE" stroke="#4E3380" stroke-width="2"/>
<path d="M84,208 C96,196 160,196 172,208 C160,220 96,220 84,208 Z" fill="#664399" stroke="#4E3380" stroke-width="2"/>
<path d="M108,206 C114,214 142,214 148,206 L144,202 L112,202 Z" fill="#FFE0D2"/>
<rect x="111" y="190" width="34" height="8" rx="3" fill="#1E1A28"/>
<circle cx="128" cy="203" r="7" fill="#FFC93A" stroke="#B07D10" stroke-width="1.8"/>
<path d="M122,203 L134,203 M128,205 L128,209" stroke="#B07D10" stroke-width="1.6" stroke-linecap="round"/>"##,
    shadow: "M70,132 L80,112 L86,130 L96,108 L104,126 L114,104 L120,130 L128,102 L136,130 L142,104 L152,126 L160,108 L170,130 L176,112 L186,132 L186,60 L70,60 Z",
    front: r##"
<g fill="url(#hair)" stroke="#141018" stroke-width="2" stroke-linejoin="round">
  <path d="M70,126 C64,66 96,36 128,36 C160,36 192,66 186,126 L178,108 L172,126 L162,104 L154,122 L144,100 L136,126 L128,98 L120,126 L112,100 L102,122 L94,104 L84,126 L78,108 Z"/>
  <path d="M74,104 C66,136 66,170 74,198 L88,190 C84,160 84,134 90,112 Z"/>
  <path d="M182,104 C190,136 190,170 182,198 L168,190 C172,160 172,134 166,112 Z"/>
</g>
<g fill="none" stroke="#6A6490" stroke-width="1.6" stroke-linecap="round">
  <path d="M116,44 C108,62 106,80 108,98"/><path d="M142,44 C150,62 154,80 152,98"/>
</g>
<g fill="none" stroke="#9C94C4" stroke-width="5" stroke-linecap="round">
  <path d="M90,68 C98,60 106,56 114,55"/><path d="M142,55 C150,57 158,62 166,70"/>
</g>"##,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "writes PNG previews; run with WAIFU_PREVIEW_DIR=<dir> -- --ignored"]
    fn dump_previews() {
        let dir = std::env::var("WAIFU_PREVIEW_DIR").expect("set WAIFU_PREVIEW_DIR");
        for (name, il) in [
            ("hikari", &HIKARI),
            ("yuki", &YUKI),
            ("mochi", &MOCHI),
            ("kuro", &KURO),
        ] {
            for mood in Mood::ALL {
                for f in 0..frame_count(mood) {
                    let png = super::super::gfx::png(&svg(il, mood, f), 384).unwrap();
                    let path = format!("{dir}/{name}-{}-{f}.png", mood.label());
                    std::fs::write(path, png).unwrap();
                }
            }
        }
        // Contact sheets: one row per waifu, one column per mood, per frame index.
        for f in 0..3 {
            let mut sheet = String::from(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><rect width="1024" height="1024" fill="#24242C"/>"##,
            );
            for (row, il) in [&HIKARI, &YUKI, &MOCHI, &KURO].iter().enumerate() {
                for (col, mood) in Mood::ALL.iter().enumerate() {
                    let n = row * 4 + col;
                    let mut cell = svg(il, *mood, f);
                    for id in ["hair", "iris", "skin", "faceclip"] {
                        cell = cell
                            .replace(&format!("id=\"{id}\""), &format!("id=\"{id}{n}\""))
                            .replace(&format!("url(#{id})"), &format!("url(#{id}{n})"));
                    }
                    let cell = cell.replacen(
                        "<svg ",
                        &format!(
                            r#"<svg x="{}" y="{}" width="256" height="256" "#,
                            col * 256,
                            row * 256
                        ),
                        1,
                    );
                    sheet.push_str(&cell);
                }
            }
            sheet.push_str("</svg>");
            let png = super::super::gfx::png(&sheet, 1024).unwrap();
            std::fs::write(format!("{dir}/sheet-{f}.png"), png).unwrap();
        }
    }
}
