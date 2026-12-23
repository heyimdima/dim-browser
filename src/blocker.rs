//! Built-in tracker and ad blocking, compiled into WebKit's native content
//! rule list: requests are dropped inside the engine before they are made.
//!
//! `HOSTS` is a curated list of the most common third-party ad and tracking
//! hosts. It covers the gap until the full filter lists (below) have been
//! downloaded and compiled once. Hosts in `blocklist.txt` in the data folder
//! (one per line) are always blocked as well.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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

/// A rule for each host. Third-party only, so visiting one of these sites
/// directly works.
fn rules<'a>(hosts: impl Iterator<Item = &'a str>) -> String {
    let rules: Vec<String> = hosts
        .map(|host| {
            // The host ends where it ends: a port or the path follows. The
            // path of an entry that has one may go on.
            let (host, path) = host.split_once('/').unwrap_or((host, ""));
            let [host, path] = [host, path].map(|t| t.replace('.', r"\\."));
            // Any scheme: web sockets (wss) too.
            format!(r#"{{"trigger":{{"url-filter":"^[a-z]+://([^/:]+\\.)?{host}(:[0-9]+)?/{path}","load-type":["third-party"]}},"action":{{"type":"block"}}}}"#)
        })
        .collect();
    format!("[{}]", rules.join(","))
}

/// WebKit content-blocker JSON for the built-in hosts.
pub fn built_in() -> String {
    rules(HOSTS.iter().copied())
}

/// The same for the hosts in `blocklist.txt`, if there are any.
pub fn own(dir: &Path) -> Option<String> {
    let text = std::fs::read(dir.join("blocklist.txt")).ok()?;
    let hosts = own_hosts(&String::from_utf8_lossy(&text));
    (!hosts.is_empty()).then(|| rules(hosts.iter().map(String::as_str)))
}

/// One host per line, `#` starts a comment. A whole address, `*.host`,
/// `||host^` and `0.0.0.0 host`, as other blockers write them, work too.
fn own_hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = text
        .lines()
        .filter_map(|l| l.split('#').next()?.split_whitespace().last())
        .map(|l| l.rsplit("://").next().unwrap_or("").trim_start_matches(['|', '*', '.']).trim_end_matches(['^', '/', '.']).to_ascii_lowercase())
        // One rule WebKit does not understand would lose them all.
        .filter(|l| l.contains('.') && l.chars().all(|c| c.is_ascii_alphanumeric() || ".-/_".contains(c)))
        .collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

/// Changes whenever the rules change, so WebKit recompiles only then.
pub fn identifier(json: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in json.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("dim-block-{h:016x}")
}

// ---- full filter lists ---------------------------------------------------
//
// EasyList and EasyPrivacy are downloaded into the data folder, converted to
// WebKit's rule format with Brave's adblock library, and compiled by WebKit.

const LISTS: [&str; 2] = ["easylist.txt", "easyprivacy.txt"];
const FROM: &str = "https://easylist.to/easylist";
/// Refresh the lists this often.
const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 3600);
/// Look this often whether they are that old.
pub const LOOK_EVERY: Duration = Duration::from_secs(3600);
/// WebKit refuses rule lists above 150,000 rules.
const MAX_RULES: usize = 140_000;

pub struct Chunk {
    pub id: String,
    pub json: String,
    pub rules: usize,
}

/// What came of refreshing the lists.
pub struct Built {
    /// Rules to compile; none if those in force are still right.
    pub chunks: Vec<Chunk>,
    /// Every list is there and recent. If not, it is worth trying again.
    pub complete: bool,
}

/// How long to wait after this many failures in a row: a minute, then four
/// times longer each time, up to four hours.
pub fn retry_after(failures: u32) -> Duration {
    Duration::from_secs((60 * 4u64.pow(failures.saturating_sub(1).min(4))).min(4 * 3600))
}

fn filters_dir(dir: &Path) -> PathBuf {
    dir.join("filters")
}

