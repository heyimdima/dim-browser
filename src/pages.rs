//! Pages Dim draws itself and shows in a tab.

use crate::store::Visit;
use objc2_foundation::{NSData, NSDataBase64EncodingOptions};

/// JSON for a script inside a page. No `<` gets through: "</script>" would
/// end the script and "<!--<script>" would keep it from ever ending. Nor do
/// the two line breaks that JSON allows in text and older scripts do not.
fn inline(data: &impl serde::Serialize) -> String {
    let json = serde_json::to_string(data).unwrap_or_else(|_| "null".into());
    json.replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The history page: every visit, newest first, grouped by day, with a
/// search box. Rows link to the page; × and "Clear all" are `dim://` links
/// that the app handles.
pub fn history(entries: &[Visit]) -> String {
    let mut sorted: Vec<&Visit> = entries.iter().collect();
    sorted.sort_by_key(|v| std::cmp::Reverse(v.last));
    let data: Vec<serde_json::Value> = sorted.iter().take(5000).map(|v| serde_json::json!({"u": v.url, "t": v.title, "ts": v.last})).collect();
    let json = inline(&data);
    format!(
        r#"<!doctype html><meta charset="utf-8"><meta name="color-scheme" content="light dark"><title>History</title>
<style>
html,body{{margin:0;background:light-dark(#f7f7f9,#0d0f12);color:light-dark(#1b1d22,#e3e7ed);font:14px -apple-system,sans-serif}}
header{{position:sticky;top:0;background:light-dark(#f7f7f9,#0d0f12);display:flex;gap:16px;align-items:center;padding:22px max(24px,calc(50% - 400px)) 14px;border-bottom:1px solid light-dark(#e2e4e9,#1c2028)}}
h1{{font:600 20px -apple-system;margin:0}}
input{{flex:1;background:light-dark(#fff,#16181d);border:1px solid light-dark(#d5d9e0,#262b35);border-radius:7px;color:inherit;font:14px -apple-system;padding:7px 10px;outline:none}}
input:focus{{border-color:light-dark(#2463c9,#74a7ff)}}
a{{color:inherit;text-decoration:none}}
#clear{{color:light-dark(#5a6270,#8f98a8);font-size:13px}} #clear:hover{{color:light-dark(#c0343a,#f2777a)}}
main{{padding:6px max(24px,calc(50% - 400px)) 60px}}
h2{{font:600 12px -apple-system;color:light-dark(#5a6270,#8f98a8);text-transform:uppercase;letter-spacing:.06em;margin:26px 0 6px}}
.row{{display:flex;align-items:baseline;gap:12px;padding:5px 8px;border-radius:6px}}
.row:hover{{background:light-dark(#eceef2,#16181d)}}
time{{font:11.5px ui-monospace,Menlo;color:light-dark(#6b7280,#5b6474);width:72px;flex:none;white-space:nowrap}}
.t{{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}} .t:hover{{color:light-dark(#2463c9,#74a7ff)}}
.h{{font:11.5px ui-monospace,Menlo;color:light-dark(#6b7280,#5b6474);max-width:34%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.x{{color:light-dark(#6b7280,#5b6474);padding:0 4px;visibility:hidden}} .row:hover .x{{visibility:visible}} .x:hover{{color:light-dark(#c0343a,#f2777a)}}
.empty{{color:light-dark(#6b7280,#5b6474);margin-top:40px;text-align:center}}
</style>
<header><h1>History</h1><input id="q" placeholder="Search history" autofocus><a id="clear" href="dim://history-clear">Clear all…</a></header>
<main id="list"></main>
<script>
const DATA = {json};
const esc = s => String(s).replace(/[&<>"]/g, c => ({{"&":"&amp;","<":"&lt;",">":"&gt;","\"":"&quot;"}})[c]);
const host = u => {{ try {{ return new URL(u).host }} catch (e) {{ return "" }} }};
function render() {{
  const q = document.getElementById("q").value.toLowerCase();
  const out = []; let day = "", n = 0;
  for (const e of DATA) {{
    if (q && !(e.t + " " + e.u).toLowerCase().includes(q)) continue;
    if (++n > 1500) break;
    const d = new Date(e.ts * 1000);
    const label = d.toLocaleDateString(undefined, {{weekday: "long", month: "long", day: "numeric", year: "numeric"}});
    if (label !== day) {{ day = label; out.push("<h2>" + esc(label) + "</h2>"); }}
    out.push('<div class="row"><time>' + d.toLocaleTimeString([], {{hour: "2-digit", minute: "2-digit"}}) + '</time><a class="t" href="' + esc(e.u) + '">' + esc(e.t || e.u) + '</a><span class="h">' + esc(host(e.u)) + '</span><a class="x" title="Remove from history" href="dim://history-forget?u=' + encodeURIComponent(e.u) + '">×</a></div>');
  }}
  document.getElementById("list").innerHTML = out.join("") || '<p class="empty">' + (q ? "Nothing matches." : "No history yet.") + "</p>";
}}
document.getElementById("q").addEventListener("input", render);
render();
</script>"#
    )
}

/// The page a new tab opens on: a search box and the sites visited most.
/// `sites` are (name, address) pairs. Searching goes through a `dim://go`
/// link that the app resolves like the address bar does.
pub fn start(sites: &[(String, String)], private: bool) -> String {
    let data: Vec<serde_json::Value> = sites.iter().map(|(n, u)| serde_json::json!({"n": n, "u": u})).collect();
    let json = inline(&data);
    let note = if private { r#"<p class="private">Private window · history, cookies and site data are not kept</p>"# } else { "" };
    START.replace("__SITES__", &json).replace("__NOTE__", note)
}

const START: &str = r##"<!doctype html><meta charset="utf-8"><meta name="color-scheme" content="light dark"><title>New Tab</title>
<style>
html,body{height:100%;margin:0;background:light-dark(#f7f7f9,#0d0f12);color:light-dark(#5a6270,#8f98a8);font:13px -apple-system,sans-serif}
body{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:22px}
b{font:600 40px -apple-system;color:light-dark(#1b1d22,#e3e7ed);letter-spacing:-1px}
input{width:min(520px,76vw);box-sizing:border-box;background:light-dark(#fff,#16181d);border:1px solid light-dark(#d5d9e0,#262b35);border-radius:10px;color:light-dark(#1b1d22,#e3e7ed);font:15px -apple-system;padding:11px 14px;outline:none}
input:focus{border-color:light-dark(#2463c9,#74a7ff)}
input::placeholder{color:light-dark(#6b7280,#5b6474)}
#sites{display:flex;flex-wrap:wrap;gap:8px;justify-content:center;width:472px;max-width:90vw}
.site{width:100px}
#sites:empty{display:none}
a{color:inherit;text-decoration:none}
.site{display:flex;flex-direction:column;align-items:center;gap:8px;padding:12px 6px;border-radius:10px}
.site:hover,.site:focus{background:light-dark(#eceef2,#16181d);outline:none}
.site i{width:38px;height:38px;border-radius:10px;display:grid;place-items:center;font:600 17px -apple-system;font-style:normal;color:#0d0f12}
.site span{max-width:100px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-size:12px}
.site:hover span{color:light-dark(#1b1d22,#e3e7ed)}
.keys{color:light-dark(#6b7280,#5b6474)}
kbd{font:12px ui-monospace,Menlo;color:light-dark(#5a6270,#8f98a8)}
.private{margin:0;color:light-dark(#6d4bc4,#b79cff)}
</style>
<b>Dim</b>
<input id="q" placeholder="Search or enter address" autocomplete="off" spellcheck="false" autofocus>
__NOTE__
<div id="sites"></div>
<div class="keys"><kbd>⌘T</kbd> new tab &nbsp; <kbd>⌘L</kbd> address &nbsp; <kbd>⌘K</kbd> anything</div>
<script>
const SITES = __SITES__;
const esc = s => String(s).replace(/[&<>"]/g, c => ({"&":"&amp;","<":"&lt;",">":"&gt;","\"":"&quot;"})[c]);
const COLORS = ["#74a7ff","#f2777a","#8fd694","#f0c674","#b79cff","#6fd3d3","#f29e74","#e389b9"];
const hue = n => { let h = 0; for (const c of n) h = (h * 31 + c.charCodeAt(0)) >>> 0; return COLORS[h % COLORS.length]; };
document.getElementById("sites").innerHTML = SITES.map(s =>
  '<a class="site" href="' + esc(s.u) + '"><i style="background:' + hue(s.n) + '">' + esc(s.n.charAt(0).toUpperCase()) + '</i><span>' + esc(s.n) + '</span></a>').join("");
document.getElementById("q").addEventListener("keydown", e => {
  const v = e.target.value.trim();
  if (e.key === "Enter" && v) location.href = "dim://go?q=" + encodeURIComponent(v);
});
</script>"##;

/// What the tour starts from.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Welcome {
    /// The very first launch: greet with ink.
    pub fresh: bool,
    pub vertical: bool,
    /// Whether the sidebar stays open rather than hiding.
    pub open: bool,
    pub block: bool,
    /// Which search engine is chosen, or -1 for one of the user's own.
    pub engine: i32,
    pub engines: Vec<&'static str>,
    /// The inks on offer: name and colors.
    pub inks: Vec<(&'static str, Vec<String>)>,
    /// The chosen one: -1 for none, -2 for one of the user's own.
    pub ink: i32,
    pub tone: &'static str,
    pub is_default: bool,
}

/// The first-run tour. The page is clear, so the window's own ink shows
/// through it. Choices are sent as `dim://welcome-…` links, which the app
/// applies straight away.
pub fn welcome(state: &Welcome) -> String {
    let font = NSData::with_bytes(include_bytes!("../resources/fonts/hedvig-serif.woff2"));
    let font = font.base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0)).to_string();
    let json = inline(state);
    include_str!("welcome.html").replacen("__FONT__", &font, 1).replacen("__STATE__", &json, 1)
}

/// A page's source, shown as text.
pub fn source(url: &str, html: &str) -> String {
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><title>Source of {}</title>\
         <style>html,body{{margin:0;background:light-dark(#f7f7f9,#0d0f12);color:light-dark(#2a2d34,#c8ced8)}}pre{{margin:0;padding:18px 22px;font:12px/1.5 ui-monospace,Menlo;white-space:pre-wrap;word-break:break-word}}</style><pre>{}</pre>",
        escape(url),
        escape(html)
    )
}

/// A page that did not open. `bad` is a certificate that is not trusted,
/// and `word` what the link to accept it must carry, when that is on offer.
pub fn failed(message: &str, url: &str, bad: bool, word: Option<&str>) -> String {
    let mut extra = String::new();
    if bad {
        extra.push_str("<div class=\"more\">This site’s certificate is not trusted. On a network you don’t control, someone could be intercepting the connection.</div>");
    }
    if let Some(word) = word {
        extra.push_str(&format!("<a href=\"dim://cert-proceed?{word}\">Proceed anyway (this session only)</a>"));
    }
    trouble("Can’t open page", "Can’t open this page", message, url, &extra)
}

/// A page that crashed again right after loading anew.
pub fn crashed(url: &str) -> String {
    trouble("Page crashed", "This page keeps crashing", "Dim stopped loading it again. Other tabs are fine.", url, "<a href=\"dim://reload\">Reload</a>")
}

fn trouble(title: &str, head: &str, message: &str, url: &str, extra: &str) -> String {
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=color-scheme content=\"light dark\"><title>{title}</title>\
        <style>html,body{{height:100%;margin:0;background:light-dark(#f7f7f9,#0d0f12);color:light-dark(#5a6270,#8f98a8);font:14px -apple-system,sans-serif}}\
        body{{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;text-align:center}}\
        b{{font:600 20px -apple-system;color:light-dark(#1b1d22,#e3e7ed)}}code{{font:12px ui-monospace,Menlo;color:light-dark(#6b7280,#5b6474);max-width:80vw;overflow-wrap:anywhere}}\
        .more{{margin-top:14px;max-width:460px}}a{{margin-top:10px;color:light-dark(#2463c9,#74a7ff);font-size:13px}}</style>\
        <b>{head}</b><div>{}</div><code>{}</code>{extra}",
        escape(message),
        escape(&crate::palette::truncate(url, 600))
    )
}

/// Decode `%XX` escapes (as produced by `encodeURIComponent`).
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // (`get`: the two after a stray % may be part of a longer letter.)
        if bytes[i] == b'%'
            && let Some(Ok(b)) = s.get(i + 1..i + 3).map(|hex| u8::from_str_radix(hex, 16)) {
                out.push(b);
                i += 3;
                continue;
            }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("https%3A%2F%2Fexample.com%2Fa%20b%3Fq%3D1"), "https://example.com/a b?q=1");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%E2%9C%93"), "✓");
        assert_eq!(percent_decode("5%aé %é"), "5%aé %é");
    }

    #[test]
    fn what_goes_into_a_script_stays_the_same_text() {
        let text = "a</script><!--<script>\u{2028}\u{2029}\"é";
        let json = inline(&text);
        assert!(!json.contains(['<', '\u{2028}', '\u{2029}']));
        assert_eq!(serde_json::from_str::<String>(&json).unwrap(), text);
    }

    #[test]
    fn error_pages_escape_what_they_quote() {
        let page = failed("<b>", "https://x.test/<script>\"", true, None);
        assert!(!page.contains("<script>") && !page.contains("cert-proceed"));
        assert!(failed("m", "u", true, Some("w")).contains("dim://cert-proceed?w"));
        assert!(crashed("u").contains("dim://reload"));
    }

    #[test]
    fn history_page_cannot_be_broken_out_of() {
        for title in ["</script>", "<!--<script>", "\u{2028}"] {
            let v = Visit { url: "https://x.test/</script><b>".into(), title: title.into(), visits: 1, last: 1 };
            for page in [history(&[v]), start(&[(title.into(), title.into())], false)] {
                assert_eq!(page.matches("</script>").count(), 1);
                assert_eq!(page.matches("<script>").count(), 1);
                assert!(!page.contains("<!--") && !page.contains('\u{2028}'));
            }
        }
    }
}
