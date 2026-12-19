//! Built-in tracker and ad blocking, compiled into WebKit's native content
//! rule list: requests are dropped inside the engine before they are made.
//!
//! This is a curated list of the most common third-party ad and tracking
//! hosts, not a full filter list. Add more hosts (one per line) to
//! `blocklist.txt` in the data folder.

const HOSTS: &[&str] = &[
    // Google ads and analytics
    "doubleclick.net", "googlesyndication.com", "googleadservices.com", "google-analytics.com",
    "googletagmanager.com", "googletagservices.com", "adservice.google.com", "2mdn.net",
    "app-measurement.com",
    // Meta, X, LinkedIn, TikTok, Snap, Pinterest, Reddit pixels
    "connect.facebook.net", "pixel.facebook.com", "analytics.twitter.com", "ads-twitter.com",
    "ads.linkedin.com", "px.ads.linkedin.com", "snap.licdn.com", "analytics.tiktok.com",
    "sc-static.net", "tr.snapchat.com", "ct.pinterest.com", "alb.reddit.com",
    // Amazon, Microsoft, Yahoo
    "amazon-adsystem.com", "bat.bing.com", "clarity.ms", "ads.yahoo.com", "analytics.yahoo.com",
    // Ad exchanges and networks
    "adnxs.com", "rubiconproject.com", "pubmatic.com", "openx.net", "criteo.com", "criteo.net",
    "casalemedia.com", "indexww.com", "adsrvr.org", "taboola.com", "outbrain.com", "smartadserver.com",
    "3lift.com", "sharethrough.com", "teads.tv", "media.net", "bidswitch.net", "contextweb.com",
    "advertising.com", "adform.net", "yieldmo.com", "gumgum.com", "33across.com", "sonobi.com",
    "lijit.com", "spotxchange.com", "moatads.com", "adsafeprotected.com", "doubleverify.com",
    "serving-sys.com", "zedo.com", "revcontent.com", "mgid.com", "adroll.com", "adcolony.com",
    "applovin.com", "unityads.unity3d.com", "inmobi.com", "smaato.net", "tapad.com",
    // Analytics, session recording, data brokers
    "scorecardresearch.com", "quantserve.com", "quantcount.com", "chartbeat.com", "chartbeat.net",
    "hotjar.com", "fullstory.com", "mouseflow.com", "crazyegg.com", "luckyorange.com",
    "mixpanel.com", "segment.io", "segment.com", "amplitude.com", "heap.io", "heapanalytics.com",
    "newrelic.com", "nr-data.net", "optimizely.com", "branch.io", "appsflyer.com", "adjust.com",
    "kochava.com", "bluekai.com", "krxd.net", "demdex.net", "omtrdc.net", "everesttech.net",
    "rlcdn.com", "liveramp.com", "agkn.com", "exelator.com", "crwdcntrl.net", "mathtag.com",
    "turn.com", "bounceexchange.com", "parsely.com", "permutive.com", "onetrust.com",
    "cookielaw.org", "trustarc.com", "zemanta.com", "yandex.ru/metrika", "mc.yandex.ru",
    "statcounter.com", "histats.com", "addthis.com", "sharethis.com", "disqusads.com",
];

fn escape(host: &str) -> String {
    host.replace('.', "\\\\.")
}

/// WebKit content-blocker JSON for the built-in hosts plus `extra`.
pub fn rules(extra: &[String]) -> String {
    let mut out = String::from("[");
    let hosts = HOSTS.iter().map(|h| h.to_string()).chain(extra.iter().cloned());
    for (i, host) in hosts.enumerate() {
        if i > 0 {
            out.push(',');
        }
        // Third-party only, so visiting one of these sites directly works.
        out.push_str(&format!(
            r#"{{"trigger":{{"url-filter":"^https?://([^/:]+\\.)?{}","load-type":["third-party"]}},"action":{{"type":"block"}}}}"#,
            escape(&host)
        ));
    }
    out.push(']');
    out
}

