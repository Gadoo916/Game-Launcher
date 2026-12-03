use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameLaunch {
    pub source: String,
    pub steam_app_id: Option<String>,
    pub epic_app_name: Option<String>,
    pub executable_path: Option<String>,
    pub launch_args: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
    /// Wide key art used as the full-window backdrop (Steam library hero).
    #[serde(default)]
    pub hero: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    pub launch: GameLaunch,
    pub created_at: i64,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub sort: String,
}
impl Default for Settings {
    fn default() -> Self {
        Settings {
            sort: "name".to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub steam_found: usize,
    pub epic_found: usize,
    pub direct_found: usize,
    pub added: usize,
}

/// Live state of a library game, computed from the OS and the Steam/Epic manifests.
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct GameState {
    pub id: String,
    pub running: bool,
    /// "none" | "required" | "updating"
    pub update: String,
}

/// A Steam login saved in `config/loginusers.vdf` on this PC.
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct SteamAccount {
    pub account_name: String,
    pub persona_name: String,
    /// The account Steam will sign into by default.
    pub current: bool,
    /// Steam has a saved credential for this account on this PC.
    pub saved_password: bool,
    pub last_used: i64,
    #[serde(skip)]
    pub steam_id: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub games: Vec<Game>,
    pub settings: Settings,
    #[serde(default)]
    pub game_folders: Vec<String>,
    #[serde(default)]
    pub medal_clips_folder: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MedalClip {
    name: String,
    path: String,
    game_name: String,
    modified_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MedalClipList {
    folder: Option<String>,
    clips: Vec<MedalClip>,
}

struct AppState {
    library: Arc<Mutex<Library>>,
    file_path: PathBuf,
}

fn now_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn load_library(path: &PathBuf) -> Library {
    if let Ok(data) = fs::read_to_string(path) {
        serde_json::from_str(&data).unwrap_or_default()
    } else {
        Library::default()
    }
}

fn save_library(path: &PathBuf, lib: &Library) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let data = serde_json::to_string_pretty(lib).map_err(|e| e.to_string())?;
    fs::write(path, data).map_err(|e| e.to_string())
}

fn merge_scanned_library(
    library: &Arc<Mutex<Library>>,
    file_path: &PathBuf,
    scanned: Library,
    initial_game_ids: &HashSet<String>,
) -> Result<(), String> {
    let mut current = library.lock().unwrap();
    for scanned_game in scanned.games {
        if let Some(existing) = current
            .games
            .iter_mut()
            .find(|game| game.id == scanned_game.id)
        {
            if existing.cover.is_none() {
                existing.cover = scanned_game.cover;
            }
            if existing.hero.is_none() {
                existing.hero = scanned_game.hero;
            }
            if existing
                .description
                .as_deref()
                .unwrap_or("")
                .trim()
                .is_empty()
            {
                existing.description = scanned_game.description;
            }
            continue;
        }

        // A game that existed when scanning started may have been deleted while
        // the scan ran. Do not bring it back from the scan snapshot.
        if initial_game_ids.contains(&scanned_game.id) {
            continue;
        }
        let duplicate =
            current
                .games
                .iter()
                .any(|game| match scanned_game.launch.source.as_str() {
                    "steam" => {
                        game.launch.source == "steam"
                            && game.launch.steam_app_id == scanned_game.launch.steam_app_id
                    }
                    "epic" => {
                        game.launch.source == "epic"
                            && game.launch.epic_app_name == scanned_game.launch.epic_app_name
                    }
                    "direct" => {
                        game.launch.source == "direct"
                            && game.launch.executable_path.as_deref().map(normalize_path)
                                == scanned_game
                                    .launch
                                    .executable_path
                                    .as_deref()
                                    .map(normalize_path)
                    }
                    _ => false,
                });
        if !duplicate {
            current.games.push(scanned_game);
        }
    }
    save_library(file_path, &current)
}

fn normalize_path(p: &str) -> String {
    p.to_lowercase().replace('/', "\\")
}

// ---------- Steam ----------

fn find_steam_root() -> Option<PathBuf> {
    for key in [
        "HKLM\\SOFTWARE\\WOW6432Node\\Valve\\Steam",
        "HKLM\\SOFTWARE\\Valve\\Steam",
    ] {
        if let Ok(out) = std::process::Command::new("reg")
            .args(["query", key, "/v", "InstallPath"])
            .output()
        {
            let s = String::from_utf8_lossy(&out.stdout);
            for line in s.lines() {
                if let Some(pos) = line.find("REG_SZ") {
                    let val = line[pos + 6..].trim();
                    if !val.is_empty() {
                        let p = PathBuf::from(val);
                        if p.exists() {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    for p in ["C:\\Program Files (x86)\\Steam", "C:\\Program Files\\Steam"] {
        let pb = PathBuf::from(p);
        if pb.join("steam.exe").exists() || pb.join("steamapps").exists() {
            return Some(pb);
        }
    }
    None
}

fn steam_library_folders(steam_root: &PathBuf) -> Vec<PathBuf> {
    let mut folders = vec![steam_root.clone()];
    let vdf = steam_root.join("steamapps").join("libraryfolders.vdf");
    if let Ok(content) = fs::read_to_string(&vdf) {
        for line in content.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("\"path\"") {
                let rest = rest.trim();
                if rest.starts_with('"') && rest.ends_with('"') && rest.len() > 2 {
                    let val = &rest[1..rest.len() - 1];
                    let unescaped = val.replace("\\\\", "\\");
                    let p = PathBuf::from(&unescaped);
                    if p.exists() && !folders.iter().any(|f| f == &p) {
                        folders.push(p);
                    }
                }
            }
        }
    }
    folders
}

fn extract_vdf_value(content: &str, key: &str) -> Option<String> {
    let key_lower = key.to_lowercase();
    for line in content.lines() {
        let t = line.trim();
        if !t.starts_with('"') {
            continue;
        }
        if let Some(end1) = t[1..].find('"') {
            let k = &t[1..=end1];
            if k.to_lowercase() != key_lower {
                continue;
            }
            let rest = t[end1 + 2..].trim();
            if rest.starts_with('"') {
                if let Some(end2) = rest[1..].find('"') {
                    return Some(rest[1..=end2].to_string());
                }
            }
        }
    }
    None
}

// ---------- helpers ----------

fn scan_folder_for_exes(folder: &Path) -> Vec<PathBuf> {
    let mut exes = Vec::new();
    collect_exes_in_dir(folder, &mut exes);
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                collect_exes_in_dir(&entry.path(), &mut exes);
            }
        }
    }
    exes
}

fn collect_exes_in_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                if entry
                    .path()
                    .extension()
                    .map(|e| e.eq_ignore_ascii_case("exe"))
                    .unwrap_or(false)
                {
                    out.push(entry.path());
                }
            }
        }
    }
}

// ---------- Steam cover ----------

fn download_to(url: &str, dest: &Path) -> bool {
    let resp = match ureq::get(url).set("User-Agent", "GameLauncher/0.1").call() {
        Ok(r) if r.status() == 200 => r,
        _ => return false,
    };
    let tmp = dest.with_extension("part");
    let mut file = match fs::File::create(&tmp) {
        Ok(f) => f,
        Err(_) => return false,
    };
    if std::io::copy(&mut resp.into_reader(), &mut file).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    drop(file);
    if fs::rename(&tmp, dest).is_ok() {
        true
    } else {
        // Windows refuses to rename over an existing file; copy overwrites.
        let copied = fs::copy(&tmp, dest).is_ok();
        let _ = fs::remove_file(&tmp);
        copied
    }
}

fn cover_priority(file_name: &str) -> Option<u8> {
    match file_name.to_lowercase().as_str() {
        "library_600x900.jpg" | "library_600x900.png" => Some(0),
        "library_capsule.jpg" | "library_capsule.png" => Some(1),
        "library_header.jpg" | "library_header.png" => Some(2),
        "header.jpg" | "header.png" => Some(3),
        "library_hero.jpg" | "library_hero.png" => Some(4),
        "library_hero_blur.jpg" | "library_hero_blur.png" => Some(5),
        _ => None,
    }
}

fn collect_files_recursive(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(&path, depth + 1, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// Finds a cover in Steam's local cache. Steam stores assets either directly
/// under `librarycache/<appid>/` or nested in hash-named folders, e.g.
/// `librarycache/<appid>/<hash>/library_capsule.jpg`.
fn find_local_steam_cover(root: &Path, appid: &str) -> Option<PathBuf> {
    let cache = root.join("appcache").join("librarycache");

    // Legacy flat filenames (older Steam clients).
    for name in [
        format!("{}_library_600x900.jpg", appid),
        format!("{}_header.jpg", appid),
    ] {
        let p = cache.join(name);
        if p.is_file() {
            return Some(p);
        }
    }

    // Per-app folder, including hash-named subfolders.
    let app_dir = cache.join(appid);
    if app_dir.is_dir() {
        let mut files = Vec::new();
        collect_files_recursive(&app_dir, 0, &mut files);
        files.sort_by_key(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(cover_priority)
                .unwrap_or(255)
        });
        if let Some(found) = files.into_iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(cover_priority)
                .is_some()
        }) {
            return Some(found);
        }
    }

