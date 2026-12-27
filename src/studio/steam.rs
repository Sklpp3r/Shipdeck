//! Public Steam store data. Read-only, no key, no account; nothing of the user's is sent.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::{app, i18n, net};

const API: &str = "https://api.steampowered.com";
const STORE: &str = "https://store.steampowered.com";
const IMAGES: &str = "https://shared.fastly.steamstatic.com/store_item_assets/";
const ICONS: &str = "https://shared.fastly.steamstatic.com/community_assets/images/apps";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Game {
    pub app_id: u32,
    pub name: String,
    pub tags: Vec<u32>,
    pub review: String,
    pub review_score: u32,
    pub price: String,
    pub old_price: String,
    pub discount: u32,
    /// Unix time, 0 when unknown.
    pub released: i64,
    pub release_text: String,
    pub description: String,
    pub windows: bool,
    pub mac: bool,
    pub linux: bool,
    pub header: String,
    pub small: String,
    pub main: String,
    pub vertical: String,
    pub library: String,
    pub hero: String,
    pub background: String,
    pub icon: String,
}

fn cache_dir() -> PathBuf {
    app::data_dir().join("studio").join("cache")
}

fn cache_file(url: &str) -> PathBuf {
    let hash: String = Sha256::digest(url).iter().take(16).map(|b| format!("{b:02x}")).collect();
    cache_dir().join(hash)
}

/// Fetch through the disk cache.
pub fn fetch_image(url: &str) -> Result<Vec<u8>> {
    let path = cache_file(url);
    if let Ok(bytes) = std::fs::read(&path) {
        return Ok(bytes);
    }
    let bytes = net::get(url, 30, 40 << 20)?;
    let _ = app::write_atomic(&path, &bytes);
    Ok(bytes)
}

/// Forget pictures nobody looked at for a month.
pub fn trim_cache() {
    for file in std::fs::read_dir(cache_dir()).into_iter().flatten().flatten() {
        let old = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if old.is_some_and(|age| age > Duration::from_secs(30 * 24 * 3600)) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

fn language() -> &'static str {
    if i18n::is_turkish() { "turkish" } else { "english" }
}

/// Tag id and name, in Steam's own order of popularity.
pub fn tags() -> Result<Vec<(u32, String)>> {
    let url = format!("{STORE}/tagdata/populartags/{}", language());
    let path = cache_file(&url);
    let fresh = path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    let bytes = match fresh {
        Some(age) if age < Duration::from_secs(7 * 24 * 3600) => std::fs::read(&path)?,
        _ => match net::get(&url, 20, 4 << 20) {
            Ok(bytes) => {
                let _ = app::write_atomic(&path, &bytes);
                bytes
            }
            Err(e) => std::fs::read(&path).map_err(|_| e)?,
        },
    };
    let list: Vec<Value> = serde_json::from_slice(&bytes).context("Steam sent an unreadable tag list")?;
    Ok(list.iter().filter_map(|t| Some((t["tagid"].as_u64()? as u32, t["name"].as_str()?.to_string()))).collect())
}

fn wanted() -> Value {
    json!({
        "include_assets": true, "include_release": true, "include_platforms": true, "include_tag_count": 20,
        "include_reviews": true, "include_basic_info": true,
    })
}

fn context() -> Value {
    json!({ "language": language(), "country_code": "US" })
}

fn call(method: &str, input: Value) -> Result<Vec<Game>> {
    let body = net::get_with(&format!("{API}/{method}/v1/"), &[("input_json", &input.to_string())], 25, 32 << 20)?;
    let json: Value = serde_json::from_slice(&body).context("Steam sent an unreadable answer")?;
    Ok(json["response"]["store_items"].as_array().into_iter().flatten().filter_map(read_game).collect())
}

fn read_game(item: &Value) -> Option<Game> {
    let app_id = item["appid"].as_u64()? as u32;
    let assets = &item["assets"];
    let format = assets["asset_url_format"].as_str().unwrap_or_default();
    let url = |key: &str| match assets[key].as_str() {
        Some(file) if !format.is_empty() => format!("{IMAGES}{}", format.replace("${FILENAME}", file)),
        _ => String::new(),
    };
    let first = |keys: &[&str]| keys.iter().map(|k| url(k)).find(|u| !u.is_empty()).unwrap_or_default();
    let offer = &item["best_purchase_option"];
    let release = &item["release"];
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let reviews = &item["reviews"]["summary_filtered"];
    let icon = match assets["community_icon"].as_str() {
        Some(hash) => format!("{ICONS}/{app_id}/{hash}.jpg"),
        None => String::new(),
    };
    Some(Game {
        app_id,
        name: item["name"].as_str()?.to_string(),
        tags: item["tags"].as_array().into_iter().flatten().filter_map(|t| t["tagid"].as_u64().map(|id| id as u32)).collect(),
        review: text(&reviews["review_score_label"]),
        review_score: reviews["review_score"].as_u64().unwrap_or(0) as u32,
        price: if item["is_free"].as_bool() == Some(true) { crate::t!("Free") } else { text(&offer["formatted_final_price"]) },
        old_price: text(&offer["formatted_original_price"]),
        discount: offer["discount_pct"].as_u64().unwrap_or(0) as u32,
        released: release["steam_release_date"].as_i64().unwrap_or(0),
        release_text: text(&release["custom_release_date_message"]),
        description: text(&item["basic_info"]["short_description"]),
        windows: item["platforms"]["windows"].as_bool().unwrap_or(false),
        mac: item["platforms"]["mac"].as_bool().unwrap_or(false),
        linux: item["platforms"]["steamos_linux"].as_bool().unwrap_or(false),
        header: first(&["header", "header_2x"]),
        small: first(&["small_capsule", "small_capsule_2x"]),
        main: first(&["main_capsule", "main_capsule_2x"]),
        vertical: first(&["hero_capsule_2x", "hero_capsule"]),
        library: first(&["library_capsule_2x", "library_capsule"]),
        hero: first(&["library_hero_2x", "library_hero"]),
        background: first(&["raw_page_background", "page_background"]),
        icon,
    })
}

pub fn games(ids: &[u32]) -> Result<Vec<Game>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Value> = ids.iter().map(|id| json!({ "appid": id })).collect();
    call("IStoreBrowseService/GetItems", json!({ "ids": ids, "context": context(), "data_request": wanted() }))
}