/// Hosts from `blocklist.txt`: one per line, `#` starts a comment.
pub fn extra_hosts(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("blocklist.txt"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || ".-/_".contains(c)))
        .collect()
}

/// Changes whenever the rules change, so WebKit recompiles only then.
pub fn identifier(json: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in json.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("dim-block-{h:016x}")
}

pub fn host_count(extra: &[String]) -> usize {
    HOSTS.len() + extra.len()
}

// ---- full filter lists ---------------------------------------------------
//
// EasyList and EasyPrivacy are downloaded into the data folder, converted to
// WebKit's rule format with Brave's adblock library, and compiled by WebKit.
// The curated hosts above only cover the gap until that has happened once.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
];
/// Refresh the lists this often.
const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 3600);
/// WebKit refuses rule lists above 150,000 rules.
const MAX_RULES: usize = 140_000;

pub struct Chunk {
    pub id: String,
    pub json: String,
    pub rules: usize,
}

fn filters_dir(dir: &Path) -> PathBuf {
    dir.join("filters")
}

/// Identifiers of the rule lists WebKit compiled last time.
pub fn active_ids(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(filters_dir(dir).join("active.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .filter(|l| l.starts_with("dim-full-"))
        .collect()
}

pub fn set_active_ids(dir: &Path, ids: &[String]) {
    let _ = std::fs::write(filters_dir(dir).join("active.txt"), ids.join("\n"));
}

/// True when a list is missing or old enough to fetch again.
pub fn stale(dir: &Path) -> bool {
    LISTS.iter().any(|(name, _)| {
        std::fs::metadata(filters_dir(dir).join(name))
            .and_then(|m| m.modified())
            .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() > MAX_AGE)
            .unwrap_or(true)
    })
}

fn download(url: &str, to: &Path) -> bool {
    let tmp = to.with_extension("part");
    let ok = std::process::Command::new("/usr/bin/curl")
        .args(["-fsSL", "--max-time", "90", "--compressed", "-o"])
        .arg(&tmp)
        .arg(url)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    // A real list starts with an "[Adblock Plus ...]" header.
    let valid = ok && std::fs::read(&tmp).map(|b| b.starts_with(b"[Adblock") && b.len() > 10_000).unwrap_or(false);
    if valid {
        std::fs::rename(&tmp, to).is_ok()
    } else {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}

/// Download what is stale, then convert. Runs on a background thread.
/// `None` when no list is available (offline on first run).
pub fn build_full(dir: &Path) -> Option<Vec<Chunk>> {
    use adblock::content_blocking::CbType;
    use adblock::lists::{FilterSet, ParseOptions};

    let fdir = filters_dir(dir);
    let _ = std::fs::create_dir_all(&fdir);
    let fetch = stale(dir);
    let mut set = FilterSet::new(true);
    let mut any = false;
    for (name, url) in LISTS {
        let path = fdir.join(name);
        if fetch {
            download(url, &path);
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            set.add_filter_list(text, ParseOptions::default());
            any = true;
        }
    }
    if !any {
        return None;
    }
    let (rules, _skipped) = set.into_content_blocking().ok()?;
    // Exceptions only undo blocks from the same list, so every chunk
    // carries all of them at its end.
    let (exceptions, blocks): (Vec<_>, Vec<_>) = rules.into_iter().partition(|r| r.action.typ == CbType::IgnorePreviousRules);
    let room = MAX_RULES.saturating_sub(exceptions.len()).max(10_000);
    let mut chunks = Vec::new();
    for (i, part) in blocks.chunks(room).enumerate() {
        let mut all: Vec<_> = part.to_vec();
        all.extend(exceptions.iter().cloned());
        let json = serde_json::to_string(&all).ok()?;
        let id = identifier(&json).replace("dim-block-", "dim-full-") + &format!("-{i}");
        chunks.push(Chunk { id, rules: all.len(), json });
    }
    Some(chunks)
}