    // userdata/*/config/grid/<appid>*.jpg|png (custom user covers).
    let userdata = root.join("userdata");
    if let Ok(entries) = fs::read_dir(&userdata) {
        let mut best: Option<(u8, PathBuf)> = None;
        for entry in entries.flatten() {
            let grid = entry.path().join("config").join("grid");
            let Ok(gentries) = fs::read_dir(&grid) else {
                continue;
            };
            for ge in gentries.flatten() {
                let name = ge.file_name().to_string_lossy().to_lowercase();
                if !name.starts_with(appid) {
                    continue;
                }
                let ext = name.rsplit('.').next().unwrap_or("");
                if ext != "jpg" && ext != "jpeg" && ext != "png" {
                    continue;
                }
                let rank = if name == format!("{}.jpg", appid) || name == format!("{}.png", appid) {
                    0
                } else if name == format!("{}p.jpg", appid) || name == format!("{}p.png", appid) {
                    1
                } else {
                    2
                };
                if best.as_ref().map(|(r, _)| rank < *r).unwrap_or(true) {
                    best = Some((rank, ge.path()));
                }
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
    }

    None
}

/// Finds the wide "library hero" artwork in Steam's local cache. Unlike the
/// cover lookup this ignores portrait capsules and headers.
fn find_local_steam_hero(root: &Path, appid: &str) -> Option<PathBuf> {
    let cache = root.join("appcache").join("librarycache");

    for name in [
        format!("{}_library_hero.jpg", appid),
        format!("{}_library_hero.png", appid),
    ] {
        let p = cache.join(name);
        if p.is_file() {
            return Some(p);
        }
    }

    let app_dir = cache.join(appid);
    if app_dir.is_dir() {
        let mut files = Vec::new();
        collect_files_recursive(&app_dir, 0, &mut files);
        if let Some(found) = files.into_iter().find(|p| {
            matches!(
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.to_lowercase())
                    .as_deref(),
                Some("library_hero.jpg") | Some("library_hero.png")
            )
        }) {
            return Some(found);
        }
    }

    None
}

/// Newer Steam apps no longer expose `library_600x900.jpg` on the legacy CDN.
/// Ask the store API for its current asset URLs instead.
fn steam_store_details(appid: &str) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let url = format!(
        "https://store.steampowered.com/api/appdetails?appids={}&l=english&cc=US",
        appid
    );
    let resp = ureq::get(&url)
        .set("User-Agent", "GameLauncher/0.1")
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let json: Value = serde_json::from_str(&resp.into_string().ok()?).ok()?;
    let node = json.get(appid)?;
    if !node
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return None;
    }
    let data = node.get("data")?;
    // `background_raw` is much larger than `header_image`, so it survives the
    // portrait crop better. Fall back to the header when it is unavailable.
    let mut cover_url = None;
    for key in ["background_raw", "header_image"] {
        if let Some(u) = data.get(key).and_then(|v| v.as_str()) {
            if !u.is_empty() {
                cover_url = Some(u.to_string());
                break;
            }
        }
    }
    // Wide key art for the full-window backdrop.
    let mut hero_url = None;
    for key in ["background_raw", "background", "header_image"] {
        if let Some(u) = data.get(key).and_then(|v| v.as_str()) {
            if !u.is_empty() {
                hero_url = Some(u.to_string());
                break;
            }
        }
    }
    let description = data
        .get("short_description")
        .and_then(|v| v.as_str())
        .map(clean_description)
        .filter(|s| !s.is_empty());
    Some((cover_url, description, hero_url))
}

