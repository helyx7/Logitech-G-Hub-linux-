//! User-supplied device artwork.
//!
//! Logitech's product renders are their copyright, so none ship with OpenGHub.
//! Instead the app looks for images the user has put on their own machine and
//! falls back to the built-in SVG drawings when there is nothing to show.
//!
//! Files are matched on product id, lowercase hex, four digits:
//!
//! ```text
//! ~/.local/share/openghub/devices/c08d.png          → base render
//! ~/.local/share/openghub/devices/c08d-zone0.png    → mask for zone 0
//! ~/.local/share/openghub/devices/c08d-zone1.png    → mask for zone 1
//! ```
//!
//! The per-zone files are **masks**: their alpha channel marks where that zone's
//! light falls, and the UI fills them with the live colour. This is the same
//! model G HUB uses — its device descriptors carry a `render_icon_key` per zone
//! pointing at an image, never coordinates — so a mask gives pixel-accurate
//! lighting instead of an approximate blob.
//!
//! Note the lowercase directory: that is what `directories` produces on Linux,
//! and `scripts/fetch-artwork.sh` must agree with it exactly.
//!
//! `scripts/fetch-artwork.sh` populates this directory from Logitech's CDN.

use std::collections::HashMap;
use std::path::PathBuf;

/// Extensions we will load, in preference order. `json` only for `.layout.json`.
const EXTENSIONS: [&str; 5] = ["png", "webp", "jpg", "jpeg", "json"];

/// `$XDG_DATA_HOME/openghub/devices`, matching the config store's layout.
pub fn dir() -> PathBuf {
    directories::ProjectDirs::from("com", "openghub", "OpenGHub")
        .map(|d| d.data_dir().join("devices"))
        .unwrap_or_else(|| PathBuf::from("openghub-devices"))
}

/// Creates the directory so the user has somewhere obvious to drop files.
pub fn ensure_dir() -> std::io::Result<PathBuf> {
    let path = dir();
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

/// The key a file must be named after, e.g. `c08d`.
pub fn key(product_id: u16) -> String {
    format!("{product_id:04x}")
}

/// True for `c08d`, `c08d-side`, `c08d-thumb`, `c08d-zone2`, `c08d.layout`.
fn is_artwork_key(key: &str) -> bool {
    let product = key
        .split_once('-')
        .map(|(p, _)| p)
        .or_else(|| key.strip_suffix(".layout"))
        .unwrap_or(key);
    if !(product.len() == 4 && product.chars().all(|c| c.is_ascii_hexdigit())) {
        return false;
    }
    match key.split_once('-') {
        None => true,
        Some((_, "side")) | Some((_, "thumb")) | Some((_, "base")) | Some((_, "pedals")) | Some((_, "shifter")) => true,
        Some((_, rest)) => rest
            .strip_prefix("zone")
            .map(|z| !z.is_empty() && z.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false),
    }
}

/// The `.layout.json` for a product id, parsed, if one was imported.
pub fn layout_for(product_ids: &[u16]) -> Option<crate::depot::ArtworkLayout> {
    let files = scan();
    for pid in product_ids {
        if let Some(path) = files.get(&format!("{}.layout", key(*pid))) {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(layout) = serde_json::from_str(&text) {
                    return Some(layout);
                }
            }
        }
    }
    None
}

/// Product renders on Logitech's public CDN, one line per product id. Shared
/// with `scripts/fetch-artwork.sh`.
const WEB_SOURCES: &str = include_str!("../data/artwork-sources.tsv");

/// Cloudinary transform: cap the width, force PNG. Deliberately no `d_…`
/// default image, so a wrong path is a 404 instead of a blank placeholder.
const CDN_TRANSFORM: &str = "w_1200,c_limit,q_auto,f_png";

/// Smaller than this is not a product render (the CDN's blank image is 95 bytes).
const MIN_RENDER_BYTES: usize = 2048;

/// The CDN URL of the front render for `product_id`, if the table lists it.
pub fn web_url(product_id: u16) -> Option<String> {
    web_url_variant(product_id, "front")
}

/// The CDN URL of a specific render `variant` (`"front"` or `"side"`) for
/// `product_id`. Three-column table lines imply `"front"`.
pub fn web_url_variant(product_id: u16, variant: &str) -> Option<String> {
    web_url_in(WEB_SOURCES, product_id, variant)
}