/// How the names of the full lists start. Another number whenever `convert`
/// makes other rules of the same lists: then nobody keeps the old ones.
const FULL: &str = "dim-full2-";

/// Whether these lists were made by this version of `convert`.
pub fn current(ids: &[String]) -> bool {
    ids.iter().all(|id| id.starts_with(FULL))
}

/// Identifiers of the rule lists WebKit compiled last time.
pub fn active_ids(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(filters_dir(dir).join("active.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .filter(|l| l.starts_with("dim-full"))
        .collect()
}

pub fn set_active_ids(dir: &Path, ids: &[String]) {
    let _ = std::fs::write(filters_dir(dir).join("active.txt"), ids.join("\n"));
}

/// A real list starts with an "[Adblock Plus ...]" header; an error page, or
/// the sign-in page of a network, does not.
fn is_list(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 8];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == *b"[Adblock"
}

/// A list that is missing, damaged or old enough to fetch again.
fn old(path: &Path) -> bool {
    let age = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
    // No age: it is not there, or from the future (the clock was set back).
    age.is_none_or(|a| a > MAX_AGE) || !is_list(path)
}

pub fn stale(dir: &Path) -> bool {
    LISTS.iter().any(|name| old(&filters_dir(dir).join(name)))
}

/// Where the lists are fetched from; tests name a place of their own.
fn source() -> String {
    std::env::var("DIM_FILTER_LISTS").ok().filter(|v| v.contains("://")).unwrap_or_else(|| FROM.into())
}

fn download(url: &str, to: &Path) -> bool {
    let tmp = to.with_extension("part");
    let ok = std::process::Command::new("/usr/bin/curl")
        .args(["-fsSL", "--max-time", "90", "--max-filesize", "50000000", "--proto-redir", "=https", "--compressed", "-o"])
        .arg(&tmp)
        .arg(url)
        .status()
        .is_ok_and(|s| s.success());
    let whole = ok && is_list(&tmp) && std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 10_000);
    if whole && std::fs::rename(&tmp, to).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&tmp);
    false
}

/// Download the lists that are old, then convert all of them. With nothing
/// new there is nothing to convert if the rules made from them are in force
/// already (`have`). Runs on a background thread.
pub fn build_full(dir: &Path, have: bool) -> Built {
    let fdir = filters_dir(dir);
    let _ = std::fs::create_dir_all(&fdir);
    let (mut complete, mut news, from) = (true, false, source());
    for name in LISTS {
        let path = fdir.join(name);
        if old(&path) {
            let got = download(&format!("{from}/{name}"), &path);
            complete &= got;
            news |= got;
        }
    }
    let chunks = if news || !have { convert(&fdir) } else { Some(Vec::new()) };
    Built { complete: complete && chunks.is_some(), chunks: chunks.unwrap_or_default() }
}