/// Steam returns short descriptions as light HTML. Strip tags and decode the
/// handful of entities that show up in practice.
fn clean_description(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn steam_store_cover_url(appid: &str) -> Option<String> {
    steam_store_details(appid).and_then(|(cover, _, _)| cover)
}

fn steam_store_hero_url(appid: &str) -> Option<String> {
    steam_store_details(appid).and_then(|(_, _, hero)| hero)
}

fn fetch_steam_description(appid: &str) -> Option<String> {
    steam_store_details(appid).and_then(|(_, description, _)| description)
}

fn fetch_steam_cover(app_data: &Path, appid: &str, steam_root: Option<&Path>) -> Option<String> {
    let covers_dir = app_data.join("covers");
    let _ = fs::create_dir_all(&covers_dir);
    let dest = covers_dir.join(format!("{}.jpg", appid));

    // 1. Local Steam cache (preferred).
    if let Some(root) = steam_root {
        if let Some(local) = find_local_steam_cover(root, appid) {
            if fs::copy(&local, &dest).is_ok() {
                return Some(dest.to_string_lossy().to_string());
            }
        }
    }

    // 2. Legacy CDN paths.
    let urls = [
        format!(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/library_600x900.jpg",
            appid
        ),
        format!(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/header.jpg",
            appid
        ),
    ];
    for url in &urls {
        if download_to(url, &dest) {
            return Some(dest.to_string_lossy().to_string());
        }
    }

    // 3. Current store assets (hash-based URLs) for newer titles.
    if let Some(url) = steam_store_cover_url(appid) {
        if download_to(&url, &dest) {
            return Some(dest.to_string_lossy().to_string());
        }
    }

    None
}

fn fetch_steam_hero(app_data: &Path, appid: &str, steam_root: Option<&Path>) -> Option<String> {
    let covers_dir = app_data.join("covers");
    let _ = fs::create_dir_all(&covers_dir);
    let dest = covers_dir.join(format!("{}_hero.jpg", appid));

    // 1. Local Steam cache.
    if let Some(root) = steam_root {
        if let Some(local) = find_local_steam_hero(root, appid) {
            if fs::copy(&local, &dest).is_ok() {
                return Some(dest.to_string_lossy().to_string());
            }
        }
    }

    // 2. Legacy CDN (works for older titles).
    let urls = [
        format!(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/library_hero.jpg",
            appid
        ),
        format!(
            "https://cdn.akamai.steamstatic.com/steam/apps/{}/library_hero.jpg",
            appid
        ),
    ];
    for url in &urls {
        if download_to(url, &dest) {
            return Some(dest.to_string_lossy().to_string());
        }
    }

    // 3. Current store assets (hash-based URLs) for newer titles.
    if let Some(url) = steam_store_hero_url(appid) {
        if download_to(&url, &dest) {
            return Some(dest.to_string_lossy().to_string());
        }
    }

    None
}

// ---------- Steam search / cover fill ----------

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '!' | '*' | '\'' | '(' | ')' | ';' | ':' | '@' | '&' | '=' | '+' | '$' | ',' | '/'
            | '?' | '#' | '[' | ']' => {
                // percent-encode
                for b in c.to_string().as_bytes() {
                    out.push_str(&format!("%{:02X}", b));
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn search_steam_appid(name: &str) -> Option<String> {
    let term = url_encode(name);
    let url = format!(
        "https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US",
        term
    );
    let resp = ureq::get(&url).call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    let text = resp.into_string().ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    let items = json.get("items")?.as_array()?;
    let first = items.first()?;
    let id = first.get("id")?;
    // id may be number or string
    if let Some(n) = id.as_u64() {
        Some(n.to_string())
    } else {
        id.as_str().map(|s| s.to_string())
    }
}

/// A cover is missing when it is unset or points to a file that no longer exists.
fn cover_missing(game: &Game) -> bool {
    match &game.cover {
        None => true,
        Some(p) => !Path::new(p).exists(),
    }
}

/// Try to fill missing metadata (cover and/or description). Uses steam_app_id
/// when present, otherwise searches Steam Store by name. Never overwrites a
/// valid cover or an existing description.
fn hero_missing(game: &Game) -> bool {
    match &game.hero {
        None => true,
        Some(p) => !Path::new(p).exists(),
    }
}

fn try_fill_metadata(app_data: &Path, steam_root: Option<&Path>, game: &mut Game) {
    let need_cover = cover_missing(game);
    let need_hero = hero_missing(game);
    let need_description = game
        .description
        .as_deref()
        .map(|d| d.trim().is_empty())
        .unwrap_or(true);
    if !need_cover && !need_hero && !need_description {
        return;
    }
    let appid = if game.launch.source == "steam" {
        game.launch
            .steam_app_id
            .clone()
            .or_else(|| search_steam_appid(&game.name))
    } else {
        search_steam_appid(&game.name)
    };
    let Some(id) = appid else {
        return;
    };
    if need_cover {
        game.cover = fetch_steam_cover(app_data, &id, steam_root);
    }
    if need_hero {
        game.hero = fetch_steam_hero(app_data, &id, steam_root);
    }
    if need_description {
        if let Some(description) = fetch_steam_description(&id) {
            game.description = Some(description);
        }
    }
}

fn needs_metadata(game: &Game) -> bool {
    cover_missing(game)
        || hero_missing(game)
        || game
            .description
            .as_deref()
            .map(|d| d.trim().is_empty())
            .unwrap_or(true)
}

// ---------- running / update status ----------

// fullscreen-f11-key-handler-migration-marker

fn cached_steam_root() -> Option<PathBuf> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(find_steam_root).clone()
}

/// Steam's EAppState bitmask (from appmanifest `<appid>.acf`).
const STEAM_UPDATE_REQUIRED: u64 = 2;
const STEAM_UPDATE_QUEUED: u64 = 8;
const STEAM_FILES_MISSING: u64 = 32;
const STEAM_FILES_CORRUPT: u64 = 128;
const STEAM_UPDATE_PAUSED: u64 = 512;

/// Anything that means "this install is not at its newest built version".
const STEAM_NEEDS_UPDATE: u64 = STEAM_UPDATE_REQUIRED
    | STEAM_UPDATE_QUEUED
    | STEAM_FILES_MISSING
    | STEAM_FILES_CORRUPT
    | STEAM_UPDATE_PAUSED;

// Actively working on the install. 512 (UpdatePaused) is deliberately excluded:
// a paused download still shows as "Update required" instead of spinning forever.
const STEAM_BUSY: u64 = 256          // UpdateRunning
    | 1024                           // UpdateStarted
    | 16_384                         // Validating
    | 32_768                         // AddingFiles
    | 65_536                         // Preallocating
    | 131_072                        // Downloading
    | 262_144                        // Staging
    | 524_288                        // Committing
    | 1_048_576; // UpdateStopping

fn steam_app_install(appid: &str) -> Option<(PathBuf, u64)> {
    let root = cached_steam_root()?;
    for library in steam_library_folders(&root) {
        let manifest = library
            .join("steamapps")
            .join(format!("appmanifest_{}.acf", appid));
        let Ok(content) = fs::read_to_string(&manifest) else {
            continue;
        };
        let Some(installdir) = extract_vdf_value(&content, "installdir") else {
            continue;
        };
        let flags = extract_vdf_value(&content, "StateFlags")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let install_dir = library.join("steamapps").join("common").join(installdir);
        return Some((install_dir, flags));
    }
    None
}

fn steam_update_state(flags: u64) -> &'static str {
    if flags & STEAM_BUSY != 0 {
        "updating"
    } else if flags & STEAM_NEEDS_UPDATE != 0 {
        "required"
    } else {
        "none"
    }
}

struct EpicAppInfo {
    install_dir: PathBuf,
    process_names: Vec<String>,
    incomplete: bool,
    pending_update: bool,
    needs_validation: bool,
}

fn epic_app_info(app_name: &str) -> Option<EpicAppInfo> {
    let program_data = std::env::var_os("ProgramData")?;
    let manifests = PathBuf::from(program_data)
        .join("Epic")
        .join("EpicGamesLauncher")
        .join("Data")
        .join("Manifests");
    let entries = fs::read_dir(manifests).ok()?;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("item"))
            .unwrap_or(false)
        {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&content) else {
            continue;
        };
        if value.get("AppName").and_then(|v| v.as_str()) != Some(app_name) {
            continue;
        }
        let install_dir = value
            .get("InstallLocation")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)?;

        let mut process_names = Vec::new();
        if let Some(list) = value.get("ProcessNames").and_then(|v| v.as_array()) {
            for item in list {
                if let Some(name) = item.as_str() {
                    process_names.push(name.to_string());
                }
            }
        }
        if let Some(name) = value.get("MainWindowProcessName").and_then(|v| v.as_str()) {
            if !name.is_empty() {
                process_names.push(name.to_string());
            }
        }

        let pending_update = value
            .get("PendingManifestPath")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| Path::new(s).exists())
            .unwrap_or(false);

        return Some(EpicAppInfo {
            install_dir,
            process_names,
            incomplete: value
                .get("bIsIncompleteInstall")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            pending_update,
            needs_validation: value
                .get("bNeedsValidation")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        });
    }
    None
}

