//! This machine's desktop rectangle on Linux, in the coordinate space the
//! compositor maps absolute pointer devices onto.
//!
//! * KDE Plasma (X11 and Wayland): `kscreen-doctor -j`. Output positions are
//!   logical; mode sizes are physical pixels, so each output's logical size
//!   is `mode / scale`, with width and height swapped for 90°/270° rotation.
//! * Other X11 sessions: `xrandr --current` ("current W x H").
//!
//! Only the bounding box matters: the uinput pointer is absolute and the
//! compositor spreads its 0..=65535 range over that box.

use std::process::Command;

use mf_protocol::Rect;

/// Detect the desktop, or `None` if no supported tool answered.
pub fn detect() -> Option<Rect> {
    kscreen().or_else(xrandr)
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn kscreen() -> Option<Rect> {
    parse_kscreen(&run("kscreen-doctor", &["-j"])?)
}

fn xrandr() -> Option<Rect> {
    parse_xrandr(&run("xrandr", &["--current"])?)
}

/// Bounding box of all enabled outputs in kscreen-doctor's JSON.
pub fn parse_kscreen(json: &str) -> Option<Rect> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    for o in v.get("outputs")?.as_array()? {
        if o.get("enabled").and_then(serde_json::Value::as_bool) != Some(true) {
            continue;
        }
        let mode_id = o.get("currentModeId")?;
        let mode = o
            .get("modes")?
            .as_array()?
            .iter()
            .find(|m| m.get("id") == Some(mode_id))?;
        let size = mode.get("size")?;
        let (mut w, mut h) = (size.get("width")?.as_f64()?, size.get("height")?.as_f64()?);
        // KScreen rotation flags: 1 none, 2 left (90°), 4 inverted, 8 right (270°).
        if matches!(
            o.get("rotation").and_then(serde_json::Value::as_u64),
            Some(2 | 8)
        ) {
            std::mem::swap(&mut w, &mut h);
        }
        let scale = o
            .get("scale")
            .and_then(serde_json::Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let pos = o.get("pos")?;
        let (x, y) = (pos.get("x")?.as_f64()?, pos.get("y")?.as_f64()?);
        let (r, b) = (x + w / scale, y + h / scale);
        bounds = Some(match bounds {
            None => (x, y, r, b),
            Some((x0, y0, r0, b0)) => (x0.min(x), y0.min(y), r0.max(r), b0.max(b)),
        });
    }
    let (x, y, r, b) = bounds?;
    let rect = Rect::new(
        x.round() as i32,
        y.round() as i32,
        (r - x).round() as i32,
        (b - y).round() as i32,
    );
    rect.validate().ok().map(|()| rect)
}

/// `Screen 0: minimum 8 x 8, current 1920 x 1080, maximum 32767 x 32767`.
pub fn parse_xrandr(text: &str) -> Option<Rect> {
    let line = text.lines().find(|l| l.starts_with("Screen "))?;
    let cur = line.split(", ").find_map(|p| p.strip_prefix("current "))?;
    let mut it = cur.split(" x ");
    let w = it.next()?.trim().parse().ok()?;
    let h = it.next()?.trim().parse().ok()?;
    let rect = Rect::new(0, 0, w, h);
    rect.validate().ok().map(|()| rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured from this project's Parrot machine (KDE Plasma 6.3, Wayland),
    // trimmed to the fields used.
    const PARROT: &str = r#"{"outputs":[{"enabled":true,"currentModeId":"1",
        "modes":[{"id":"1","size":{"width":1920,"height":1080}}],
        "pos":{"x":0,"y":0},"rotation":1,"scale":1.05}]}"#;

    #[test]
    fn kscreen_single_scaled_output() {
        assert_eq!(parse_kscreen(PARROT), Some(Rect::new(0, 0, 1829, 1029)));
    }

    #[test]
    fn kscreen_two_outputs_rotation_and_disabled() {
        let j = r#"{"outputs":[
          {"enabled":true,"currentModeId":"a","modes":[{"id":"a","size":{"width":2560,"height":1440}}],
           "pos":{"x":0,"y":0},"rotation":1,"scale":2.0},
          {"enabled":true,"currentModeId":"b","modes":[{"id":"b","size":{"width":1920,"height":1080}}],
           "pos":{"x":1280,"y":-200},"rotation":2,"scale":1.0},
          {"enabled":false,"currentModeId":"c","modes":[{"id":"c","size":{"width":800,"height":600}}],
           "pos":{"x":9000,"y":0},"rotation":1,"scale":1.0}]}"#;
        // 1280x720 at 0,0 and (rotated) 1080x1920 at 1280,-200.
        assert_eq!(parse_kscreen(j), Some(Rect::new(0, -200, 2360, 1920)));
    }

    #[test]
    fn xrandr_current_size() {
        let t =
            "Screen 0: minimum 8 x 8, current 3286 x 1080, maximum 32767 x 32767\neDP-1 connected";
        assert_eq!(parse_xrandr(t), Some(Rect::new(0, 0, 3286, 1080)));
        assert_eq!(parse_xrandr("garbage"), None);
    }
}
