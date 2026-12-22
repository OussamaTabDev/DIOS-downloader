/* Batiie – the script of a window of its own (not the main window).
   It closes the window when the page says so, asks the page what to do before the
   operating system closes it, and keeps the title and the look up to date. */
(() => {
  'use strict';
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const boot = (() => { try { return JSON.parse($('#batiie-boot').textContent); } catch (_) { return {}; } })();
  const ipc = (m) => { try { if (window.ipc) window.ipc.postMessage(m); else if (window.opener || history.length <= 1) window.close(); } catch (_) {} };
  const ajax = (method, url, values) => htmx.ajax(method, url, { source: 'body', swap: 'none', values: values || {} });
  let tabGroupSeq = 0;
  const focusable = (root) => $$('button:not([disabled]),input:not([disabled]):not(.tabr),select:not([disabled]),textarea:not([disabled]),a[href],[tabindex]:not([tabindex="-1"])', root)
    .filter((el) => el.offsetParent !== null || el === document.activeElement);
  const enhanceTabs = (root = document) => {
    $$('.tabs,.ptabs', root).forEach((tabs) => {
      if (tabs.dataset.a11yTabs) return;
      tabs.dataset.a11yTabs = `batiie-tabs-${++tabGroupSeq}`;
      const radios = $$('.tabr', tabs);
      const labels = $$('.tablist > label,.fl-tabs > label', tabs);
      const panels = $$('.tabpanel,.ppanel', tabs);
      const sync = () => {
        radios.forEach((radio, i) => {
          const label = labels[i], panel = panels[i];
          if (!label || !panel) return;
          const groupId = tabs.dataset.a11yTabs;
          if (!label.id) label.id = `${groupId}-label-${i}`;
          if (!panel.id) panel.id = `${groupId}-panel-${i}`;
          label.setAttribute('role', 'tab');
          label.setAttribute('aria-controls', panel.id);
          label.setAttribute('aria-selected', String(radio.checked));
          label.tabIndex = radio.checked ? 0 : -1;
          panel.setAttribute('role', 'tabpanel');
          panel.setAttribute('aria-labelledby', label.id);
          panel.setAttribute('aria-hidden', String(!radio.checked));
        });
      };
      labels.forEach((label, i) => {
        label.addEventListener('click', () => requestAnimationFrame(sync));
        label.addEventListener('keydown', (e) => {
          if (!['ArrowDown', 'ArrowRight', 'ArrowUp', 'ArrowLeft', 'Home', 'End'].includes(e.key)) return;
          e.preventDefault();
          const step = e.key === 'ArrowUp' || e.key === 'ArrowLeft' ? -1 : 1;
          const next = e.key === 'Home' ? 0 : e.key === 'End' ? labels.length - 1 : (i + step + labels.length) % labels.length;
          labels[next]?.click();
          labels[next]?.focus({ preventScroll: true });
        });
      });
      radios.forEach((radio) => radio.addEventListener('change', sync));
      sync();
    });
  };
  const syncTorrentActions = () => {
    const info = $('#tor-info');
    if (info) $$('button[name="act"]').forEach((button) => { button.disabled = info.dataset.state !== 'ready'; });
  };

  // ---- the window's title follows the page
  const setTitle = () => {
    const el = $('[data-title]'); const t = el ? el.dataset.title : document.title;
    if (t) { document.title = t; ipc('title:' + t); }
  };
  setTitle();

  // ---- closing
  // the operating system's close button: the page decides first (cancel a new download, stop
  // a running one), then the window goes
  const target = () => $('[data-onclose]');
  let closing = false;
  window.batiieBeforeClose = () => {
    if (closing) return;
    closing = true;
    const el = target(); const url = el && el.dataset.onclose;
    if (!url) { ipc('close'); return; }
    document.body.setAttribute('aria-busy', 'true');
    fetch(url, { method: 'POST', headers: { 'X-Batiie': '1' } }).catch(() => {}).finally(() => ipc('close'));
  };
  // Cancel / the "x" of the dialog: the same as the system button
  document.addEventListener('click', (e) => {
    if (e.target.closest('[data-close]')) { e.preventDefault(); window.batiieBeforeClose(); }
  });
  // the server finished with the window
  const closeNow = (id) => { const d = $('dialog.dlg'); if (!id || !d || d.id === id || document.body.dataset.label === id) ipc('close'); };
  document.body.addEventListener('dlgClose', (e) => closeNow(typeof e.detail === 'string' ? e.detail : (e.detail && e.detail.value)));
  document.body.addEventListener('htmx:sseBeforeMessage', (e) => {
    const type = String(e.detail.type || '').replace(/^batiie-/, '');
    if (type === 'close') { e.preventDefault(); closeNow(e.detail.data); }
  });
  // Keep keyboard focus inside a child window and make the tab strip usable without a mouse.
  document.addEventListener('keydown', (e) => {
    const dialog = $('dialog.dlg');
    if (dialog && e.key === 'Tab') {
      const items = focusable(dialog);
      if (items.length) {
        const current = items.indexOf(document.activeElement);
        const next = current < 0 ? (e.shiftKey ? items.length - 1 : 0) : (e.shiftKey ? (current === 0 ? items.length - 1 : current - 1) : (current + 1) % items.length);
        e.preventDefault();
        items[next].focus({ preventScroll: true });
      }
      return;
    }
    if (e.key === 'Escape' && dialog) { e.preventDefault(); window.batiieBeforeClose(); }
  });

  // ---- the look
  const applyLook = (s) => {
    if (!s) return;
    const [theme, fs, family, lang] = s.split('|');
    const h = document.documentElement;
    h.dataset.theme = theme;
    document.querySelector('link[rel="icon"]')?.setAttribute('href', theme === '1' || theme === '5' ? '/static/logo-dark.svg' : '/static/logo.svg');
    h.style.setProperty('--fs', String(Math.min(2, Math.max(0.7, (+fs || 100) / 100))));
    if (family) h.style.setProperty('--font', "'" + family.replace(/[^\w \-]/g, '') + "',system-ui,sans-serif"); else h.style.removeProperty('--font');
    if (lang && lang !== h.lang) location.reload();
  };
  document.body.addEventListener('htmx:oobAfterSwap', (e) => {
    const old = e.detail.target || e.target; const t = old && old.id ? document.getElementById(old.id) : null;
    if (t && t.id === 'look') applyLook(t.dataset.look);
  });

  // Keep expanded connection details open across live status refreshes.
  let downloadDetailsOpen = false;
  document.body.addEventListener('htmx:beforeSwap', (e) => {
    if (e.detail.target?.id !== 'pw-live' || !$('[data-label^="pg-"]')) return;
    const details = $('#pw-details');
    if (details) downloadDetailsOpen = details.open;
  });
  document.body.addEventListener('htmx:afterSwap', (e) => {
    if (e.detail.target?.id !== 'pw-live' || !$('[data-label^="pg-"]')) return;
    const details = $('#pw-details');
    if (details) details.open = downloadDetailsOpen;
  });

  // ---- helpers the dialogs use (the same as in the main window)
  const syncDeps = (root) => $$('[data-enable]', root || document).forEach((el) => {
    const src = $(el.dataset.enable); if (!src) return;
    const on = src.type === 'checkbox' ? src.checked : !!src.value;
    $$('input,select,textarea,button', el).forEach((c) => { if (c !== src) c.disabled = !on; });
    el.classList.toggle('disabled', !on);
  });
  syncDeps();
  document.addEventListener('change', () => syncDeps());
  document.body.addEventListener('htmx:afterSettle', () => { syncDeps(); syncTorrentActions(); enhanceTabs(); });
  document.addEventListener('click', (e) => {
    const b = e.target.closest('[data-checkall]'); if (b) {
      let changed = false;
      $$(b.dataset.checkall).forEach((c) => { const checked = b.dataset.state !== '0'; if (c.checked !== checked) { c.checked = checked; changed = true; } });
      if (changed) { const list = b.closest('.tor-file-list'); if (list) htmx.trigger(list, 'change'); }
    }
    const c = e.target.closest('[data-clear]');
    if (c) { const i = $(c.dataset.clear); if (i) { i.value = ''; htmx.trigger(i, 'change'); } }
  });
  document.addEventListener('click', (e) => {
    const c = e.target.closest('[data-clear]'); if (c) { const i = $(c.dataset.clear); if (i) { i.value = ''; htmx.trigger(i, 'change'); } }
    const a = e.target.closest('a[data-ext]'); if (a) { e.preventDefault(); ajax('POST', '/act/openurl', { url: a.dataset.ext }); }
    const cp = e.target.closest('[data-copy],[data-copy-from]');
    if (cp && navigator.clipboard) {
      const value = cp.dataset.copyFrom ? $(cp.dataset.copyFrom)?.value : cp.dataset.copy;
      if (value) navigator.clipboard.writeText(value).then(() => {
        let host = $('.toasts');
        if (!host) { host = document.createElement('div'); host.className = 'toasts'; document.body.append(host); }
        const message = document.createElement('div'); message.className = 'toast'; message.textContent = boot.copied || 'Copied'; host.append(message);
        window.setTimeout(() => { message.classList.add('out'); window.setTimeout(() => message.remove(), 250); }, 1500);
      }).catch(() => {});
    }
  });
  document.body.addEventListener('htmx:afterSettle', (e) => { const t = e.detail.elt || e.target; if (t && t.dataset && t.dataset.fire) htmx.trigger(t, 'change'); });
  // Enter in a text box = the main button of the form
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && e.target.matches('input.in[type=text],input.in[type=password],input.in.num')) {
      const f = e.target.closest('form'); if (f && !e.target.closest('[data-noenter]')) { e.preventDefault(); const b = f.querySelector('[data-enter]') || f.querySelector('button.primary[type=submit]'); if (b) b.click(); }
    }
  });
  // dialogs that open other dialogs (a button with hx-target #modal-host): the server opens the window
  enhanceTabs();
  syncTorrentActions();
  const first = $('dialog.dlg [autofocus], dialog.dlg input.in:not([readonly]), dialog.dlg textarea.in');
  if (first) { first.focus({ preventScroll: true }); if (first.tagName === 'INPUT' && first.type === 'text' && first.dataset.noselect === undefined && first.select) first.select(); }
})();