fn lower_path(path: &Path) -> String {
    let text = path.to_string_lossy().to_lowercase().replace('/', "\\");
    text.strip_prefix("\\\\?\\").unwrap_or(&text).to_string()
}

fn path_is_under(path: &Path, dir: &Path) -> bool {
    let file = lower_path(path);
    let mut root = lower_path(dir);
    while root.ends_with('\\') && root.len() > 3 {
        root.pop();
    }
    !root.is_empty() && (file == root || file.starts_with(&(root + "\\")))
}

#[cfg(windows)]
fn running_process_paths() -> Vec<PathBuf> {
    use sysinfo::{ProcessesToUpdate, System};

    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    system
        .processes()
        .values()
        .filter_map(|process| process.exe().map(Path::to_path_buf))
        .collect()
}

#[cfg(not(windows))]
fn running_process_paths() -> Vec<PathBuf> {
    Vec::new()
}

fn game_state(game: &Game, running: &[PathBuf]) -> GameState {
    let mut state = GameState {
        id: game.id.clone(),
        running: false,
        update: "none".to_string(),
    };

    match game.launch.source.as_str() {
        "steam" => {
            if let Some(appid) = game.launch.steam_app_id.as_deref() {
                if let Some((install_dir, flags)) = steam_app_install(appid) {
                    state.running = running.iter().any(|p| path_is_under(p, &install_dir));
                    state.update = steam_update_state(flags).to_string();
                }
            }
        }
        "epic" => {
            if let Some(app_name) = game.launch.epic_app_name.as_deref() {
                if let Some(info) = epic_app_info(app_name) {
                    state.running = running.iter().any(|p| {
                        path_is_under(p, &info.install_dir)
                            || p.file_name()
                                .and_then(|f| f.to_str())
                                .map(|file| {
                                    info.process_names
                                        .iter()
                                        .any(|name| name.eq_ignore_ascii_case(file))
                                })
                                .unwrap_or(false)
                    });
                    state.update = if info.incomplete || info.pending_update {
                        "required".to_string()
                    } else if info.needs_validation {
                        "updating".to_string()
                    } else {
                        "none".to_string()
                    };
                }
            }
        }
        "direct" => {
            if let Some(exe) = game.launch.executable_path.as_deref() {
                let exe = lower_path(Path::new(exe));
                state.running = running.iter().any(|p| lower_path(p) == exe);
            }
        }
        _ => {}
    }

    state
}