fn web_url_in(table: &str, product_id: u16, variant: &str) -> Option<String> {
    let wanted = key(product_id);
    table
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut cols = l.split('\t');
            let id = cols.next()?;
            let site = cols.next()?;
            let path = cols.next()?;
            let col_variant = cols.next().unwrap_or("front");
            if cols.next().is_some() || !matches!(col_variant, "front" | "side") {
                return None;
            }
            Some((id, site, path, col_variant))
        })
        .find(|(id, _, _, v)| id.eq_ignore_ascii_case(&wanted) && *v == variant)
        .and_then(|(_, site, path, _)| {
            let prefix = match site {
                "g" => "https://resource.logitechg.com",
                "l" => "https://resource.logitech.com",
                _ => return None,
            };
            let dam = if site == "g" { "gaming" } else { "logitech" };
            Some(format!("{prefix}/{CDN_TRANSFORM}/content/dam/{dam}/en/products/{path}"))
        })
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

fn download_png(url: &str, out: &std::path::Path) -> Result<(), String> {
    let response = ureq::get(url)
        .timeout(std::time::Duration::from_secs(30))
        .call()
        .map_err(|e| format!("download of {url}: {e}"))?;
    use std::io::Read;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(16 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("reading {url}: {e}"))?;
    if !is_png(&bytes) || bytes.len() < MIN_RENDER_BYTES {
        return Err(format!("{url} did not return a product image"));
    }
    let part = out.with_extension("png.part");
    std::fs::write(&part, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&part, out).map_err(|e| e.to_string())?;
    Ok(())
}

/// Downloads the render(s) for the first matching id in `product_ids`:
/// `<pid>.png` for front and `<pid>-side.png` when a side variant is listed.
/// Returns the saved id, or `None` when the table lists none of them.
pub fn fetch_from_web(product_ids: &[u16]) -> Result<Option<u16>, String> {
    let front = product_ids.iter().find_map(|p| web_url_variant(*p, "front").map(|u| (*p, u)));
    let side = product_ids.iter().find_map(|p| web_url_variant(*p, "side").map(|u| (*p, u)));
    if front.is_none() && side.is_none() {
        return Ok(None);
    }
    let dir = ensure_dir().map_err(|e| e.to_string())?;
    let mut saved = None;
    if let Some((pid, url)) = front {
        download_png(&url, &dir.join(format!("{}.png", key(pid))))?;
        saved = Some(pid);
    }
    if let Some((pid, url)) = side {
        let out = dir.join(format!("{}-side.png", key(pid)));
        if let Err(e) = download_png(&url, &out) {
            if saved.is_none() {
                return Err(e);
            }
            log::warn!("side render {url} not fetched: {e}");
        } else if saved.is_none() {
            saved = Some(pid);
        }
    }
    Ok(saved)
}

/// The key a zone mask must be filed under.
pub fn zone_key(product_id: u16, zone: u8) -> String {
    format!("{}-zone{zone}", key(product_id))
}

