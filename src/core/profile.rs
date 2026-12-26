use crate::win::APP_NAME;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub desktop: String,
    pub monitor: String,
    pub value: String,
}

pub fn app_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_NAME)
}

pub fn profile_json_path() -> PathBuf {
    app_data_dir().join("profile.json")
}

pub fn parse_hex_color(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

pub fn normalize_hex_color(value: &str) -> Option<String> {
    let (r, g, b) = parse_hex_color(value.trim())?;
    Some(format!("#{r:02X}{g:02X}{b:02X}"))
}

pub fn is_supported_image_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "bmp" | "webp"
    )
}

pub fn is_supported_video_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "webm" | "mkv" | "mov" | "wmv" | "avi" | "m4v"
    )
}

pub fn is_supported_media_path(path: &Path) -> bool {
    is_supported_image_path(path) || is_supported_video_path(path)
}

/// Resolves either an image path or a `#RRGGBB` solid color (generating a cached 64x64 PNG).
pub fn resolve_wallpaper_path(value: &str, data_dir: &Path) -> Result<String, String> {
    if let Some((r, g, b)) = parse_hex_color(value) {
        let colors_dir = data_dir.join("colors");
        fs::create_dir_all(&colors_dir)
            .map_err(|e| format!("Failed to create colors directory: {e}"))?;
        let png_path = colors_dir.join(format!("{r:02X}{g:02X}{b:02X}.png"));
        if !png_path.exists() {
            let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([r, g, b, 255]));
            img.save(&png_path)
                .map_err(|e| format!("Failed to generate solid color PNG: {e}"))?;
        }
        return Ok(png_path.to_string_lossy().into_owned());
    }

    if value.trim().is_empty() {
        return Err("Wallpaper path is empty.".to_string());
    }
    Ok(value.to_string())
}

pub fn load_profile() -> Vec<Choice> {
    let json_path = profile_json_path();
    if let Ok(raw) = fs::read_to_string(&json_path) {
        if let Ok(choices) = serde_json::from_str::<Vec<Choice>>(&raw) {
            return choices;
        }
    }

    // One-time migration from previous MWallpaper Profile.xml if present
    let legacy_xml = app_data_dir().join("Profile.xml");
    if let Ok(raw) = fs::read_to_string(&legacy_xml) {
        let imported = parse_legacy_profile_xml(&raw);
        if !imported.is_empty() {
            return imported;
        }
    }

    Vec::new()
}

pub fn save_profile(choices: &[Choice]) -> Result<(), String> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create app data folder: {e}"))?;
    let path = profile_json_path();
    let tmp = dir.join("profile.json.tmp");
    let json = serde_json::to_string_pretty(choices)
        .map_err(|e| format!("Failed to serialize profile: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("Failed to write temporary profile: {e}"))?;
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&tmp, &path).map_err(|e| format!("Failed to commit profile: {e}"))?;
    Ok(())
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    Some(
        block[start..end]
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'"),
    )
}

fn parse_legacy_profile_xml(xml: &str) -> Vec<Choice> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<Choice>") {
        let after_start = &rest[start + "<Choice>".len()..];
        let Some(end) = after_start.find("</Choice>") else {
            break;
        };
        let block = &after_start[..end];
        if let (Some(desktop), Some(monitor), Some(value)) = (
            extract_xml_tag(block, "desktop"),
            extract_xml_tag(block, "monitor"),
            extract_xml_tag(block, "value"),
        ) {
            out.push(Choice {
                desktop,
                monitor,
                value,
            });
        }
        rest = &after_start[end + "</Choice>".len()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes_hex_colors() {
        assert_eq!(parse_hex_color("#0a84ff"), Some((10, 132, 255)));
        assert_eq!(normalize_hex_color(" #0a84ff "), Some("#0A84FF".to_string()));
        assert_eq!(parse_hex_color("0a84ff"), None);
        assert_eq!(parse_hex_color("#12345"), None);
    }

    #[test]
    fn generates_solid_color_png() {
        let tmp = tempfile::tempdir().unwrap();
        let path = resolve_wallpaper_path("#102030", tmp.path()).unwrap();
        let img = image::open(&path).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (64, 64));
        assert_eq!(img.get_pixel(0, 0).0, [0x10, 0x20, 0x30, 255]);
    }

    #[test]
    fn imports_legacy_xml_profile() {
        let xml = r#"
            <ArrayOfChoice>
                <Choice>
                    <desktop>{11111111-1111-1111-1111-111111111111}</desktop>
                    <monitor>\\?\DISPLAY#ABC#1</monitor>
                    <value>C:\Wallpapers\a &amp; b.jpg</value>
                </Choice>
            </ArrayOfChoice>
        "#;
        let parsed = parse_legacy_profile_xml(xml);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].value, r"C:\Wallpapers\a & b.jpg");
    }
}
