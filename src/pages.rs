//! Pages Dim draws itself and shows in a tab.

use crate::store::Visit;

/// The history page: every visit, newest first, grouped by day, with a
/// search box. Rows link to the page; × and "Clear all" are `dim://` links
/// that the app handles.
pub fn history(entries: &[Visit]) -> String {
    let mut sorted: Vec<&Visit> = entries.iter().collect();
    sorted.sort_by(|a, b| b.last.cmp(&a.last));
    let data: Vec<serde_json::Value> = sorted.iter().take(5000).map(|v| serde_json::json!({"u": v.url, "t": v.title, "ts": v.last})).collect();
    // "</" must not end the script element early.
    let json = serde_json::to_string(&data).unwrap_or_else(|_| "[]".into()).replace("</", "<\\/");
    format!(
        r#"<!doctype html><meta charset="utf-8"><meta name="color-scheme" content="dark"><title>History</title>
<style>
html,body{{margin:0;background:#0d0f12;color:#e3e7ed;font:14px -apple-system,sans-serif}}
header{{position:sticky;top:0;background:#0d0f12;display:flex;gap:16px;align-items:center;padding:22px max(24px,calc(50% - 400px)) 14px;border-bottom:1px solid #1c2028}}
h1{{font:600 20px -apple-system;margin:0}}
input{{flex:1;background:#16181d;border:1px solid #262b35;border-radius:7px;color:inherit;font:14px -apple-system;padding:7px 10px;outline:none}}
input:focus{{border-color:#74a7ff}}
a{{color:inherit;text-decoration:none}}
#clear{{color:#8f98a8;font-size:13px}} #clear:hover{{color:#f2777a}}
main{{padding:6px max(24px,calc(50% - 400px)) 60px}}
h2{{font:600 12px -apple-system;color:#8f98a8;text-transform:uppercase;letter-spacing:.06em;margin:26px 0 6px}}
.row{{display:flex;align-items:baseline;gap:12px;padding:5px 8px;border-radius:6px}}
.row:hover{{background:#16181d}}
time{{font:11.5px ui-monospace,Menlo;color:#5b6474;width:72px;flex:none;white-space:nowrap}}
.t{{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}} .t:hover{{color:#74a7ff}}
.h{{font:11.5px ui-monospace,Menlo;color:#5b6474;max-width:34%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.x{{color:#5b6474;padding:0 4px;visibility:hidden}} .row:hover .x{{visibility:visible}} .x:hover{{color:#f2777a}}
.empty{{color:#5b6474;margin-top:40px;text-align:center}}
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

/// A page's source, shown as text.
pub fn source(url: &str, html: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"dark\"><title>Source of {}</title>\
         <style>html,body{{margin:0;background:#0d0f12;color:#c8ced8}}pre{{margin:0;padding:18px 22px;font:12px/1.5 ui-monospace,Menlo;white-space:pre-wrap;word-break:break-word}}</style><pre>{}</pre>",
        esc(url),
        esc(html)
    )
}

/// Decode `%XX` escapes (as produced by `encodeURIComponent`).
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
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
    }

    #[test]
    fn history_page_cannot_be_broken_out_of() {
        let v = Visit { url: "https://x.test/</script><b>".into(), title: "</script>".into(), visits: 1, last: 1 };
        let page = history(&[v]);
        assert_eq!(page.matches("</script>").count(), 1);
    }
}
