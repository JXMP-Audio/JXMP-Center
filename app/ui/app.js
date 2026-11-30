// JXMP Center UI. Everything that touches the disk or the network for installs goes through the Rust side
// (invoke); manuals and release notes are only displayed here.
(function () {
"use strict";

var TAURI = window.__TAURI__;
var invoke = TAURI ? TAURI.core.invoke : window.MOCK.invoke;
var listen = TAURI ? TAURI.event.listen : window.MOCK.listen;

var S = {
  info: null, lang: "en", catalog: null, installed: [], latest: {}, page: "instruments",
  busy: null, findings: null, detected: [], draft: null, man: {product: null, page: null}, news: null
};

function t(k) { return (I18N[S.lang] || I18N.en)[k] || I18N.en[k] || k; }
function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, function (c) {
    return {"&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;", "'": "&#39;"}[c];
  });
}
function md(text) { return DOMPurify.sanitize(marked.parse(text || "")); }
function $(sel, root) { return (root || document).querySelector(sel); }
function $$(sel, root) { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); }
function call(cmd, args) {
  return invoke(cmd, args || {}).catch(function (e) { log("error", String(e)); throw e; });
}

// ---- console

var clog = $("#clog");
function log(level, text) {
  var line = document.createElement("div");
  line.className = level;
  line.textContent = (level === "detail" ? "    " : "") + text;
  clog.appendChild(line);
  while (clog.childNodes.length > 4000) clog.removeChild(clog.firstChild);
  clog.scrollTop = clog.scrollHeight;
  if (level === "step" || level === "error" || level === "ok") $("#cstatus").textContent = text;
}
function openConsole(open) {
  $("#console").classList.toggle("closed", !open);
  $("#ctoggle").textContent = (open ? "▾ " : "▸ ") + t("console");
}
$("#ctoggle").onclick = function () { openConsole($("#console").classList.contains("closed")); };
$("#cclear").onclick = function () { clog.textContent = ""; };
$("#ccopy").onclick = function () {
  navigator.clipboard.writeText(clog.innerText).then(function () { $("#cstatus").textContent = t("copied"); });
};
$("#cfile").onclick = function () { if (S.info) call("open_path", {path: S.info.logFile}); };

function progress(done, total, file) {
  var p = $("#progress");
  p.hidden = !total;
  if (!total) return;
  var pct = Math.min(100, done / total * 100);
  $("i", p).style.setProperty("--p", pct.toFixed(1) + "%");
  $("span", p).textContent = file + " · " + (done / 1048576).toFixed(1) + " / " + (total / 1048576).toFixed(1) + " MB";
  var bar = $(".card[data-id='" + S.busy + "'] .bar-in i");
  if (bar) bar.style.width = pct.toFixed(1) + "%";
}

listen("log", function (e) { log(e.payload.level, e.payload.text); });
listen("progress", function (e) { progress(e.payload.done, e.payload.total, e.payload.file); });
listen("done", function (e) {
  S.busy = null;
  $("#progress").hidden = true;
  log(e.payload.ok ? "ok" : "error", e.payload.ok ? "— " + t("done") + " —" : "— " + t("failed") + ": " + (e.payload.error || "") + " —");
  refreshAll();
});

function startJob(id, cmd, args) {
  if (S.busy) { log("warn", t("busy")); openConsole(true); return Promise.resolve(); }
  S.busy = id;
  openConsole(true);
  log("step", "▶ " + id);
  render();
  return invoke(cmd, args).catch(function () { /* the console already shows it */ });
}

// ---- data