#[tauri::command]
async fn get_game_states(state: State<'_, AppState>) -> Result<Vec<GameState>, String> {
    let games = {
        let library = state.library.lock().unwrap();
        library.games.clone()
    };

    tauri::async_runtime::spawn_blocking(move || {
        let running = running_process_paths();
        games
            .iter()
            .map(|game| game_state(game, &running))
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

// ---------- Steam accounts ----------

fn is_steam_id_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('"') else {
        return false;
    };
    let Some(end) = rest.find('"') else {
        return false;
    };
    let id = &rest[..end];
    id.len() == 17 && id.bytes().all(|b| b.is_ascii_digit())
}

fn account_from_block(text: &str) -> Option<SteamAccount> {
    let account_name = extract_vdf_value(text, "AccountName")?;
    let persona_name =
        extract_vdf_value(text, "PersonaName").unwrap_or_else(|| account_name.clone());
    let saved_password = extract_vdf_value(text, "RememberPassword").is_some_and(|v| v == "1");
    let current = extract_vdf_value(text, "AutoLogin").is_some_and(|v| v == "1");
    let last_used = extract_vdf_value(text, "timestamp")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);

    Some(SteamAccount {
        account_name,
        persona_name,
        current,
        saved_password,
        last_used,
        steam_id: String::new(),
    })
}

fn parse_steam_accounts(content: &str) -> Vec<SteamAccount> {
    let mut accounts = Vec::new();
    let mut block: Option<String> = None;
    let mut steam_id: Option<String> = None;
    let mut in_block = false;
    let mut depth = 0;

    for line in content.lines() {
        let trimmed = line.trim();
        if !in_block {
            if is_steam_id_line(trimmed) {
                block = Some(String::new());
                steam_id = Some(trimmed.trim_matches('"').to_string());
                in_block = true;
                depth = 0;
            }
            continue;
        }

        match trimmed {
            "{" => depth += 1,
            "}" => {
                if depth <= 1 {
                    if let Some(text) = block.take() {
                        if let Some(mut account) = account_from_block(&text) {
                            account.steam_id = steam_id.take().unwrap_or_default();
                            accounts.push(account);
                        }
                    }
                    in_block = false;
                    depth = 0;
                } else {
                    depth -= 1;
                }
            }
            _ => {
                if depth >= 1 {
                    if let Some(text) = block.as_mut() {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
            }
        }
    }

    accounts
}

fn steam_reg_string(name: &str) -> Option<String> {
    let out = std::process::Command::new("reg")
        .args(["query", "HKCU\\Software\\Valve\\Steam", "/v", name])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pos) = line.find("REG_SZ") {
            let value = line[pos + 6..].trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn steam_reg_dword(key: &str, name: &str) -> Option<u64> {
    let out = std::process::Command::new("reg")
        .args(["query", key, "/v", name])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pos) = line.find("REG_DWORD") {
            let raw = line[pos + "REG_DWORD".len()..].trim();
            let hex = raw
                .strip_prefix("0x")
                .or_else(|| raw.strip_prefix("0X"))
                .unwrap_or(raw);
            if hex.is_empty() {
                return None;
            }
            if let Ok(value) = u64::from_str_radix(hex, 16) {
                return Some(value);
            }
        }
    }
    None
}

fn steam_auto_login_user() -> Option<String> {
    steam_reg_string("AutoLoginUser")
}

fn steam_active_account_id() -> Option<u64> {
    let value = steam_reg_dword("HKCU\\Software\\Valve\\Steam\\ActiveProcess", "ActiveUser")?;
    (value != 0).then_some(value)
}

fn steam_running_app_id() -> Option<u64> {
    let value = steam_reg_dword("HKCU\\Software\\Valve\\Steam", "RunningAppID")?;
    (value != 0).then_some(value)
}

fn steam_accounts() -> Vec<SteamAccount> {
    let Some(root) = cached_steam_root() else {
        return Vec::new();
    };
    let Ok(content) = fs::read_to_string(root.join("config").join("loginusers.vdf")) else {
        return Vec::new();
    };

    let mut accounts = parse_steam_accounts(&content);

    let mut current_by_active = false;
    if let Some(active_id) = steam_active_account_id() {
        if active_id != 0 {
            for account in &mut accounts {
                if let Ok(steam_id64) = account.steam_id.parse::<u64>() {
                    if steam_id64.saturating_sub(76561197960265728) == active_id {
                        account.current = true;
                        current_by_active = true;
                    }
                }
            }
        }
    }

    if !current_by_active {
        // Fall back to the last signed-in account, then to the most recently used.
        if let Some(auto_user) = steam_auto_login_user() {
            for account in &mut accounts {
                account.current = account.account_name.eq_ignore_ascii_case(&auto_user);
            }
        }
        if !accounts.iter().any(|account| account.current) {
            if let Some(latest) = accounts.iter().max_by_key(|account| account.last_used) {
                let name = latest.account_name.clone();
                for account in &mut accounts {
                    account.current = account.account_name == name;
                }
            }
        }
    }

    accounts.sort_by(|a, b| b.last_used.cmp(&a.last_used));
    accounts
}

#[tauri::command]
fn get_steam_accounts() -> Vec<SteamAccount> {
    steam_accounts()
}

fn steam_client_running() -> bool {
    use sysinfo::{ProcessesToUpdate, System};

    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    system.processes().values().any(|process| {
        let name = process.name().to_string_lossy();
        name.eq_ignore_ascii_case("steam.exe") || name.eq_ignore_ascii_case("steam")
    })
}

/// Any process running from a Steam library counts as a game. This is deliberately
/// conservative: the switcher must never be the reason a game is closed.
fn running_steam_game() -> Option<String> {
    let root = cached_steam_root()?;
    let running = running_process_paths();

    for library in steam_library_folders(&root) {
        let common = library.join("steamapps").join("common");
        for path in &running {
            if path_is_under(path, &common) {
                return path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string);
            }
        }
    }
    None
}

fn switch_steam_account_blocking(account: String) -> Result<(), String> {
    let account = account.trim().to_string();
    if account.is_empty() {
        return Err("Choose a Steam account first.".to_string());
    }

    let accounts = steam_accounts();
    let target = accounts
        .iter()
        .find(|entry| entry.account_name.eq_ignore_ascii_case(&account))
        .ok_or_else(|| "That account is not saved on this PC.".to_string())?
        .clone();

    if target.current && steam_client_running() {
        return Err("That Steam account is already signed in.".to_string());
    }

    let running = running_steam_game();
    if let Some(game) = running {
        return Err(format!(
            "{} is still running. Close it first — switching accounts won't close a running game.",
            game
        ));
    }
    if steam_running_app_id().is_some() {
        return Err(
            "A Steam game is still running. Close it first — switching accounts won't close a running game.".to_string(),
        );
    }

    let root = cached_steam_root().ok_or_else(|| "Steam is not installed.".to_string())?;
    let steam_exe = root.join("steam.exe");
    if !steam_exe.exists() {
        return Err("steam.exe was not found.".to_string());
    }

    if steam_client_running() {
        std::process::Command::new(&steam_exe)
            .arg("-shutdown")
            .spawn()
            .map_err(|e| format!("Could not close Steam: {e}"))?;

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            if !steam_client_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
        }
        if steam_client_running() {
            return Err("Steam did not close. Close it manually, then try again.".to_string());
        }
    }

    let mut command = std::process::Command::new(&steam_exe);
    command.arg("-login").arg(&target.account_name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
        .spawn()
        .map_err(|e| format!("Could not start Steam: {e}"))?;

    Ok(())
}

#[tauri::command]
async fn switch_steam_account(account: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || switch_steam_account_blocking(account))
        .await
        .map_err(|e| e.to_string())?
}

// ---------- commands ----------

#[tauri::command]
fn get_games(state: State<'_, AppState>) -> Vec<Game> {
    let lib = state.library.lock().unwrap();
    let mut games = lib.games.clone();
    if lib.settings.sort == "name" {
        games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    } else {
        games.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    }
    games
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    state.library.lock().unwrap().settings.clone()
}

#[tauri::command]
fn set_settings(state: State<'_, AppState>, settings: Settings) -> Result<(), String> {
    let mut lib = state.library.lock().unwrap();
    lib.settings = settings;
    save_library(&state.file_path, &lib)
}

#[tauri::command]
fn add_game(
    state: State<'_, AppState>,
    name: String,
    cover: Option<String>,
    launch: GameLaunch,
) -> Result<Game, String> {
    let game = Game {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        cover,
        hero: None,
        description: None,
        favorite: false,
        launch,
        created_at: now_ts(),
    };
    let mut lib = state.library.lock().unwrap();
    lib.games.push(game.clone());
    save_library(&state.file_path, &lib)?;
    Ok(game)
}

#[tauri::command]
fn update_game(
    state: State<'_, AppState>,
    id: String,
    name: String,
    cover: Option<String>,
    launch: GameLaunch,
) -> Result<Game, String> {
    let mut lib = state.library.lock().unwrap();
    let g = lib
        .games
        .iter_mut()
        .find(|g| g.id == id)
        .ok_or_else(|| "Game not found".to_string())?;
    g.name = name;
    g.cover = cover;
    g.launch = launch;
    let updated = g.clone();
    save_library(&state.file_path, &lib)?;
    Ok(updated)
}

#[tauri::command]
fn toggle_favorite(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    let mut lib = state.library.lock().unwrap();
    let favorite = {
        let g = lib
            .games
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or_else(|| "Game not found".to_string())?;
        g.favorite = !g.favorite;
        g.favorite
    };
    save_library(&state.file_path, &lib)?;
    Ok(favorite)
}

