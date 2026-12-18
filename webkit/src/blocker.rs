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