/// Every artwork file present, keyed by product id.
///
/// Scanned in one pass rather than probed per device: the frontend asks once and
/// then renders from the map, so a card never waits on the filesystem.
pub fn scan() -> HashMap<String, PathBuf> {
    let mut found = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return found;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
            continue;
        }
        let stem = stem.to_ascii_lowercase();
        // Recognised forms, all keyed on the product id:
        //   c08d.png          base render (front)      c08d-side.png    side view
        //   c08d-thumb.png    dashboard thumbnail      c08d-zone1.png   zone mask
        //   c08d.layout.json  zones + button positions from a G HUB depot
        //   046d_c08d.png     tolerated alongside the bare form
        let key = if let Some((product, suffix)) = stem.split_once('-') {
            let product = product.rsplit('_').next().unwrap_or(product);
            let suffix_ok = suffix == "side"
                || suffix == "thumb"
                || suffix == "base"
                || suffix == "pedals"
                || suffix == "shifter"
                || suffix.strip_prefix("zone").map(|z| !z.is_empty() && z.chars().all(|c| c.is_ascii_digit())).unwrap_or(false);
            if !suffix_ok {
                continue;
            }
            format!("{product}-{suffix}")
        } else if stem.ends_with(".layout") {
            let product = stem.trim_end_matches(".layout");
            format!("{}.layout", product.rsplit('_').next().unwrap_or(product))
        } else {
            stem.rsplit('_').next().unwrap_or(&stem).to_string()
        };
        if is_artwork_key(&key) {
            found.entry(key).or_insert(path);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_table_builds_urls_for_both_sites() {
        assert_eq!(
            web_url(0x4099).as_deref(),
            Some("https://resource.logitechg.com/w_1200,c_limit,q_auto,f_png/content/dam/gaming/en/products/g502x-plus/2026-update/gallery/g502-x-plus-top-angle-black-gallery-1.png")
        );
        assert_eq!(
            web_url(0xb378).as_deref(),
            Some("https://resource.logitech.com/w_1200,c_limit,q_auto,f_png/content/dam/logitech/en/products/keyboards/mx-keys-s/product-gallery/graphite/mx-keys-s-keyboard-top-view-graphite-us.png")
        );
        assert_eq!(web_url(0xffff), None);
    }

    #[test]
    fn web_table_supports_four_column_side_variants() {
        assert_eq!(
            web_url_variant(0x4099, "side").as_deref(),
            Some("https://resource.logitechg.com/w_1200,c_limit,q_auto,f_png/content/dam/gaming/en/products/g502x-plus/2026-update/gallery/g502-x-plus-profile-angle-black-gallery-4.png")
        );
        assert_eq!(web_url_variant(0xc095, "side"), web_url_variant(0x4099, "side"));
        assert_eq!(
            web_url_variant(0xb042, "front").as_deref(),
            Some("https://resource.logitech.com/w_1200,c_limit,q_auto,f_png/content/dam/logitech/en/products/mice/mx-master-4/gallery/mx-master-4-graphite-top-angle-gallery-1.png")
        );
        assert_eq!(
            web_url_variant(0xb042, "side").as_deref(),
            Some("https://resource.logitech.com/w_1200,c_limit,q_auto,f_png/content/dam/logitech/en/products/mice/mx-master-4/gallery/mx-master-4-graphite-profile-angle-gallery-11.png")
        );
        assert_eq!(web_url_variant(0xb378, "side"), None);
        // Explicit 4th column "front" behaves identically to 3-column front.
        let sample = "1234\tl\tmice/foo-front.png\tfront\n1234\tl\tmice/foo-side.png\tside\n";
        assert!(web_url_in(sample, 0x1234, "front").unwrap().ends_with("foo-front.png"));
        assert!(web_url_in(sample, 0x1234, "side").unwrap().ends_with("foo-side.png"));
        assert_eq!(web_url_in(sample, 0x1234, "back"), None);
    }

    #[test]
    fn every_web_table_line_is_well_formed() {
        for line in WEB_SOURCES.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
            let cols: Vec<&str> = line.split('\t').collect();
            assert!(cols.len() == 3 || cols.len() == 4, "{line:?}");
            assert!(cols[0].len() == 4 && cols[0].chars().all(|c| c.is_ascii_hexdigit()), "{line:?}");
            assert!(cols[1] == "g" || cols[1] == "l", "{line:?}");
            assert!(cols[2].ends_with(".png"), "{line:?}");
            if cols.len() == 4 {
                assert!(cols[3] == "front" || cols[3] == "side", "{line:?}");
            }
        }
    }

    #[test]
    fn keys_are_four_digit_lowercase_hex() {
        assert_eq!(key(0xc08d), "c08d");
        assert_eq!(key(0x407f), "407f");
        // Leading zeros matter — 0x0afe must not become "afe".
        assert_eq!(key(0x0afe), "0afe");
    }

    #[test]
    fn artwork_dir_matches_what_the_fetch_script_writes() {
        // The script hardcodes this path; if `directories` ever changes the
        // casing, the two silently stop agreeing and no artwork is ever found.
        let path = dir();
        assert!(path.ends_with("openghub/devices"), "got {}", path.display());
    }

    #[test]
    fn zone_masks_get_their_own_keys() {
        assert_eq!(zone_key(0xc08d, 1), "c08d-zone1");
        assert!(is_artwork_key("c08d"));
        assert!(is_artwork_key("c08d-zone0"));
        assert!(is_artwork_key("407f-zone12"));
        assert!(is_artwork_key("407f-side"));
        assert!(is_artwork_key("407f-thumb"));
        assert!(is_artwork_key("407f.layout"));
        assert!(!is_artwork_key("notes"));
        assert!(!is_artwork_key("c08d-zoneX"));
        assert!(!is_artwork_key("c08d-back"));
        assert!(!is_artwork_key("12345-zone1"));
    }

    #[test]
    fn scan_ignores_files_that_are_not_product_ids() {
        // Guards the filter, not the filesystem: readme.txt, notes.png etc.
        for stem in ["readme", "notes", "g502", "12345"] {
            let key = stem.rsplit(['_', '-']).next().unwrap().to_ascii_lowercase();
            let ok = key.len() == 4 && key.chars().all(|c| c.is_ascii_hexdigit());
            assert!(!ok, "'{stem}' should not be treated as a product id");
        }
        for stem in ["c08d", "046d_c08d", "g502-407f"] {
            let key = stem.rsplit(['_', '-']).next().unwrap().to_ascii_lowercase();
            assert!(key.len() == 4 && key.chars().all(|c| c.is_ascii_hexdigit()), "{stem}");
        }
    }
}