/// The lists on disk as WebKit's rules. `None` when no list can be used.
fn convert(fdir: &Path) -> Option<Vec<Chunk>> {
    use adblock::content_blocking::CbType;
    use adblock::lists::{FilterSet, ParseOptions};

    // The library drops the "^" at the end of a pattern. So the lines that
    // have one are converted apart from the rest, and get it back below.
    let mut texts = [String::new(), String::new()];
    for path in LISTS.map(|name| fdir.join(name)).into_iter().filter(|p| is_list(p)) {
        let text = std::fs::read(&path).ok()?;
        for line in String::from_utf8_lossy(&text).lines().filter(|l| !l.starts_with('[')) {
            let text = &mut texts[usize::from(ends_at_separator(line))];
            text.push_str(line);
            text.push('\n');
        }
    }
    let mut rules = Vec::new();
    for (i, text) in texts.into_iter().enumerate() {
        let mut set = FilterSet::new(true);
        set.add_filter_list(text, ParseOptions::default());
        for rule in set.into_content_blocking().ok()?.0 {
            rules.extend(separated(rule, i == 1));
        }
    }
    // Exceptions only undo blocks from the same list, so every chunk
    // carries all of them at its end.
    let (exceptions, blocks): (Vec<_>, Vec<_>) = rules.iter().partition(|r| r.action.typ == CbType::IgnorePreviousRules);
    if blocks.is_empty() {
        return None;
    }
    let written = |rules: Vec<_>| rules.into_iter().map(rule_json).collect::<Option<Vec<String>>>();
    let (exceptions, blocks) = (written(exceptions)?, written(blocks)?);
    let room = MAX_RULES.saturating_sub(exceptions.len()).max(10_000);
    let chunk = |(i, part): (usize, &[String])| {
        let all: Vec<&str> = part.iter().chain(&exceptions).map(String::as_str).collect();
        let json = format!("[{}]", all.join(","));
        let id = identifier(&json).replace("dim-block-", FULL) + &format!("-{i}");
        Chunk { id, rules: all.len(), json }
    };
    Some(blocks.chunks(room).enumerate().map(chunk).collect())
}

/// What "^" stands for in a pattern: anything that ends a name, or the end of
/// the address.
const SEPARATOR: &str = "[^a-zA-Z0-9_.%-]";

/// Whether this line of a list is about addresses, with a pattern that ends
/// in "^".
fn ends_at_separator(line: &str) -> bool {
    let line = line.trim();
    let hides = ["##", "#@#", "#?#", "#$#"].iter().any(|mark| line.contains(mark));
    !line.starts_with('!') && !hides && line.split('$').next().is_some_and(|pattern| pattern.ends_with('^'))
}

/// Give a converted rule its separators back: `google.com/log^` is not about
/// `google.com/logos`, nor `ads.co^` about `ads.com`.
fn separated(mut rule: adblock::content_blocking::CbRule, at_end: bool) -> Vec<adblock::content_blocking::CbRule> {
    let filter = &mut rule.trigger.url_filter;
    *filter = filter.replace(r"\^", SEPARATOR);
    // (The library adds one of its own that is about every address.)
    if !at_end || filter == ".*" {
        return vec![rule];
    }
    if filter.strip_prefix(r"^[^:]+:(//)?([^/]+\.)?").is_some_and(|host| !host.contains('/')) {
        // After a host there always is a port or a path.
        filter.push_str("[/:]");
        return vec![rule];
    }
    // WebKit knows no "or".
    let mut last = rule.clone();
    last.trigger.url_filter.push('$');
    rule.trigger.url_filter.push_str(SEPARATOR);
    vec![rule, last]
}

