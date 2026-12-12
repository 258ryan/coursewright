//! See-through colours. A fill or outline keeps its transparency in the colour
//! itself (`#rrggbbaa`), so a box can be see-through while its text stays solid.
//! A browser's colour picker knows only `#rrggbb`, so these split a colour into
//! the two and put it back together.

use scormcraft_core::schema::ThemeColors;

use super::inspector::fields::resolved_hex;

/// `value` as `#rrggbb` and how see-through it is, 0 (solid) to 100 (gone).
/// `None` when it names no colour, such as `transparent`.
pub fn split(value: &str, theme: &ThemeColors) -> Option<(String, f64)> {
    let v = value.trim();
    if let Some(hex) = resolved_hex(v, theme) {
        return Some((hex, 0.0));
    }
    let from_alpha = |a: f64| ((1.0 - a.clamp(0.0, 1.0)) * 100.0).round();
    if let Some(digits) = v.strip_prefix('#').filter(|d| d.chars().all(|c| c.is_ascii_hexdigit())) {
        return match digits.len() {
            3 => Some((format!("#{}", digits.chars().flat_map(|c| [c, c]).collect::<String>()), 0.0)),
            8 => {
                let a = u8::from_str_radix(&digits[6..], 16).ok()?;
                Some((format!("#{}", &digits[..6]), from_alpha(f64::from(a) / 255.0)))
            }
            _ => None,
        };
    }
    let inner = v.strip_prefix("rgba(").or_else(|| v.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    let number = |p: &str, full: f64| match p.strip_suffix('%') {
        Some(n) => n.parse::<f64>().ok().map(|n| n / 100.0 * full),
        None => p.parse::<f64>().ok(),
    };
    let channel = |i: usize| number(parts.get(i)?, 255.0).map(|n| n.round().clamp(0.0, 255.0) as u8);
    let alpha = match parts.get(3) {
        Some(p) => number(p, 1.0)?,
        None => 1.0,
    };
    Some((format!("#{:02x}{:02x}{:02x}", channel(0)?, channel(1)?, channel(2)?), from_alpha(alpha)))
}

/// `hex` (`#rrggbb`) made `transparency` percent see-through.
pub fn join(hex: &str, transparency: f64) -> String {
    let t = transparency.clamp(0.0, 100.0);
    if t < 0.5 {
        hex.to_owned()
    } else {
        format!("{hex}{:02x}", ((1.0 - t / 100.0) * 255.0).round() as u8)
    }
}

/// How see-through `value` is; a missing colour is wholly so.
pub fn transparency(value: &str, theme: &ThemeColors) -> f64 {
    split(value, theme).map_or(100.0, |(_, t)| t)
}

/// `value` made `transparency` percent see-through. Without a colour of its
/// own it becomes white, so that lowering the number shows something.
pub fn with_transparency(value: &str, transparency: f64, theme: &ThemeColors) -> String {
    let hex = split(value, theme).map_or_else(|| "#ffffff".to_owned(), |(hex, _)| hex);
    join(&hex, transparency)
}

/// A newly picked `#rrggbb`, as see-through as the colour it replaces. From
/// no colour at all, the pick is solid.
pub fn keep(old: &str, picked: &str, theme: &ThemeColors) -> String {
    match split(old, theme) {
        Some((_, t)) if t < 100.0 => join(picked, t),
        _ => picked.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_split_and_join() {
        let t = ThemeColors::default();
        assert_eq!(split("#ff0000", &t), Some(("#ff0000".into(), 0.0)));
        assert_eq!(split("#f00", &t), Some(("#ff0000".into(), 0.0)));
        assert_eq!(split("#ff000080", &t), Some(("#ff0000".into(), 50.0)));
        assert_eq!(split("rgba(255, 0, 0, 0.250)", &t), Some(("#ff0000".into(), 75.0)));
        assert_eq!(split("rgb(0 0 0 / 40%)", &t), Some(("#000000".into(), 60.0)));
        assert_eq!(split("transparent", &t), None);
        assert_eq!(join("#102030", 0.0), "#102030");
        assert_eq!(join("#102030", 100.0), "#10203000");
        assert_eq!(with_transparency("#ffffff", 50.0, &t), "#ffffff80");
        assert_eq!(with_transparency("transparent", 30.0, &t), "#ffffffb3");
    }

    #[test]
    fn a_new_colour_stays_as_see_through_as_the_old() {
        let t = ThemeColors::default();
        assert_eq!(keep("#ff000080", "#00ff00", &t), "#00ff0080");
        assert_eq!(keep("#ff0000", "#00ff00", &t), "#00ff00");
        assert_eq!(keep("transparent", "#00ff00", &t), "#00ff00");
    }
}