#[tauri::command]
fn delete_game(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let mut lib = state.library.lock().unwrap();
    let before = lib.games.len();
    lib.games.retain(|g| g.id != id);
    if lib.games.len() == before {
        return Err("Game not found".to_string());
    }
    save_library(&state.file_path, &lib)
}

#[tauri::command]
fn launch_game(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let game = {
        let lib = state.library.lock().unwrap();
        lib.games
            .iter()
            .find(|g| g.id == id)
            .cloned()
            .ok_or_else(|| "Game not found".to_string())?
    };
    match game.launch.source.as_str() {
        "steam" => {
            let appid = game
                .launch
                .steam_app_id
                .clone()
                .ok_or_else(|| "Missing Steam app id".to_string())?;
            let url = format!("steam://run/{}", appid);
            open::that(&url).map_err(|e| e.to_string())?;
        }
        "epic" => {
            let appname = game
                .launch
                .epic_app_name
                .clone()
                .ok_or_else(|| "Missing Epic app name".to_string())?;
            let url = format!(
                "com.epicgames.launcher://apps/{}?action=launch&silent=true",
                appname
            );
            open::that(&url).map_err(|e| e.to_string())?;
        }
        "direct" => {
            let path = game
                .launch
                .executable_path
                .clone()
                .ok_or_else(|| "Missing executable path".to_string())?;
            let mut cmd = std::process::Command::new(&path);
            if let Some(args) = &game.launch.launch_args {
                for a in args.split_whitespace() {
                    cmd.arg(a);
                }
            }
            cmd.spawn().map_err(|e| e.to_string())?;
        }
        other => return Err(format!("Unknown source: {}", other)),
    }
    Ok(())
}

#[tauri::command]
async fn pick_executable(app: AppHandle) -> Result<Option<String>, String> {
    let file = app
        .dialog()
        .file()
        .add_filter("Executable", &["exe"])
        .blocking_pick_file();
    Ok(file.map(|p| p.to_string()))
}

#[tauri::command]
async fn pick_image(app: AppHandle) -> Result<Option<String>, String> {
    let file = app
        .dialog()
        .file()
        .add_filter("Image", &["png", "jpg", "jpeg", "webp", "gif"])
        .blocking_pick_file();
    Ok(file.map(|p| p.to_string()))
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    let folder = app.dialog().file().blocking_pick_folder();
    Ok(folder.map(|p| p.to_string()))
}

#[tauri::command]
fn set_medal_clips_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    folder: String,
) -> Result<(), String> {
    let path = PathBuf::from(folder)
        .canonicalize()
        .map_err(|e| format!("Could not open the selected folder: {e}"))?;
    if !path.is_dir() {
        return Err("The selected Medal clips path is not a folder.".to_string());
    }
    let mut lib = state.library.lock().unwrap();
    app.asset_protocol_scope()
        .allow_directory(&path, true)
        .map_err(|e| e.to_string())?;
    lib.medal_clips_folder = Some(path.to_string_lossy().into_owned());
    save_library(&state.file_path, &lib)
}

