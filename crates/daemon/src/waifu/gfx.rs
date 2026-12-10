//! Real images in the terminal: rasterizing SVG with `resvg`, and the two inline-image protocols
//! modern terminals speak — kitty's graphics protocol (kitty, Ghostty) and iTerm2's (iTerm2,
//! WezTerm). Every escape here draws at the cursor *without moving it*, so callers lay text out
//! around images with explicit cursor positioning.

use anyhow::{anyhow, Result};
use resvg::{tiny_skia, usvg};

/// Rasterize an SVG document into a `px`×`px` RGBA pixmap (the SVG's viewBox is square).
pub fn rasterize(svg: &str, px: u32) -> Result<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &Default::default())?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px).ok_or_else(|| anyhow!("bad image size"))?;
    let scale = px as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}

/// Rasterize an SVG document straight to PNG bytes.
pub fn png(svg: &str, px: u32) -> Result<Vec<u8>> {
    Ok(rasterize(svg, px)?.encode_png()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// kitty graphics protocol: kitty, Ghostty.
    Kitty,
    /// iTerm2 inline images: iTerm2, WezTerm.
    Iterm,
}

/// Which inline-image protocol stdout's terminal speaks, if any. `CODROP_IMAGES=off` disables
/// images; `CODROP_IMAGES=kitty|iterm` forces one (e.g. for a terminal we don't recognize).
pub fn detect() -> Option<Protocol> {
    detect_from(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
}

/// True when inline images must not be sent at all: `CODROP_IMAGES=off`, or a terminal
/// multiplexer (unless `CODROP_IMAGES` forces a protocol).
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn blocked() -> bool {
    blocked_from(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
}

fn blocked_from(env: impl Fn(&str) -> Option<String>) -> bool {
    match env("CODROP_IMAGES").as_deref() {
        Some("off" | "0" | "no" | "false") => return true,
        Some("kitty" | "iterm" | "iterm2") => return false,
        _ => {}
    }
    // Multiplexers swallow (or mangle) image escapes unless specially configured — play safe.
    let term = env("TERM").unwrap_or_default();
    env("TMUX").is_some() || term.starts_with("screen") || term.starts_with("tmux")
}

fn detect_from(env: impl Fn(&str) -> Option<String>) -> Option<Protocol> {
    match env("CODROP_IMAGES").as_deref() {
        Some("kitty") => return Some(Protocol::Kitty),
        Some("iterm" | "iterm2") => return Some(Protocol::Iterm),
        _ => {}
    }
    if blocked_from(&env) {
        return None;
    }
    let term = env("TERM").unwrap_or_default();
    let program = env("TERM_PROGRAM").unwrap_or_default();
    if program == "ghostty"
        || term == "xterm-ghostty"
        || term == "xterm-kitty"
        || env("KITTY_WINDOW_ID").is_some()
    {
        Some(Protocol::Kitty)
    } else if program == "iTerm.app" || program == "WezTerm" {
        Some(Protocol::Iterm)
    } else {
        None
    }
}

/// Pixel size (width, height) of one terminal cell. Assumes a 1:2 cell when the terminal
/// doesn't report pixel sizes.
pub fn cell_size() -> (f32, f32) {
    #[cfg(unix)]
    {
        // SAFETY: TIOCGWINSZ only writes into the winsize struct we pass.
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0
            && ws.ws_col > 0
            && ws.ws_row > 0
            && ws.ws_xpixel > 0
            && ws.ws_ypixel > 0
        {
            return (
                ws.ws_xpixel as f32 / ws.ws_col as f32,
                ws.ws_ypixel as f32 / ws.ws_row as f32,
            );
        }
    }
    (10.0, 20.0)
}

/// Upload a PNG to the terminal under image `id` without displaying it (kitty). Chunked: the
/// protocol caps each escape's payload at 4096 base64 bytes. `q=2` suppresses the terminal's
/// replies — otherwise they'd land on our stdin and leak into the shell prompt.
pub fn kitty_transmit(id: u32, png: &[u8]) -> String {
    let data = base64(png);
    let chunks: Vec<&str> = data
        .as_bytes()
        .chunks(4096)
        .map(|c| std::str::from_utf8(c).expect("base64 is ascii"))
        .collect();
    let mut out = String::with_capacity(data.len() + chunks.len() * 32);
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        if i == 0 {
            out.push_str(&format!(
                "\x1b_Ga=t,f=100,i={id},q=2,m={more};{chunk}\x1b\\"
            ));
        } else {
            out.push_str(&format!("\x1b_Gm={more};{chunk}\x1b\\"));
        }
    }
    out
}

/// Show uploaded image `id` at the cursor, scaled to `cols`×`rows` cells; the cursor stays put.
pub fn kitty_place(id: u32, cols: usize, rows: usize) -> String {
    format!("\x1b_Ga=p,i={id},c={cols},r={rows},C=1,q=2\x1b\\")
}

/// Remove image `id`'s placements from the screen (its data stays uploaded).
pub fn kitty_hide(id: u32) -> String {
    format!("\x1b_Ga=d,d=i,i={id},q=2\x1b\\")
}

/// Free image `id` entirely (placements and data).
pub fn kitty_free(id: u32) -> String {
    format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\")
}

/// Show a PNG at the cursor scaled to `cols`×`rows` cells (iTerm2 protocol), restoring the cursor
/// afterwards so it doesn't move.
pub fn iterm_inline(png: &[u8], cols: usize, rows: usize) -> String {
    format!(
        "\x1b7\x1b]1337;File=inline=1;size={};width={cols};height={rows};preserveAspectRatio=0:{}\x07\x1b8",
        png.len(),
        base64(png)
    )
}

/// Standard base64 (with padding).
pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        let cases = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (input, want) in cases {
            assert_eq!(base64(input.as_bytes()), want);
        }
    }

    #[test]
    fn kitty_transmit_chunks_at_4096() {
        // 3 bytes → 4 base64 chars, so 6000 bytes → 8000 chars → chunks of 4096 + 3904.
        let out = kitty_transmit(7, &[0u8; 6000]);
        let escapes: Vec<&str> = out.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        assert_eq!(escapes.len(), 2);
        assert!(escapes[0].starts_with("\x1b_Ga=t,f=100,i=7,q=2,m=1;"));
        assert!(escapes[1].starts_with("\x1b_Gm=0;"));
        let payload = |e: &str| e.split_once(';').unwrap().1.len();
        assert_eq!(payload(escapes[0]), 4096);
        assert_eq!(payload(escapes[1]), 8000 - 4096);
    }

    #[test]
    fn kitty_transmit_single_chunk_is_final() {
        let out = kitty_transmit(1, b"tiny");
        assert!(out.starts_with("\x1b_Ga=t,f=100,i=1,q=2,m=0;"));
        assert_eq!(out.matches("\x1b_G").count(), 1);
    }

    #[test]
    fn protocol_detection() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            detect_from(env(&[("TERM_PROGRAM", "ghostty")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            detect_from(env(&[("TERM", "xterm-kitty")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            detect_from(env(&[("TERM_PROGRAM", "iTerm.app")])),
            Some(Protocol::Iterm)
        );
        assert_eq!(
            detect_from(env(&[("TERM_PROGRAM", "Apple_Terminal")])),
            None
        );
        assert_eq!(
            detect_from(env(&[("TERM_PROGRAM", "ghostty"), ("TMUX", "/tmp/x")])),
            None
        );
        assert_eq!(
            detect_from(env(&[
                ("TERM_PROGRAM", "ghostty"),
                ("CODROP_IMAGES", "off")
            ])),
            None
        );
        assert_eq!(
            detect_from(env(&[("CODROP_IMAGES", "iterm")])),
            Some(Protocol::Iterm)
        );
    }

    #[test]
    fn images_blocked_by_override_or_multiplexer() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(!blocked_from(env(&[("TERM_PROGRAM", "ghostty")])));
        assert!(blocked_from(env(&[("CODROP_IMAGES", "off")])));
        assert!(blocked_from(env(&[("TMUX", "/tmp/x")])));
        assert!(blocked_from(env(&[("TERM", "screen-256color")])));
        assert!(!blocked_from(env(&[
            ("TMUX", "/tmp/x"),
            ("CODROP_IMAGES", "kitty")
        ])));
    }
}