/// One rule as JSON. The library keeps the kinds of request in a set, whose
/// order changes from run to run. Sorted, the same lists always give the same
/// text, and so the same identifier.
fn rule_json(rule: &adblock::content_blocking::CbRule) -> Option<String> {
    let mut rule = serde_json::to_value(rule).ok()?;
    if let Some(kinds) = rule.pointer_mut("/trigger/resource-type").and_then(|k| k.as_array_mut()) {
        kinds.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
    Some(rule.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A data folder of its own for one test.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dim-blocker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(filters_dir(&dir)).unwrap();
        dir
    }

    #[test]
    fn hosts_end_where_they_end() {
        let parsed: serde_json::Value = serde_json::from_str(&rules(["turn.com", "yandex.ru/metrika"].into_iter())).unwrap();
        assert_eq!(parsed[0]["trigger"]["url-filter"], r"^[a-z]+://([^/:]+\.)?turn\.com(:[0-9]+)?/");
        assert_eq!(parsed[1]["trigger"]["url-filter"], r"^[a-z]+://([^/:]+\.)?yandex\.ru(:[0-9]+)?/metrika");
        assert_eq!(serde_json::from_str::<Vec<serde_json::Value>>(&built_in()).unwrap().len(), HOSTS.len());
    }

    #[test]
    fn own_hosts_are_read_leniently() {
        let text = "ads.example # mine\n\n# all of it\nhttps://Pixel.Example/\n*.wild.example\n||abp.example^\n0.0.0.0 hosts.example\nads.example\nnot a host\nco\n/\n";
        assert_eq!(own_hosts(text), ["abp.example", "ads.example", "hosts.example", "pixel.example", "wild.example"]);
        assert!(own(&folder("none")).is_none());
    }

    #[test]
    fn the_same_lists_give_the_same_rules() {
        let dir = folder("same");
        let list = "[Adblock Plus 2.0]\n||a.example^$script,image,stylesheet,font,media,xmlhttprequest\n||b.example^$~image,~script\n@@||a.example/ok^$script,image,font\n";
        for name in LISTS {
            std::fs::write(filters_dir(&dir).join(name), list).unwrap();
        }
        let first = build_full(&dir, false);
        assert!(first.complete && first.chunks.len() == 1);
        for _ in 0..5 {
            assert_eq!(build_full(&dir, false).chunks[0].id, first.chunks[0].id);
        }
        assert!(build_full(&dir, true).chunks.is_empty(), "nothing new to convert");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_ends_where_the_list_says() {
        let dir = folder("ends");
        let list = "[Adblock Plus 2.0]\n! ^\n||ads.example^\n||g.example/log^$image\n||dev.example^*/bb^\n||start.example/pre\n@@||ok.example^$image\nx.example##.ad\n";
        std::fs::write(filters_dir(&dir).join(LISTS[0]), list).unwrap();
        let chunks = convert(&filters_dir(&dir)).unwrap();
        assert!(chunks[0].id.starts_with(FULL));
        let rules: Vec<serde_json::Value> = serde_json::from_str(&chunks[0].json).unwrap();
        let mut found: Vec<&str> = rules.iter().map(|r| r["trigger"]["url-filter"].as_str().unwrap()).filter(|f| f.contains("example")).collect();
        found.sort();
        let host = r"^[^:]+:(//)?([^/]+\.)?";
        let mut wanted = [
            format!(r"{host}ads\.example[/:]"),
            format!(r"{host}g\.example/log{SEPARATOR}"),
            format!(r"{host}g\.example/log$"),
            format!(r"{host}dev\.example{SEPARATOR}.*/bb{SEPARATOR}"),
            format!(r"{host}dev\.example{SEPARATOR}.*/bb$"),
            format!(r"{host}start\.example/pre"),
            format!(r"{host}ok\.example[/:]"),
        ];
        wanted.sort();
        assert_eq!(found, wanted);
        // What was made before that is made again, once.
        set_active_ids(&dir, &["dim-full-0123-0".into()]);
        assert!(!current(&active_ids(&dir)));
        set_active_ids(&dir, &[chunks[0].id.clone()]);
        assert!(current(&active_ids(&dir)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_list_is_fetched_again() {
        let dir = folder("damaged");
        let [one, two] = LISTS.map(|name| filters_dir(&dir).join(name));
        std::fs::write(&one, "[Adblock Plus 2.0]\n||a.example^\n").unwrap();
        assert!(stale(&dir), "one is missing");
        std::fs::write(&two, "<html>Sign in to this network").unwrap();
        assert!(old(&two) && !old(&one));
        std::fs::write(&two, "[Adblock Plus 2.0]\n||b.example^\n").unwrap();
        assert!(!stale(&dir));
        // Written next year, or so it seems after the clock was set back.
        std::fs::File::options().write(true).open(&two).unwrap().set_modified(SystemTime::now() + Duration::from_secs(365 * 86400)).unwrap();
        assert!(stale(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn waits_longer_after_each_failure() {
        let minutes: Vec<u64> = (1..=6).map(|n| retry_after(n).as_secs() / 60).collect();
        assert_eq!(minutes, [1, 4, 16, 64, 240, 240]);
    }
}