fn medal_clip_game_name(root: &Path, clip_path: &Path) -> String {
    let relative_parent = clip_path
        .strip_prefix(root)
        .ok()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new(""));
    let folders: Vec<String> = relative_parent
        .components()
        .filter_map(|part| part.as_os_str().to_str().map(str::to_string))
        .collect();
    let game_folder_index = if folders
        .first()
        .map(|name| name.eq_ignore_ascii_case("clips"))
        .unwrap_or(false)
    {
        1
    } else {
        0
    };
    folders
        .get(game_folder_index)
        .cloned()
        .or_else(|| {
            root.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Other Clips".to_string())
}

fn collect_medal_clips(
    root: &Path,
    folder: &Path,
    clips: &mut Vec<MedalClip>,
    visited: &mut usize,
    depth: usize,
) {
    if *visited >= 20_000 || clips.len() >= 500 || depth > 12 {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        *visited += 1;
        if *visited >= 20_000 || clips.len() >= 500 {
            break;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_medal_clips(root, &path, clips, visited, depth + 1);
            continue;
        }
        if !file_type.is_file()
            || !matches!(
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str(),
                "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi"
            )
        {
            continue;
        }
        let modified_at = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or_default();
        clips.push(MedalClip {
            name: path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("Clip")
                .to_string(),
            path: path.to_string_lossy().into_owned(),
            game_name: medal_clip_game_name(root, &path),
            modified_at,
        });
    }
}

#[tauri::command]
async fn get_medal_clips(state: State<'_, AppState>) -> Result<MedalClipList, String> {
    let folder = state.library.lock().unwrap().medal_clips_folder.clone();
    let Some(folder) = folder else {
        return Ok(MedalClipList {
            folder: None,
            clips: Vec::new(),
        });
    };
    tauri::async_runtime::spawn_blocking(move || {
        let path = PathBuf::from(&folder);
        if !path.is_dir() {
            return Ok(MedalClipList {
                folder: Some(folder),
                clips: Vec::new(),
            });
        }
        let mut clips = Vec::new();
        let mut visited = 0;
        collect_medal_clips(&path, &path, &mut clips, &mut visited, 0);
        clips.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
        clips.truncate(60);
        Ok(MedalClipList {
            folder: Some(folder),
            clips,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn read_image_base64(path: String) -> Result<String, String> {
    let bytes = fs::read(&path).map_err(|e| e.to_string())?;
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let ext = path.rsplit('.').next().unwrap_or("png").to_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    };
    Ok(format!("data:{};base64,{}", mime, b64))
}

fn scan_platform_games_blocking(
    library: Arc<Mutex<Library>>,
    file_path: PathBuf,
) -> Result<ScanResult, String> {
    let mut result = ScanResult::default();
    let app_data = file_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let steam_root = find_steam_root();
    // Work on a snapshot so disk/network metadata lookups never hold the shared
    // library mutex and block navigation or other commands.
    let mut lib = library.lock().unwrap().clone();
    let initial_game_ids: HashSet<String> = lib.games.iter().map(|game| game.id.clone()).collect();

    // Steam
    if let Some(steam_root) = &steam_root {
        let folders = steam_library_folders(&steam_root);
        for libfolder in folders {
            let steamapps = libfolder.join("steamapps");
            if let Ok(entries) = fs::read_dir(&steamapps) {
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    if !fname.starts_with("appmanifest_") || !fname.ends_with(".acf") {
                        continue;
                    }
                    if let Ok(content) = fs::read_to_string(entry.path()) {
                        let appid = extract_vdf_value(&content, "appid");
                        let gname = extract_vdf_value(&content, "name");
                        let installdir = extract_vdf_value(&content, "installdir");
                        let stateflags = extract_vdf_value(&content, "StateFlags");
                        if let Some(sf) = &stateflags {
                            if let Ok(n) = sf.parse::<u32>() {
                                if n & 4 == 0 {
                                    continue;
                                }
                            }
                        }
                        if let Some(dir) = &installdir {
                            let full = libfolder.join("steamapps").join("common").join(dir);
                            if !full.exists() {
                                continue;
                            }
                        }
                        if let (Some(appid), Some(gname)) = (appid, gname) {
                            result.steam_found += 1;
                            let exists = lib.games.iter().any(|g| {
                                g.launch.source == "steam"
                                    && g.launch.steam_app_id.as_deref() == Some(appid.as_str())
                            });
                            if exists {
                                // retry cover download if missing
                                if let Some(g) = lib.games.iter_mut().find(|g| {
                                    g.launch.source == "steam"
                                        && g.launch.steam_app_id.as_deref() == Some(appid.as_str())
                                }) {
                                    try_fill_metadata(&app_data, Some(steam_root), g);
                                }
                            } else {
                                let cover = fetch_steam_cover(&app_data, &appid, Some(steam_root));
                                let hero = fetch_steam_hero(&app_data, &appid, Some(steam_root));
                                let description = fetch_steam_description(&appid);
                                let game = Game {
                                    id: uuid::Uuid::new_v4().to_string(),
                                    name: gname,
                                    cover,
                                    hero,
                                    description,
                                    favorite: false,
                                    launch: GameLaunch {
                                        source: "steam".to_string(),
                                        steam_app_id: Some(appid),
                                        epic_app_name: None,
                                        executable_path: None,
                                        launch_args: None,
                                    },
                                    created_at: now_ts(),
                                };
                                lib.games.push(game);
                                result.added += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // Epic
    let epic_dir = PathBuf::from("C:\\ProgramData\\Epic\\EpicGamesLauncher\\Data\\Manifests");
    if epic_dir.exists() {
        if let Ok(entries) = fs::read_dir(&epic_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().map(|e| e == "item").unwrap_or(false) {
                    if let Ok(content) = fs::read_to_string(&path) {
                        if let Ok(json) = serde_json::from_str::<Value>(&content) {
                            let app_name = json
                                .get("AppName")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            let display = json
                                .get("DisplayName")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            let install_loc = json.get("InstallLocation").and_then(|v| v.as_str());
                            if let (Some(app), Some(name)) = (app_name, display) {
                                let installed =
                                    install_loc.map(|p| Path::new(p).exists()).unwrap_or(true);
                                if !installed {
                                    continue;
                                }
                                result.epic_found += 1;
                                let exists = lib.games.iter().any(|g| {
                                    g.launch.source == "epic"
                                        && g.launch.epic_app_name.as_deref() == Some(app.as_str())
                                });
                                if exists {
                                    if let Some(g) = lib.games.iter_mut().find(|g| {
                                        g.launch.source == "epic"
                                            && g.launch.epic_app_name.as_deref()
                                                == Some(app.as_str())
                                    }) {
                                        try_fill_metadata(&app_data, steam_root.as_deref(), g);
                                    }
                                } else {
                                    let mut game = Game {
                                        id: uuid::Uuid::new_v4().to_string(),
                                        name,
                                        cover: None,
                                        hero: None,
                                        description: None,
                                        favorite: false,
                                        launch: GameLaunch {
                                            source: "epic".to_string(),
                                            steam_app_id: None,
                                            epic_app_name: Some(app),
                                            executable_path: None,
                                            launch_args: None,
                                        },
                                        created_at: now_ts(),
                                    };
                                    try_fill_metadata(&app_data, steam_root.as_deref(), &mut game);
                                    lib.games.push(game);
                                    result.added += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Final pass: retry missing covers/descriptions for all games (Steam via appid, others via Steam search).
    // Snapshot indices to avoid borrow issues.
    let indices: Vec<usize> = lib
        .games
        .iter()
        .enumerate()
        .filter(|(_, g)| needs_metadata(g))
        .map(|(i, _)| i)
        .collect();
    for i in indices {
        try_fill_metadata(&app_data, steam_root.as_deref(), &mut lib.games[i]);
    }

    merge_scanned_library(&library, &file_path, lib, &initial_game_ids)?;
    Ok(result)
}

#[tauri::command]
async fn scan_platform_games(state: State<'_, AppState>) -> Result<ScanResult, String> {
    let library = state.library.clone();
    let file_path = state.file_path.clone();
    tauri::async_runtime::spawn_blocking(move || scan_platform_games_blocking(library, file_path))
        .await
        .map_err(|e| e.to_string())?
}

fn scan_manual_game_folders_blocking(
    library: Arc<Mutex<Library>>,
    file_path: PathBuf,
) -> Result<ScanResult, String> {
    let app_data = file_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mut lib = library.lock().unwrap().clone();
    let initial_game_ids: HashSet<String> = lib.games.iter().map(|game| game.id.clone()).collect();
    let folders = lib.game_folders.clone();
    let mut result = ScanResult::default();
    for folder in &folders {
        let p = PathBuf::from(folder);
        if !p.exists() {
            continue;
        }
        let exes = scan_folder_for_exes(&p);
        for exe in exes {
            result.direct_found += 1;
            let norm = normalize_path(&exe.to_string_lossy());
            let exists = lib.games.iter().any(|g| {
                g.launch.source == "direct"
                    && g.launch
                        .executable_path
                        .as_deref()
                        .map(normalize_path)
                        .as_deref()
                        == Some(norm.as_str())
            });
            if exists {
                if let Some(g) = lib.games.iter_mut().find(|g| {
                    g.launch.source == "direct"
                        && g.launch
                            .executable_path
                            .as_deref()
                            .map(normalize_path)
                            .as_deref()
                            == Some(norm.as_str())
                }) {
                    try_fill_metadata(&app_data, find_steam_root().as_deref(), g);
                }
            } else {
                let name = exe
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Game".to_string());
                let mut game = Game {
                    id: uuid::Uuid::new_v4().to_string(),
                    name,
                    cover: None,
                    hero: None,
                    description: None,
                    favorite: false,
                    launch: GameLaunch {
                        source: "direct".to_string(),
                        steam_app_id: None,
                        epic_app_name: None,
                        executable_path: Some(exe.to_string_lossy().to_string()),
                        launch_args: None,
                    },
                    created_at: now_ts(),
                };
                try_fill_metadata(&app_data, find_steam_root().as_deref(), &mut game);
                lib.games.push(game);
                result.added += 1;
            }
        }
    }
    merge_scanned_library(&library, &file_path, lib, &initial_game_ids)?;
    Ok(result)
}

#[tauri::command]
async fn scan_manual_game_folders(state: State<'_, AppState>) -> Result<ScanResult, String> {
    let library = state.library.clone();
    let file_path = state.file_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        scan_manual_game_folders_blocking(library, file_path)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn refresh_missing_covers_blocking(
    library: Arc<Mutex<Library>>,
    file_path: PathBuf,
) -> Result<usize, String> {
    let app_data = file_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mut lib = library.lock().unwrap();
    let indices: Vec<usize> = lib
        .games
        .iter()
        .enumerate()
        .filter(|(_, g)| needs_metadata(g))
        .map(|(i, _)| i)
        .collect();
    let mut filled = 0usize;
    for i in indices {
        let had_cover = !cover_missing(&lib.games[i]);
        let had_hero = !hero_missing(&lib.games[i]);
        let had_description = !lib.games[i]
            .description
            .as_deref()
            .map(|d| d.trim().is_empty())
            .unwrap_or(true);
        try_fill_metadata(&app_data, find_steam_root().as_deref(), &mut lib.games[i]);
        let has_cover = !cover_missing(&lib.games[i]);
        let has_hero = !hero_missing(&lib.games[i]);
        let has_description = lib.games[i]
            .description
            .as_deref()
            .map(|d| !d.trim().is_empty())
            .unwrap_or(false);
        if (!had_cover && has_cover)
            || (!had_hero && has_hero)
            || (!had_description && has_description)
        {
            filled += 1;
        }
    }
    save_library(&file_path, &lib)?;
    Ok(filled)
}

#[tauri::command]
async fn refresh_missing_covers(state: State<'_, AppState>) -> Result<usize, String> {
    let library = state.library.clone();
    let file_path = state.file_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        refresh_missing_covers_blocking(library, file_path)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn scan_folder_candidates(path: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = PathBuf::from(&path);
        if !p.exists() {
            return Err("Folder not found".to_string());
        }
        let exes = scan_folder_for_exes(&p);
        Ok(exes
            .into_iter()
            .map(|x| x.to_string_lossy().to_string())
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn add_game_folder(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let mut lib = state.library.lock().unwrap();
    if !lib
        .game_folders
        .iter()
        .any(|f| f.eq_ignore_ascii_case(&path))
    {
        lib.game_folders.push(path);
    }
    save_library(&state.file_path, &lib)
}

#[tauri::command]
fn get_game_folders(state: State<'_, AppState>) -> Vec<String> {
    state.library.lock().unwrap().game_folders.clone()
}

#[tauri::command]
fn remove_game_folder(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let mut lib = state.library.lock().unwrap();
    lib.game_folders.retain(|f| !f.eq_ignore_ascii_case(&path));
    save_library(&state.file_path, &lib)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .expect("failed to resolve app data dir");
            let file_path = data_dir.join("library.json");
            let library = load_library(&file_path);
            if let Some(folder) = library.medal_clips_folder.as_deref() {
                let path = PathBuf::from(folder);
                if path.is_dir() {
                    app.asset_protocol_scope().allow_directory(path, true)?;
                }
            }
            app.manage(AppState {
                library: Arc::new(Mutex::new(library)),
                file_path,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_games,
            get_game_states,
            get_steam_accounts,
            switch_steam_account,
            get_settings,
            set_settings,
            add_game,
            update_game,
            toggle_favorite,
            delete_game,
            launch_game,
            pick_executable,
            pick_image,
            pick_folder,
            set_medal_clips_folder,
            get_medal_clips,
            read_image_base64,
            scan_platform_games,
            scan_manual_game_folders,
            refresh_missing_covers,
            scan_folder_candidates,
            add_game_folder,
            get_game_folders,
            remove_game_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_update_flags_are_classified() {
        assert_eq!(steam_update_state(4), "none"); // FullyInstalled
        assert_eq!(steam_update_state(2), "required"); // UpdateRequired
        assert_eq!(steam_update_state(518), "required"); // Required + Paused + Installed
        assert_eq!(steam_update_state(38), "required"); // Required + Missing + Installed
        assert_eq!(steam_update_state(512), "required"); // Paused alone
        assert_eq!(steam_update_state(256), "updating"); // UpdateRunning
        assert_eq!(steam_update_state(16_384), "updating"); // Validating
        assert_eq!(steam_update_state(4 | 256), "updating"); // installed + running
    }

    #[test]
    fn install_dir_matching_is_case_insensitive_and_boundary_safe() {
        let root = Path::new(r"E:\SteamLibrary\steamapps\common\Rob Run");
        assert!(path_is_under(
            Path::new(r"e:\steamlibrary\steamapps\common\rob run\game.exe"),
            root
        ));
        assert!(path_is_under(root, root));
        assert!(!path_is_under(
            Path::new(r"E:\SteamLibrary\steamapps\common\Rob Run 2\game.exe"),
            root
        ));
        assert!(!path_is_under(Path::new(r"E:\Other\game.exe"), root));
    }

    #[test]
    fn direct_games_match_on_full_executable_path() {
        let game = Game {
            id: "test".into(),
            name: "Test".into(),
            cover: None,
            hero: None,
            description: None,
            favorite: false,
            launch: GameLaunch {
                source: "direct".into(),
                steam_app_id: None,
                epic_app_name: None,
                executable_path: Some(r"C:\Windows\System32\notepad.exe".into()),
                launch_args: None,
            },
            created_at: 0,
        };

        let running = vec![PathBuf::from(r"c:\windows\system32\NOTEPAD.EXE")];
        let state = game_state(&game, &running);
        assert!(state.running);
        assert_eq!(state.update, "none");

        let stopped = game_state(&game, &[]);
        assert!(!stopped.running);
    }

    #[test]
    fn parses_saved_steam_accounts() {
        let content = r#"
"users"
{
    "76561198000000001"
    {
        "AccountName"       "alpha"
        "PersonaName"       "Alpha"
        "RememberPassword"  "1"
        "AutoLogin"         "0"
        "timestamp"         "100"
    }
    "76561198000000002"
    {
        "AccountName"       "beta"
        "PersonaName"       "Beta"
        "RememberPassword"  "0"
        "AutoLogin"         "1"
        "timestamp"         "200"
    }
}
"#;

        let accounts = parse_steam_accounts(content);
        assert_eq!(accounts.len(), 2);

        let alpha = accounts
            .iter()
            .find(|a| a.account_name == "alpha")
            .expect("alpha");
        assert_eq!(alpha.persona_name, "Alpha");
        assert!(alpha.saved_password);
        assert!(!alpha.current);
        assert_eq!(alpha.last_used, 100);
        assert_eq!(alpha.steam_id, "76561198000000001");

        let beta = accounts
            .iter()
            .find(|a| a.account_name == "beta")
            .expect("beta");
        assert!(!beta.saved_password);
        assert!(beta.current);
        assert_eq!(beta.last_used, 200);
        assert_eq!(beta.steam_id, "76561198000000002");

        assert!(is_steam_id_line(r#""76561198000000001""#));
        assert!(!is_steam_id_line(r#""users""#));
    }
}