pub fn game(app_id: u32) -> Result<Game> {
    games(&[app_id])?.into_iter().next().context(crate::t!("Steam has no public page for this App ID."))
}

/// Popular games that carry every one of `tags`.
pub fn popular(tags: &[u32], start: u32, count: u32) -> Result<Vec<Game>> {
    let must: Vec<Value> = tags.iter().map(|id| json!({ "tagids": [id.to_string()] })).collect();
    call(
        "IStoreQueryService/Query",
        json!({
            "query": {
                "start": start, "count": count, "sort": 11,
                "filters": { "released_only": true, "type_filters": { "include_games": true }, "tagids_must_match": must },
            },
            "context": context(), "data_request": wanted(),
        }),
    )
}

fn ids_in(page: &str) -> Vec<u32> {
    let mut ids = Vec::new();
    for part in page.split("data-ds-appid=").skip(1) {
        let digits: String = part.trim_start_matches(['\\', '"']).chars().take_while(char::is_ascii_digit).collect();
        if let Ok(id) = digits.parse()
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

fn in_order(ids: &[u32]) -> Result<Vec<Game>> {
    let mut found: HashMap<u32, Game> = games(ids)?.into_iter().map(|g| (g.app_id, g)).collect();
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

pub fn more_like(app_id: u32) -> Result<Vec<Game>> {
    let page = net::get(&format!("{STORE}/recommended/morelike/app/{app_id}/"), 25, 8 << 20)?;
    let mut ids = ids_in(&String::from_utf8_lossy(&page));
    ids.retain(|id| *id != app_id);
    ids.truncate(50);
    in_order(&ids)
}

pub fn search(term: &str) -> Result<Vec<Game>> {
    let query = [("term", term), ("start", "0"), ("count", "50"), ("infinite", "1"), ("category1", "998")];
    let page = net::get_with(&format!("{STORE}/search/results/"), &query, 25, 8 << 20)?;
    in_order(&ids_in(&String::from_utf8_lossy(&page)))
}

/// Accepts a store link, a bare App ID or anything with /app/<id> in it.
pub fn parse_app_id(text: &str) -> Result<u32> {
    let text = text.trim();
    let digits = |t: &str| t.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok();
    let id = match text.split_once("/app/") {
        Some((_, rest)) => digits(rest),
        None if text.chars().all(|c| c.is_ascii_digit()) => digits(text),
        None => None,
    };
    match id {
        Some(id) if id > 0 => Ok(id),
        _ => bail!(crate::t!("Paste a Steam store link or an App ID.")),
    }
}

/// The live images of a game, as slot key and picture. Missing ones are skipped.
pub fn live_images(game: &Game, bundle: bool) -> Vec<(&'static str, Vec<u8>)> {
    let logo = format!("{IMAGES}steam/apps/{}/logo.png", game.app_id);
    let list: &[(&'static str, &str)] = if bundle {
        &[
            ("b-header", &game.header),
            ("b-main", &game.main),
            ("b-vertical", &game.vertical),
            ("b-small", &game.small),
            ("b-background", &game.background),
        ]
    } else {
        &[
            ("header", &game.header),
            ("small", &game.small),
            ("main", &game.main),
            ("vertical", &game.vertical),
            ("background", &game.background),
            ("library", &game.library),
            ("hero", &game.hero),
            ("logo", &logo),
        ]
    };
    std::thread::scope(|scope| {
        let jobs: Vec<_> = list
            .iter()
            .filter(|(_, url)| !url.is_empty())
            .map(|(key, url)| scope.spawn(move || fetch_image(url).ok().map(|bytes| (*key, bytes))))
            .collect();
        jobs.into_iter().filter_map(|job| job.join().ok().flatten()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ids() {
        assert_eq!(parse_app_id("https://store.steampowered.com/app/268910/Cuphead/?l=x").unwrap(), 268910);
        assert_eq!(parse_app_id(" 480 ").unwrap(), 480);
        for bad in ["", "0", "cuphead", "https://store.steampowered.com/", "12a"] {
            assert!(parse_app_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn finds_ids_in_html_and_escaped_html() {
        assert_eq!(ids_in(r#"<a data-ds-appid="10"> data-ds-appid=\"20\" data-ds-appid="10""#), [10, 20]);
    }

    /// Talks to Steam: cargo test -- --ignored
    #[test]
    #[ignore]
    fn live_steam() {
        let game = game(268910).unwrap();
        assert_eq!(game.name, "Cuphead");
        assert!(!game.tags.is_empty() && !game.price.is_empty() && game.review_score > 5);
        let images = live_images(&game, false);
        assert!(images.len() >= 7, "{:?}", images.iter().map(|i| i.0).collect::<Vec<_>>());
        assert!(tags().unwrap().len() > 300);
        assert!(more_like(268910).unwrap().len() > 5);
        assert!(search("cup").unwrap().len() > 5);
        assert!(popular(&[1625, 492], 0, 20).unwrap().len() >= 10);
    }
}
