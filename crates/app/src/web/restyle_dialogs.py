import re, sys
if len(sys.argv) != 4: sys.exit("usage: python3 restyle_dialogs.py torrent.rs grabber.rs batch.rs")
def find(old, s):
    m = list(re.finditer(r'\s*'.join(map(re.escape, old.split())), s))
    if len(m) != 1: sys.exit(f"expected one match, found {len(m)}: {old}\nnothing was changed")
    return m[0]
def rep(s, old, new):
    m = find(old, s)
    return s[:m.start()] + new + s[m.end():]

def torrent(s):
    a, b = find('div class="pg-top" {', s).start(), find('@if let Some(e) = &v.error {', s).start()
    s = s[:a] + '''div class="pw-hero" {
            (super::progress::ring(pct as f64, st))
            div class="pg-name" {
                div class="big-name" title=(v.file_name) { (v.file_name) }
                div class="muted ell sel-text" title=(v.url) { (v.url) }
                div class="pw-line" {
                    span class={"pw-pill s" (st)} { (status) }
                    span class="pw-done" { (fmt_size(v.downloaded)) " / " (fmt_size(v.torrent.as_ref().map(|t| t.total_size).unwrap_or(0))) }
                }
            }
            button type="button" class="btn icon" title=(t("Copy address")) aria-label=(t("Copy address")) data-copy=(v.url) { (icon("copy")) }
        }
        div class={"bar bigbar s" (st)} { i style=(format!("width:{:.2}%", pct * 100.0)) {} }
        dl class="pw-metrics four" {
            div { dt { (t("Transfer rate")) } dd { (rate(v.speed)) } }
            div { dt { (t("Upload rate")) } dd { (rate(v.up_speed)) } }
            div { dt { (t("Time left")) } dd { (v.eta_secs.map(fmt_duration).unwrap_or_else(|| "—".into())) } }
            div { dt { (t("Uploaded")) } dd { (fmt_size(v.uploaded)) } }
        }
        dl class="stats tight" {
            dt { (t("Average speed")) } dd { (average) }
            dt { (t("Peers")) } dd { (tf("{} connected  ·  {} seen", &[&v.peers, &v.seen])) }
            dt { (t("Saved as")) } dd class="sel-text" title=(v.save_path.display()) { (v.save_path.display()) }
        }
        ''' + s[b:]
    s = rep(s, 'legend { (t("Torrent file")) }', '')
    s = rep(s, 'legend { (t("Queue")) }', '')
    return rep(s, 'div class="tor-source-tabs" {', 'div class="tor-source-tabs seg" {')

def grabber(s):
    s = rep(s, '@if !g.links_mode {', '@if !g.links_mode { div class="panel" {')
    s = rep(s, '(status_markup(g, false))', '(status_markup(g, false)) }')
    s = rep(s, 'div class="row-flex" { (field(&t("Levels to explore")', 'div class="crawl-grid" { (field(&t("Levels to explore")')
    s = rep(s, 'div class="row-flex" { input class="in" style="flex:1" type="search"', 'div class="row-flex list-tools" { input class="in" style="flex:1" type="search"')
    s = rep(s, 'div class="row-flex" { (field(&t("Queue")', 'div class="out-grid" { (field(&t("Queue")')
    s = rep(s, '2fr;height:260px', '2fr')
    s = rep(s, 'class="btn primary" data-enter', 'class="btn primary" title=(t("Explore")) aria-label=(t("Explore")) data-enter')
    return rep(s, 'hx-post="/dlg/grabber/stop" hx-swap="none" {', 'hx-post="/dlg/grabber/stop" hx-swap="none" title=(t("Stop")) aria-label=(t("Stop")) {')

def batch(s):
    s = rep(s, 'div class="row-flex" { label class="chk" { input type="radio" name="mode" value="0"', 'div class="seg" { label class="chk" { input type="radio" name="mode" value="0"')
    s = rep(s, 'div class="row-flex" hx-post="/dlg/batch/preview"', 'div class="tri" hx-post="/dlg/batch/preview"')
    s = rep(s, 'div class="row-flex" { (field(&t("Login")', 'div class="out-grid" { (field(&t("Login")')
    s = rep(s, 'div class="col" { (field(&t("Queue")', 'div class="out-grid panel" { (field(&t("Queue")')
    return rep(s, 'class="mono sel-text hint"', 'class="mono sel-text hint preview-box"')

out = []
for path, fn in zip(sys.argv[1:], (torrent, grabber, batch)):
    out.append((path, fn(open(path, encoding="utf-8").read())))
for path, s in out:
    open(path, "w", encoding="utf-8").write(s)
    print("updated", path)