function platformOf(p) {
  return p.status === "available" && p.platforms ? p.platforms[S.info.platform] : null;
}
function receiptOf(id) { return S.installed.filter(function (r) { return r.product === id; })[0]; }
function expand(path, id) {
  var pl = S.info.places;
  var out = path.replace(/\{(\w+)\}/g, function (m, k) { return k === "product" ? id : (pl[k] != null ? pl[k] : m); });
  return S.info.platform === "windows" ? out.replace(/\//g, "\\") : out.replace(/\\/g, "/");
}
function refreshInstalled() {
  return call("installed").then(function (r) { S.installed = r; render(); });
}
function refreshAll() {
  return refreshInstalled().then(function () {
    return invoke("detect_installed").then(function (d) { S.detected = d; render(); }).catch(function () {});
  });
}
function loadLatest(refresh) {
  (S.catalog.products || []).forEach(function (p) {
    if (!platformOf(p)) return;
    if (!refresh && S.latest[p.id]) return;
    S.latest[p.id] = undefined;
    invoke("releases", {repo: p.repo, refresh: !!refresh}).then(function (list) {
      var rel = list.filter(function (r) { return !r.prerelease; })[0];
      S.latest[p.id] = rel ? rel.tag_name : false;
      render();
    }).catch(function () { S.latest[p.id] = false; render(); });
  });
}
function updatesOn(page) {
  if (page !== "instruments" && page !== "programs") return 0;
  return S.installed.filter(function (r) {
    var p = S.catalog.products.filter(function (x) { return x.id === r.product; })[0];
    return p && pageOf(p) === page && S.latest[r.product] && S.latest[r.product] !== r.version;
  }).length;
}
function updatesCount() {
  return S.installed.filter(function (r) { return S.latest[r.product] && S.latest[r.product] !== r.version; }).length;
}

// ---- pages

var pages = {
  instruments: function () { return productsPage("instruments", "instrumentsSub"); },
  programs: function () { return productsPage("programs", "programsSub"); },
  news: newsPage, manuals: manualsPage, sounds: soundsPage, diag: diagPage, settings: settingsPage
};

function head(titleKey, subKey) {
  return "<h1>" + esc(t(titleKey)) + "</h1><p class='sub'>" + esc(t(subKey)) + "</p>";
}

// Instruments (PatchCore, JX808): a VST3 plugin and a standalone app, both by default.
// Programs: everything else (Jxmpose, StudioWine).
function pageOf(p) { return p.kind === "instrument" || p.kind === "plugin" ? "instruments" : "programs"; }

function productsPage(page, subKey) {
  var list = S.catalog.products.filter(function (p) { return pageOf(p) === page; });
  return head(page, subKey) + "<div class='grid'>" + list.map(card).join("") + "</div>";
}

function card(p) {
  var pl = platformOf(p), r = receiptOf(p.id), latest = S.latest[p.id];
  var found = !r && S.detected.filter(function (d) { return d.product === p.id; })[0];
  var desc = p.description[S.lang] || p.description.en;
  var shot = p.screenshot ? "<div class='shot'><img src='" + esc(p.screenshot) + "' alt='' loading='lazy'></div>" : "";
  var tag = t("kind_" + p.kind);
  if (pl && pageOf(p) === "instruments") tag = pl.components.map(function (c) { return c.id === "program" ? "Standalone" : c.id.toUpperCase(); })
    .sort(function (a, b) { return (a === "Standalone") - (b === "Standalone"); }).join(" + ");
  var state, cls = "";
  if (p.status !== "available") state = t("comingSoon");
  else if (!pl) state = t("notHere");
  else if (r && latest && latest !== r.version) { state = t("updateTo") + ": " + (r.version || t("unknownVer")) + " → " + latest; cls = "upd"; }
  else if (r) { state = t("installed") + ": " + (r.version || t("unknownVer")); cls = "on"; }
  else if (found) { state = t("foundOutside") + " · " + (found.version || t("unknownVer")); cls = "found"; }
  else state = t("notInstalled") + (latest ? " · " + latest : latest === false ? " · " + t("offline") : " · " + t("checking"));
  var html = "<div class='card' data-id='" + p.id + "'>" + shot + "<div class='body'>" +
    "<h3>" + esc(p.name) + "<span class='tag'>" + esc(tag) + "</span></h3><p>" + esc(desc) + "</p>" +
    "<div class='state " + cls + "'>" + esc(state) + "</div>";
  if (pl) {
    if (pl.components.length > 1) {
      html += "<div class='comps'>" + pl.components.map(function (c) {
        var on = r ? r.components.indexOf(c.id) >= 0 : !c.optional;
        return "<label><input type='checkbox' data-comp='" + c.id + "'" + (on ? " checked" : "") + ">" +
          esc(c.label[S.lang] || c.label.en || c.id) + "</label>";
      }).join("") + "</div>";
    }
    if (found) html += "<div class='path'>" + found.entries.filter(function (e) { return e.kind !== "shortcut"; })
      .map(function (e) { return esc(e.path); }).join("<br>") + "</div><p class='hint'>" + esc(t("adoptHint")) + "</p>";
    if (S.busy === p.id) html += "<div class='bar-in'><i></i></div>";
    var main = !r ? "install" : (latest && latest !== r.version ? "update" : "reinstall");
    var dis = S.busy ? " disabled" : "";
    html += "<div class='acts'>" + (found ? "<button class='primary' data-act='adopt'" + dis + ">" + t("adopt") + "</button>" : "") +
      "<button" + (found ? "" : " class='primary'") + " data-act='install' data-main='" + main + "'" + dis + ">" + t(main) + "</button>";
    if (r && pl.shortcuts && pl.shortcuts.some(function (s) { return r.components.indexOf(s.component || "program") >= 0; }))
      html += "<button data-act='launch'>" + t("launch") + "</button>";
    if (p.manual) html += "<button data-act='manual'>" + t("manual") + "</button>";
    if (r) html += "<button class='danger' data-act='uninstall'" + dis + ">" + t("uninstall") + "</button>";
    html += "</div>";
  } else {
    html += "<div class='acts'><button data-act='github'>" + t("web") + "</button></div>";
  }
  return html + "</div></div>";
}

// Changing the ticks of an installed product: the button applies the new choice (a part can be added or removed)
document.addEventListener("change", function (e) {
  var box = e.target.closest("input[data-comp]");
  if (!box) return;
  var cardEl = box.closest(".card"), r = receiptOf(cardEl.dataset.id), b = $("button[data-act='install']", cardEl);
  if (!r || !b) return;
  var now = $$("input[data-comp]", cardEl).filter(function (i) { return i.checked; }).map(function (i) { return i.dataset.comp; });
  var same = now.length === r.components.length && now.every(function (c) { return r.components.indexOf(c) >= 0; });
  b.textContent = same ? t(b.dataset.main) : t("apply");
});

function onCardClick(e) {
  var b = e.target.closest("button[data-act]");
  if (!b) return;
  var cardEl = b.closest(".card"), id = cardEl.dataset.id;
  var p = S.catalog.products.filter(function (x) { return x.id === id; })[0];
  var act = b.dataset.act;
  if (act === "install") {
    var comps = $$("input[data-comp]", cardEl).filter(function (i) { return i.checked; }).map(function (i) { return i.dataset.comp; });
    if (!$$("input[data-comp]", cardEl).length) comps = platformOf(p).components.map(function (c) { return c.id; });
    if (!comps.length) return;
    var rc = receiptOf(id);
    var fresh = comps.filter(function (c) { return !rc || rc.components.indexOf(c) < 0; });
    if (fresh.length) installDialog(p, comps, fresh);
    else startJob(id, "install", {product: id, components: comps, locations: {}});
  } else if (act === "launch") call("launch", {product: id});
  else if (act === "adopt") call("adopt", {product: id}).then(function () { openConsole(true); return refreshAll(); });
  else if (act === "manual") { S.man = {product: id, page: null}; go("manuals"); }
  else if (act === "uninstall") uninstallDialog(id);
  else if (act === "github") call("open_url", {url: "https://github.com/" + p.repo});
}

// ---- uninstall dialog

var CHOICE_KEY = {program: "program", plugin: "plugins", shortcut: "shortcuts", registry: "registry", settings: "settings", userData: "userData"};
var USER_KINDS = ["settings", "userData"];

function uninstallDialog(id) {
  var p = S.catalog.products.filter(function (x) { return x.id === id; })[0];
  call("uninstall_groups", {product: id}).then(function (groups) {
    var html = "<h2>" + esc(t("unTitle") + " " + p.name) + "</h2><p class='hint'>" + esc(t("unSub")) + "</p>";
    if (!groups.length) html += "<p>" + esc(t("nothing")) + "</p>";
    groups.forEach(function (g) {
      var user = USER_KINDS.indexOf(g.kind) >= 0;
      html += "<div class='group" + (user ? " user off" : "") + "' data-kind='" + g.kind + "'><label><input type='checkbox'" +
        (user ? " disabled" : " checked") + "> " + esc(t("g_" + g.kind)) + "</label><ul>" +
        g.items.map(function (it, i) {
          return "<li class='path'>" + esc(it) + (g.labels[i] ? " — " + esc(g.labels[i]) : "") + "</li>";
        }).join("") + "</ul></div>";
    });
    if (groups.some(function (g) { return USER_KINDS.indexOf(g.kind) >= 0; }))
      html += "<label class='keep'><input type='checkbox' id='keep' checked> " + esc(t("keep")) + "</label>";
    html += "<div class='acts'><button data-x='cancel'>" + t("cancel") + "</button><button class='primary' data-x='go'>" +
      t("doUninstall") + "</button></div>";
    showModal(html);
    var keep = $("#keep");
    if (keep) keep.onchange = function () {
      $$(".group.user").forEach(function (g) {
        var box = $("input", g);
        box.disabled = keep.checked;
        if (keep.checked) box.checked = false;
        g.classList.toggle("off", keep.checked);
      });
    };
    $("[data-x='cancel']").onclick = closeModal;
    $("[data-x='go']").onclick = function () {
      var choice = {program: false, plugins: false, shortcuts: false, registry: false, settings: false, userData: false};
      $$(".group").forEach(function (g) { choice[CHOICE_KEY[g.dataset.kind]] = $("input", g).checked; });
      closeModal();
      startJob(id, "uninstall", {product: id, choice: choice});
    };
  });
}
// ---- install dialog: where each new part goes

function defaultDir(p, c) {
  var r = receiptOf(p.id);
  return (r && r.locations && r.locations[c.id]) || expand(c.to, p.id);
}
/** A program goes into its own folder inside the one picked ("…/JXMP Audio" → "…/JXMP Audio/PatchCore") */
function withSubfolder(c, picked) {
  var m = c.to.match(/^\{\w+\}[\\/](.+)$/);
  if (!m) return picked;
  var sub = m[1], sep = S.info.platform === "windows" ? "\\" : "/";
  var base = picked.replace(/[\\/]+$/, "");
  return base.toLowerCase().endsWith(sub.toLowerCase()) ? base : base + sep + sub;
}
function installDialog(p, comps, fresh) {
  var pl = platformOf(p), dirs = {};
  var html = "<h2>" + esc(t("install") + " " + p.name) + "</h2><p class='hint'>" + esc(t("whereSub")) + "</p>";
  pl.components.filter(function (c) { return fresh.indexOf(c.id) >= 0; }).forEach(function (c) {
    dirs[c.id] = defaultDir(p, c);
    html += "<div class='group'><label>" + esc(c.label[S.lang] || c.label.en) + "</label><div class='line'><input type='text' readonly data-dir='" +
      c.id + "' value='" + esc(dirs[c.id]) + "' style='flex:1'><button data-pickdir='" + c.id + "'>" + t("change") + "</button></div>" +
      (c.id === "vst3" ? "<p class='hint'>" + esc(t("vst3Where")) + "</p>" : "") + "</div>";
  });
  html += "<div class='acts'><button data-x='cancel'>" + t("cancel") + "</button><button class='primary' data-x='go'>" + t("install") + "</button></div>";
  showModal(html);
  $$("[data-pickdir]").forEach(function (b) {
    b.onclick = function () {
      var c = pl.components.filter(function (x) { return x.id === b.dataset.pickdir; })[0];
      call("pick_folder").then(function (f) {
        if (!f) return;
        dirs[c.id] = withSubfolder(c, f);
        $("input[data-dir='" + c.id + "']").value = dirs[c.id];
      });
    };
  });
  $("[data-x='cancel']").onclick = closeModal;
  $("[data-x='go']").onclick = function () {
    closeModal();
    startJob(p.id, "install", {product: p.id, components: comps, locations: dirs});
  };
}

function showModal(html) { $("#dialog").innerHTML = html; $("#modal").hidden = false; }
function closeModal() { $("#modal").hidden = true; }
$("#modal").onclick = function (e) { if (e.target.id === "modal") closeModal(); };

// ---- news

function newsPage() {
  if (!S.news) {
    S.news = "loading";
    var repos = S.catalog.products.filter(function (p) { return p.status === "available"; })
      .map(function (p) { return {name: p.name, repo: p.repo}; })
      .concat([{name: "JXMP Center", repo: "JXMP-Audio/JXMP-Center"}]);
    Promise.all(repos.map(function (x) {
      return invoke("releases", {repo: x.repo, refresh: false}).then(function (list) {
        return list.slice(0, 3).map(function (r) { r._product = x.name; return r; });
      }).catch(function () { return []; });
    })).then(function (all) {
      S.news = [].concat.apply([], all).sort(function (a, b) { return (b.published_at || "").localeCompare(a.published_at || ""); });
      render();
    });
  }
  var html = head("news", "newsSub");
  if (S.news === "loading") return html + "<p class='soon'>" + t("loading") + "</p>";
  if (!S.news.length) return html + "<p class='soon'>" + t("noReleases") + "</p>";
  return html + "<div class='list'>" + S.news.map(function (r, i) {
    var date = r.published_at ? new Date(r.published_at).toLocaleDateString(S.lang === "cs" ? "cs-CZ" : "en-GB") : "";
    return "<div class='item'><h3>" + esc(r._product) + " · " + esc(r.name || r.tag_name) + "</h3><div class='meta'>" +
      esc(r.tag_name) + " · " + esc(date) + "</div><details" + (i < 2 ? " open" : "") + "><summary class='meta'>" + t("notes") + "</summary><div class='md'>" +
      md(r.body) + "</div></details>" + (r.html_url ? "<a href='" + esc(r.html_url) + "'>" + t("readMore") + "</a>" : "") + "</div>";
  }).join("") + "</div>";
}

// ---- manuals (the same reader as the website)

function rawUrl(m, file) {
  return "https://raw.githubusercontent.com/" + m.repo + "/" + m.branch + "/" + (m.dir ? m.dir + "/" : "") + file;
}
// GitHub's heading ids, so links like page.md#some-heading land on the heading
function headingIds(root) {
  var used = {};
  root.querySelectorAll("h1, h2, h3, h4").forEach(function (h) {
    var id = h.textContent.toLowerCase().trim().replace(/[^\p{L}\p{N}\s_-]/gu, "").replace(/\s/g, "-");
    var n = used[id] = (used[id] === undefined ? 0 : used[id] + 1);
    h.id = n ? id + "-" + n : id;
  });
}
function manualsPage() {
  var withManual = S.catalog.products.filter(function (p) { return p.manual; });
  if (!S.man.product) S.man.product = withManual[0].id;
  var p = withManual.filter(function (x) { return x.id === S.man.product; })[0] || withManual[0];
  // buttons, not a <select>: WebKitGTK draws the select's list as a plain white GTK popup
  var html = head("manuals", "manualsSub") + "<p class='manpick'>" + withManual.map(function (x) {
    return "<button data-manprod='" + x.id + "'" + (x.id === p.id ? " class='act'" : "") + ">" + esc(x.name) + "</button>";
  }).join("") + "</p><div class='man'><div class='toc' id='mantoc'></div><div class='item md' id='mandoc'>" +
    t("loading") + "</div></div>";
  setTimeout(function () { loadManual(p); }, 0);
  return html;
}
function loadManual(p) {
  var m = p.manual, index = m.index.replace(/\.md$/i, "");
  $$(".manpick button").forEach(function (b) {
    b.onclick = function () { S.man = {product: b.dataset.manprod, page: null}; render.force = true; render(); };
  });
  // a slow answer for a manual that is no longer shown is dropped
  var current = function () { return S.page === "manuals" && S.man.product === p.id && (S.man.page || index) + ".md" === file; };
  fetch(rawUrl(m, m.index)).then(function (r) { return r.text(); }).then(function (text) {
    if (S.page !== "manuals" || S.man.product !== p.id || !$("#mantoc")) return;
    var names = {}, order = [], re = /\[([^\]]+)\]\(\.?\/?([\w.-]+)\.md/g, x;
    while ((x = re.exec(text))) {
      if (!names[x[2]] && x[2].toLowerCase() !== index.toLowerCase()) { names[x[2]] = x[1].replace(/[*`]/g, ""); order.push(x[2]); }
    }
    $("#mantoc").innerHTML = "<a data-man=''>" + esc(p.name) + "</a>" + order.map(function (k) {
      return "<a data-man='" + esc(k) + "'>" + esc(names[k]) + "</a>";
    }).join("");
    $$("#mantoc a").forEach(function (a) { a.classList.toggle("act", a.dataset.man === (S.man.page || "")); });
  }).catch(function () {});
  var file = (S.man.page || index) + ".md";
  fetch(rawUrl(m, file)).then(function (r) { if (!r.ok) throw new Error(r.status); return r.text(); }).then(function (text) {
    var doc = $("#mandoc");
    if (!doc || !current()) return;
    doc.innerHTML = md(text);
    headingIds(doc);
    $$("img", doc).forEach(function (img) {
      var s = img.getAttribute("src") || "";
      if (!/^[a-z]+:/i.test(s)) img.src = rawUrl(m, s.replace(/^\.\//, ""));
    });
    $$("a[href]", doc).forEach(function (a) {
      var h = a.getAttribute("href");
      if (h.charAt(0) === "#") {
        a.removeAttribute("href"); a.dataset.jump = h.slice(1); a.style.cursor = "pointer";
        a.onclick = function () { var el = document.getElementById(a.dataset.jump); if (el) el.scrollIntoView(); };
        return;
      }
      if (/^[a-z]+:/i.test(h)) return;
      var page = h.replace(/^\.\//, "").split("#")[0];
      if (/\.md$/i.test(page) && page.indexOf("../") !== 0) {
        a.removeAttribute("href"); a.dataset.man = page.replace(/\.md$/i, "");
        if (h.indexOf("#") >= 0) a.dataset.hash = h.slice(h.indexOf("#") + 1);
      }
      else a.href = "https://github.com/" + m.repo + "/blob/" + m.branch + "/" + (m.dir ? m.dir + "/" : "") + page;
    });
    $$("code.language-mermaid", doc).forEach(function (c) {
      var d = document.createElement("div"); d.className = "mermaid"; d.textContent = c.textContent; c.parentNode.replaceWith(d);
    });
    if (window.mermaid && $(".mermaid", doc)) {
      mermaid.initialize({startOnLoad: false, theme: isDark() ? "dark" : "neutral"});
      mermaid.run({querySelector: "#mandoc .mermaid"}).catch(function () {});
    }
    var target = S.man.hash && document.getElementById(S.man.hash);
    S.man.hash = null;
    if (target) target.scrollIntoView(); else $("main").scrollTop = 0;
  }).catch(function (e) { var d = $("#mandoc"); if (d) d.textContent = t("failed") + " (" + e.message + ")"; });
}

// ---- sounds and presets

function soundsPage() {
  var html = head("sounds", "soundsSub") + "<p class='hint'>" + esc(t("soundsSoon")) + "</p><div class='list'>";
  S.catalog.products.forEach(function (p) {
    var ud = (p.userData || {})[S.info.platform] || [];
    if (!ud.length) return;
    html += "<div class='item'><h3>" + esc(p.name) + "</h3>" + ud.map(function (u) {
      var path = expand(u.path, p.id);
      return "<div class='finding'><div class='txt'>" + esc(u.label[S.lang] || u.label.en) + "<div class='path'>" + esc(path) +
        "</div></div><button data-open='" + esc(path) + "'>" + t("openFolder") + "</button></div>";
    }).join("") + "</div>";
  });
  return html + "</div>";
}

// ---- diagnostics

function diagPage() {
  var html = head("diag", "diagSub") + "<p><button class='primary' data-diag='run'>" + t("runCheck") + "</button></p>";
  if (S.findings === "loading") return html + "<p class='soon'>" + t("loading") + "</p>";
  if (!S.findings) return html;
  if (!S.findings.length) return html + "<div class='item finding ok'><span class='dot'></span><div class='txt'>" + t("allGood") + "</div></div>";
  return html + "<div class='list'>" + S.findings.map(function (f, i) {
    var p = S.catalog.products.filter(function (x) { return x.id === f.product; })[0];
    var acts = f.fix.length ? "<button data-fix='" + i + "'" + (S.busy ? " disabled" : "") + ">" + t("fixIt") + "</button>" : "";
    if (f.code === "missing") acts = "<span class='hint'>" + t("reinstallHint") + "</span>";
    var folder = f.path.replace(/[\\/][^\\/]*$/, "");
    return "<div class='item finding " + f.level + "'><span class='dot'></span><div class='txt'><b>" + esc(p ? p.name + ": " : "") +
      "</b>" + esc(t("d_" + f.code)) + "<div class='path'>" + esc(f.path) + "</div></div>" + acts +
      "<button data-open='" + esc(folder) + "'>" + t("folder") + "</button></div>";
  }).join("") + "</div>";
}
function runDiag() {
  S.findings = "loading"; render();
  call("diagnose").then(function (f) { S.findings = f; render(); }).catch(function () { S.findings = null; render(); });
}

// ---- settings

function settingsPage() {
  if (!S.draft) S.draft = JSON.parse(JSON.stringify(S.info.settings));
  var d = S.draft, def = S.info.defaults;
  function folder(key, hintKey) {
    var cur = d[key] || def[key];
    return "<div class='row'><div class='lbl'>" + t("f_" + key) + "</div><div class='val'><div class='line'><input type='text' readonly value='" +
      esc(cur) + "' style='flex:1'><button data-pick='" + key + "'>" + t("change") + "</button>" +
      (d[key] ? "<button data-def='" + key + "'>" + t("defaultBtn") + "</button>" : "") + "</div>" +
      (hintKey ? "<span class='hint'>" + esc(t(hintKey)) + "</span>" : "") + "</div></div>";
  }
  var html = head("settings", "settingsSub") + "<div class='form'>" +
    "<div class='row'><div class='lbl'>" + t("language") + "</div><div class='val'><select id='slang'>" +
    [["en", "English"], ["cs", "Čeština"]].map(function (l) {
      return "<option value='" + l[0] + "'" + ((d.lang || "en") === l[0] ? " selected" : "") + ">" + l[1] + "</option>";
    }).join("") + "</select></div></div>" +
    "<div class='row'><div class='lbl'>" + t("theme") + "</div><div class='val'><select id='stheme'>" +
    [["", t("themeSystem")], ["dark", t("themeDark")], ["light", t("themeLight")]].map(function (o) {
      return "<option value='" + o[0] + "'" + ((d.theme || "") === o[0] ? " selected" : "") + ">" + esc(o[1]) + "</option>";
    }).join("") + "</select></div></div>" +
    folder("programs", "f_programsHint") + folder("vst3", "f_vst3Hint") + folder("clap") +
    "<p class='hint'>" + esc(t("moveNote")) + "</p>";
  if (S.info.platform === "linux") {
    html += "<div class='row'><div class='lbl'>" + t("wine") + "</div><div class='val'><span class='hint'>" + esc(t("wineHint")) + "</span>" +
      (d.wineVst3.length ? d.wineVst3.map(function (w, i) {
        return "<div class='line'><span class='path' style='flex:1'>" + esc(w) + "</span><button data-wrm='" + i + "'>" + t("remove") + "</button></div>";
      }).join("") : "<span class='soon'>" + esc(t("wineNone")) + "</span>") +
      "<div class='line'><button data-wine='find'>" + t("find") + "</button><button data-wine='add'>" + t("add") + "</button></div></div></div>";
  }
  html += "<div class='row'><div class='lbl'></div><div class='val'><label class='line'><input type='checkbox' id='scheck'" +
    (d.checkOnStart ? " checked" : "") + "> " + t("startCheck") + "</label></div></div>" +
    "<div class='row'><div class='lbl'></div><div class='val'><div class='line'><button class='primary' data-save='1'" +
    (S.busy ? " disabled" : "") + ">" + t("save") + "</button></div></div></div>" +
    "<div class='row'><div class='lbl'>" + t("center") + "</div><div class='val'><span>" + t("centerVer") + " " + esc(S.info.version) +
    "</span><div class='line'><button data-self='check'>" + t("checkSelf") + "</button><button data-open='" +
    esc(S.info.logFile.replace(/[\\/][^\\/]*$/, "")) + "'>" + t("openLog") + "</button></div><span class='hint' id='selfmsg'></span></div></div></div>";
  return html;
}

function onSettingsClick(e) {
  var b = e.target.closest("button");
  if (!b || !S.draft) return;
  var d = S.draft;
  // a folder applies at once: new installs default to it, installed products move along
  if (b.dataset.pick) call("pick_folder").then(function (p) { if (p) { d[b.dataset.pick] = p; saveFolders(); } });
  else if (b.dataset.def) { d[b.dataset.def] = null; saveFolders(); }
  else if (b.dataset.wrm) { d.wineVst3.splice(+b.dataset.wrm, 1); render(); }
  else if (b.dataset.wine === "find") call("find_wine_vst3").then(function (list) {
    list.forEach(function (w) { if (d.wineVst3.indexOf(w) < 0) d.wineVst3.push(w); }); render();
  });
  else if (b.dataset.wine === "add") call("pick_folder").then(function (p) { if (p && d.wineVst3.indexOf(p) < 0) { d.wineVst3.push(p); render(); } });
  else if (b.dataset.save) {
    d.lang = $("#slang").value;
    d.theme = $("#stheme").value;
    d.checkOnStart = $("#scheck").checked;
    startJob("settings", "save_settings", {settings: d}).then(reloadInfo);
  } else if (b.dataset.self) checkSelf(true);
}

function saveFolders() {
  var keep = S.draft, saved = JSON.parse(JSON.stringify(S.info.settings));
  ["programs", "vst3", "clap"].forEach(function (k) { saved[k] = keep[k]; });
  render();
  startJob("settings", "save_settings", {settings: saved}).then(function () {
    return call("info").then(function (info) {
      S.info = info; S.lang = info.lang;
      // other unsaved changes on the page (language, start check, Wine folders) stay in the draft
      ["programs", "vst3", "clap"].forEach(function (k) { keep[k] = info.settings[k]; });
      render();
    });
  });
}

function reloadInfo() {
  return call("info").then(function (info) {
    S.info = info; S.lang = info.lang; S.draft = null; render();
  });
}

// ---- self update

function checkSelf(manual) {
  return invoke("self_update_check").then(function (u) {
    var box = $("#selfupdate");
    if (u) {
      box.hidden = false;
      box.innerHTML = "<span>" + esc(t("selfNew")) + " " + esc(u.version) + "</span><button class='primary' id='selfgo'>" + t("selfInstall") + "</button>";
      $("#selfgo").onclick = function () { openConsole(true); call("self_update_install"); };
    } else if (manual && $("#selfmsg")) $("#selfmsg").textContent = t("selfNone");
  }).catch(function (e) { if (manual && $("#selfmsg")) $("#selfmsg").textContent = String(e); });
}

// ---- frame

function go(page) { S.page = page; render(); $("main").scrollTop = 0; }

// Dark / light: the setting, else the system's mode read by the app (Windows registry: WebView2 does not
// always report it), else what the web view says.
function themeName() {
  var pref = S.info && S.info.settings ? S.info.settings.theme : "";
  if (pref === "dark" || pref === "light") return pref;
  if (S.info && S.info.systemDark === true) return "dark";
  if (S.info && S.info.systemDark === false) return "light";
  return "";
}
function isDark() {
  var n = themeName();
  return n ? n === "dark" : matchMedia("(prefers-color-scheme: dark)").matches;
}
function applyTheme() {
  var n = themeName();
  if (n) document.documentElement.setAttribute("data-theme", n);
  else document.documentElement.removeAttribute("data-theme");
}

function render() {
  applyTheme();
  if (!S.info || !S.catalog) return;
  document.documentElement.lang = S.lang;
  $$(".lang button").forEach(function (b) { b.classList.toggle("act", b.dataset.l === S.lang); });
  var n = updatesCount();
  $$("#nav a").forEach(function (a) {
    a.classList.toggle("act", a.dataset.page === S.page);
    var k = updatesOn(a.dataset.page);
    a.innerHTML = esc(t(a.dataset.page)) + (k ? "<span class='badge'>" + k + "</span>" : "");
  });
  $("#ver").textContent = "v" + S.info.version;
  $("#ctoggle").textContent = ($("#console").classList.contains("closed") ? "▸ " : "▾ ") + t("console");
  $("#ccopy").textContent = t("copy");
  $("#cfile").textContent = t("log");
  $("#cclear").textContent = t("clear");
  if (!$("#cstatus").textContent) $("#cstatus").textContent = t("idle");
  // keep the manual where it is when only a job's state changes
  if (S.page === "manuals" && $("#mandoc") && render.lastPage === "manuals" && render.lastLang === S.lang && !render.force) return;
  render.lastPage = S.page; render.lastLang = S.lang; render.force = false;
  $("#page").innerHTML = pages[S.page]();
}

$("#nav").onclick = function (e) { var a = e.target.closest("a[data-page]"); if (a) go(a.dataset.page); };
$$(".lang button").forEach(function (b) {
  b.onclick = function () {
    S.lang = b.dataset.l;
    // an open Settings page shows (and saves) the language from its draft
    if (S.draft) S.draft.lang = S.lang;
    render();
    // remembered without a job: only the language changes
    var s = JSON.parse(JSON.stringify(S.info.settings)); s.lang = S.lang;
    if (!S.busy) invoke("save_settings", {settings: s}).then(function () { S.info.settings.lang = S.lang; }).catch(function () {});
  };
});
$("#page").addEventListener("click", function (e) {
  var x = e.target.closest("[data-man]");
  if (x) { S.man.page = x.dataset.man || null; S.man.hash = x.dataset.hash || null; render.force = true; render(); return; }
  var o = e.target.closest("[data-open]");
  if (o) { call("open_path", {path: o.dataset.open}); return; }
  var d = e.target.closest("[data-diag]");
  if (d) { runDiag(); return; }
  var f = e.target.closest("[data-fix]");
  if (f) { startJob("diagnostics", "fix", {index: +f.dataset.fix}).then(runDiag); return; }
  if (S.page === "settings") onSettingsClick(e);
  else onCardClick(e);
});
// links never navigate the app window away: they open in the browser
document.addEventListener("click", function (e) {
  var a = e.target.closest("a[href]");
  if (!a) return;
  var h = a.getAttribute("href");
  if (/^https:\/\//i.test(h)) { e.preventDefault(); call("open_url", {url: h}); }
  else if (!/^#/.test(h)) e.preventDefault();
});

// ---- start

call("info").then(function (info) {
  S.info = info; S.lang = info.lang;
  openConsole(false);
  return call("catalog", {refresh: true});
}).then(function (c) {
  S.catalog = c;
  return call("installed");
}).then(function (r) {
  S.installed = r;
  render();
  loadLatest(false);
  invoke("detect_installed").then(function (d) { S.detected = d; render(); }).catch(function () {});
  if (S.info.settings.checkOnStart) checkSelf(false);
  if (S.info.startUninstall) {
    var p = S.catalog.products.filter(function (x) { return x.id === S.info.startUninstall; })[0];
    if (p) { go(pageOf(p)); uninstallDialog(p.id); }
  }
});
})();
