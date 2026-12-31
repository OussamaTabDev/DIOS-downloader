/* Batiie – the little bit of script around htmx:
   dialogs, menus, keyboard, column resizing, drag & drop. Everything that
   changes data is an htmx request; this file only does what a browser needs. */
(() => {
  'use strict';
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const boot = (() => { try { return JSON.parse($('#batiie-boot').textContent); } catch (_) { return {}; } })();
  const ajax = (method, url, values, opts = {}) =>
    htmx.ajax(method, url, Object.assign({ source: '#list', swap: 'none', values: values || {} }, opts));
  const dialogGet = (url) => htmx.ajax('GET', url, { source: '#list', target: '#modal-host', swap: 'beforeend' });
  const inField = (t) => t && (t.closest('input,textarea,select,[contenteditable=true]') !== null);
  const focusable = (root) => $$('button:not([disabled]),input:not([disabled]):not(.tabr),select:not([disabled]),textarea:not([disabled]),a[href],[tabindex]:not([tabindex="-1"])', root)
    .filter((el) => el.offsetParent !== null || el === document.activeElement);
  const modalOpen = () => $('dialog[open][data-modal]') !== null;
  let tabGroupSeq = 0;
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
  const syncTorrentActions = (root = document) => {
    const dialog = root.closest && root.closest('dialog');
    const scope = root.matches && root.matches('dialog') ? root : (dialog || root);
    const info = $('#tor-info', scope);
    if (!info) return;
    $$('button[name="act"]', scope).forEach((button) => { button.disabled = info.dataset.state !== 'ready'; });
  };
  const invalidateTorrentPreview = (target) => {
    const form = target.closest && target.closest('#tor-form');
    if (!form || !target.matches('input[name="mode"],input[name="magnet"],input[name="torrent_path"]')) return;
    const revision = $('#tor-source-rev', form);
    if (revision) revision.value = String((Number(revision.value) || 0) + 1);
    const info = $('#tor-info', form);
    if (info) { info.dataset.state = 'stale'; info.setAttribute('aria-busy', 'true'); }
    syncTorrentActions(form);
  };
  document.addEventListener('input', (e) => invalidateTorrentPreview(e.target), true);
  document.addEventListener('change', (e) => invalidateTorrentPreview(e.target), true);

  /* ------------------------------------------------------- compact navigation */
  const appShell = $('#app');
  const categoryToggle = $('#category-toggle');
  const setCategoriesOpen = (open) => {
    if (!appShell || !categoryToggle) return;
    appShell.classList.toggle('side-open', open);
    categoryToggle.setAttribute('aria-expanded', String(open));
  };
  categoryToggle?.addEventListener('click', () => setCategoriesOpen(!appShell.classList.contains('side-open')));
  document.addEventListener('click', (e) => {
    if (!appShell || !appShell.classList.contains('side-open')) return;
    if (e.target.closest('#category-toggle')) return;
    if (e.target.closest('#sidebar [hx-post="/view"]')) { setCategoriesOpen(false); return; }
    if (!e.target.closest('#sidebar')) setCategoriesOpen(false);
  });

  /* ------------------------------------------------------------ dialogs */
  const host = $('#modal-host');
  const closedByServer = new WeakSet();
  const show = (d) => {
    if (d.dataset.shown) return;
    const twin = $$('dialog[data-modal]', host).find((o) => o !== d && o.id === d.id && o.dataset.keep !== undefined);
    if (twin) { d.remove(); const f = twin.querySelector('input.in'); if (f) f.focus(); return; }
    const restore = document.activeElement;
    d.dataset.shown = '1';
    // the same window twice: the older one goes
    $$('dialog[data-modal]', host).forEach((o) => { if (o !== d && o.id === d.id) { closedByServer.add(o); o.close(); o.remove(); } });
    d.addEventListener('close', () => {
      const url = d.dataset.onclose;
      if (url && !closedByServer.has(d)) htmx.ajax('POST', url, { source: '#list', swap: 'none' });
      d.remove();
      if (restore && restore.isConnected && typeof restore.focus === 'function') restore.focus({ preventScroll: true });
    });
    d.showModal();
    syncTorrentActions(d);
    enhanceTabs(d);
    const first = d.querySelector('[autofocus]') || d.querySelector('input.in:not([type=hidden]):not([readonly]),textarea.in,select.in');
    if (first) { first.focus({ preventScroll: true }); if (first.select && first.tagName === 'INPUT' && first.type === 'text' && first.dataset.noselect === undefined) first.select(); }
  };
  new MutationObserver((muts) => {
    for (const m of muts) m.addedNodes.forEach((n) => {
      if (n.nodeType === 1 && n.matches && n.matches('dialog[data-modal]')) show(n);
    });
  }).observe(host, { childList: true });
  const closeDialog = (id) => {
    const d = document.getElementById(id);
    if (d && d.tagName === 'DIALOG') { closedByServer.add(d); d.close(); d.remove(); }
  };
  const closeFloat = (d) => {
    if (!d) return;
    const url = d.dataset?.onclose;
    if (url) htmx.ajax('POST', url, { source: '#list', swap: 'none' });
    d.remove();
  };
  document.body.addEventListener('dlgClose', (e) => closeDialog(typeof e.detail === 'string' ? e.detail : (e.detail && e.detail.value)));
  document.addEventListener('click', (e) => {
    const x = e.target.closest('[data-close]');
    if (x) { const d = x.closest('dialog,.float'); if (d) { d.tagName === 'DIALOG' ? d.close() : closeFloat(d); } }
    const f = e.target.closest('[data-focus]');
    if (f) { const t = $(f.dataset.focus); closeMenus(); if (t) t.focus(); }
  });
  // clicking the dark area around a dialog does not close it (a slip would lose typing)

  /* ------------------------------------------------------------ alerts and toasts */
  const alertBox = (text) => {
    const d = document.createElement('dialog');
    d.className = 'dlg small'; d.dataset.modal = ''; d.id = 'alert-' + Date.now();
    // built node by node: the message can carry a file name with < or & in it
    const head = document.createElement('div'); head.className = 'dlg-head';
    const title = document.createElement('span'); title.className = 'dlg-title'; title.textContent = boot.notice || 'Batiie';
    head.appendChild(title);
    const body = document.createElement('div'); body.className = 'dlg-body ask';
    const box = document.createElement('div'); box.className = 'ask-t sel-text';
    String(text).split('\n').forEach((l) => {
      const p = document.createElement('p');
      if (l) p.textContent = l; else p.innerHTML = '&nbsp;';
      box.appendChild(p);
    });
    body.appendChild(box);
    const foot = document.createElement('div'); foot.className = 'dlg-foot';
    const ok = document.createElement('button'); ok.type = 'button'; ok.className = 'btn primary'; ok.setAttribute('data-close', ''); ok.autofocus = true;
    ok.textContent = boot.ok || 'OK';
    foot.appendChild(ok);
    d.append(head, body, foot);
    host.appendChild(d);
  };
  const toast = (text) => {
    const el = document.createElement('div');
    el.className = 'toast'; el.textContent = text;
    $('#toasts').appendChild(el);
    setTimeout(() => { el.classList.add('out'); setTimeout(() => el.remove(), 300); }, 3200);
  };

  /* ------------------------------------------------------------ live connection */
  document.body.addEventListener('htmx:sseBeforeMessage', (e) => {
    const type = String(e.detail.type || '').replace(/^batiie-/, ''), data = e.detail.data;
    if (type === 'ui') return;
    e.preventDefault();
    if (type === 'open') {
      if (data === 'reload') location.reload();
      else dialogGet(data);
    } else if (type === 'alert') alertBox(data);
    else if (type === 'toast') toast(data);
    else if (type === 'close') closeDialog(data);
  });
  // the look: theme, text size, language
  document.body.addEventListener('htmx:oobAfterSwap', (e) => {
    const old = e.detail.target || e.target;
    const id = old && old.id;
    // the element that was swapped in (the detail may still point at the one that went)
    const t = (id && document.getElementById(id)) || (old && old.dataset && old.dataset.look ? old : null);
    if (t && id === 'look') applyLook(t.dataset.look);
    if (t && id === 'title' && t.dataset.title) document.title = t.dataset.title;
    syncTorrentActions(document);
    if (id === 'tb-btns' && openMenu?.dataset.menu === 'tools') {
      openMenu = $('.tb-tools');
      if (openMenu && !drop.hidden) {
        openMenu.classList.add('open');
        openMenu.setAttribute('aria-expanded', 'true');
        placeDrop();
      }
    }
  });
  document.body.addEventListener('htmx:afterSettle', () => { syncTorrentActions(document); enhanceTabs(document); });
  const applyLook = (s) => {
    if (!s) return;
    const [theme, fs, family, lang, bg, bgs] = s.split('|');
    const h = document.documentElement;
    h.dataset.theme = theme;
    document.querySelector('link[rel="icon"]')?.setAttribute('href', theme === '1' || theme === '5' ? '/static/logo-dark.svg' : '/static/logo.svg');
    h.style.setProperty('--fs', String(Math.min(2, Math.max(0.7, (+fs || 100) / 100))));
    h.style.setProperty('--bgs', String(Math.min(0.8, (+bgs || 45) / 100)));
    if (family) h.style.setProperty('--font', "'" + family.replace(/[^\w \-]/g, '') + "',system-ui,sans-serif"); else h.style.removeProperty('--font');
    if (lang && lang !== h.lang) { location.reload(); return; }
    const img = $('.bgimg');
    if (bg && !img) { const d = document.createElement('div'); d.className = 'bgimg'; d.style.backgroundImage = 'url(/bg?' + Date.now() + ')'; document.body.prepend(d); }
    else if (!bg && img) img.remove();
  };

  /* ------------------------------------------------------------ menus */
  const drop = $('#menu-drop'), ctx = $('#ctx');
  // hidden, not emptied: a request started from a menu item still needs that element to
  // exist when its answer arrives (htmx looks up the target from it)
  const closeMenus = () => {
    drop.hidden = true; ctx.hidden = true;
    $$('.mt.open').forEach((b) => { b.classList.remove('open'); b.setAttribute('aria-expanded', 'false'); });
  };
  let openMenu = null;
  const place = (menu, x, y) => {
    const m = menu.getBoundingClientRect(), w = innerWidth, h = innerHeight;
    if (x + m.width > w - 6) x = Math.max(6, w - m.width - 6);
    if (y + m.height > h - 6) y = Math.max(6, h - m.height - 6);
    menu.style.left = x + 'px'; menu.style.top = y + 'px';
  };
  const placeDrop = () => {
    const menu = drop.firstElementChild;
    if (!menu || !openMenu) return;
    const r = openMenu.getBoundingClientRect();
    menu.style.left = '0px'; menu.style.top = '0px';
    const rtl = getComputedStyle(document.documentElement).direction === 'rtl';
    place(menu, rtl ? r.right - menu.getBoundingClientRect().width : r.left, r.bottom + 2);
  };
  addEventListener('resize', () => { if (!drop.hidden) placeDrop(); });
  document.body.addEventListener('htmx:afterSwap', (e) => {
    const t = e.detail.target;
    if (t === drop) { drop.hidden = !openMenu; if (!openMenu) return; }
    if (t === ctx) ctx.hidden = false;
    if (t === drop && openMenu) {
      placeDrop();
      const first = $('.mi:not(.off)', drop);
      if (first) first.focus({ preventScroll: true });
    }
    if (t === ctx) { const menu = ctx.firstElementChild; if (menu) place(menu, +menu.dataset.x, +menu.dataset.y); }
  });
  // one delegated listener: the menus are replaced on every request, a listener on the
  // submenu item itself would sit on an element that is already gone
  document.addEventListener('mouseover', (e) => {
    const li = e.target.closest('.menu .has-sub');
    if (!li) return;
    const sm = li.querySelector('.submenu'); if (!sm) return;
    li.classList.remove('flip', 'up');
    const r = li.getBoundingClientRect(), w = sm.offsetWidth || 220, hh = sm.scrollHeight || 200;
    const rtl = getComputedStyle(document.documentElement).direction === 'rtl';
    if (rtl ? r.left - w < 4 : r.right + w > innerWidth - 4) li.classList.add('flip');
    if (r.top + hh > innerHeight - 6) li.classList.add('up');
  });
  document.addEventListener('click', (e) => {
    const mt = e.target.closest('.mt');
    if (mt) {
      if (openMenu === mt) { closeMenus(); openMenu = null; mt.focus({ preventScroll: true }); e.stopPropagation(); e.preventDefault(); return; }
      closeMenus(); openMenu = mt; mt.classList.add('open'); mt.setAttribute('aria-expanded', 'true');
      return;
    }
    const subTrigger = e.target.closest('.menu .mi.has-sub');
    if (subTrigger && !e.target.closest('.submenu .mi')) return;
    if (e.target.closest('.menu .mi')) {
      if (!e.target.closest('[data-focus]')) openMenu?.focus({ preventScroll: true });
      setTimeout(() => { closeMenus(); openMenu = null; }, 0);
      return;
    }
    if (!e.target.closest('.menu')) { closeMenus(); openMenu = null; }
  }, true);
  document.addEventListener('mouseover', (e) => {
    const mt = e.target.closest('.mt');
    if (mt && openMenu && mt !== openMenu) mt.click();
  });
  addEventListener('blur', () => { closeMenus(); openMenu = null; });

  /* ------------------------------------------------------------ the list */
  const list = $('#list');
  const rowOf = (e) => e.target.closest('.row');
  const selectionBox = document.createElement('div');
  selectionBox.className = 'selection-box';
  selectionBox.hidden = true;
  document.body.appendChild(selectionBox);
  let pendingSelection = null, dragSelection = null, suppressListClick = false;
  const selectedInBox = (x, y, state) => {
    const scroll = $('#lscroll').getBoundingClientRect();
    const header = $('#lhead').getBoundingClientRect();
    const left = Math.max(Math.min(state.x, x), scroll.left);
    const right = Math.min(Math.max(state.x, x), scroll.right);
    const top = Math.max(Math.min(state.y, y), scroll.top, header.bottom);
    const bottom = Math.min(Math.max(state.y, y), scroll.bottom);
    selectionBox.style.left = left + 'px';
    selectionBox.style.top = top + 'px';
    selectionBox.style.width = Math.max(0, right - left) + 'px';
    selectionBox.style.height = Math.max(0, bottom - top) + 'px';
    const ids = [];
    if (right >= left && bottom >= top) {
      $$('.row', list).forEach((row) => {
        const r = row.getBoundingClientRect();
        const hit = r.right >= left && r.left <= right && r.bottom >= top && r.top <= bottom;
        const id = row.dataset.id;
        row.classList.toggle('sel', state.base.has(id) || hit);
        row.setAttribute('aria-selected', String(state.base.has(id) || hit));
        if (hit) ids.push(id);
      });
    } else {
      $$('.row', list).forEach((row) => {
        const id = row.dataset.id;
        row.classList.toggle('sel', state.base.has(id));
        row.setAttribute('aria-selected', String(state.base.has(id)));
      });
    }
    return ids;
  };
  document.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || e.isPrimary === false || inField(e.target) || e.target.closest('.rq')) return;
    if (e.target.closest('#list') !== list) return;
    const ctrl = e.ctrlKey || e.metaKey;
    const original = new Set($$('.row.sel', list).map((row) => row.dataset.id));
    pendingSelection = {
      pointerId: e.pointerId, x: e.clientX, y: e.clientY, ctrl,
      anchor: rowOf(e)?.dataset.id || '',
      original,
      base: ctrl ? original : new Set(),
    };
  }, true);
  document.addEventListener('pointermove', (e) => {
    if (pendingSelection && pendingSelection.pointerId === e.pointerId) {
      if (Math.hypot(e.clientX - pendingSelection.x, e.clientY - pendingSelection.y) < 4) return;
      dragSelection = pendingSelection;
      pendingSelection = null;
      list.setPointerCapture(e.pointerId);
      selectionBox.hidden = false;
    }
    if (!dragSelection || dragSelection.pointerId !== e.pointerId) return;
    selectedInBox(e.clientX, e.clientY, dragSelection);
    e.preventDefault();
  }, true);
  document.addEventListener('pointerup', (e) => {
    if (pendingSelection && pendingSelection.pointerId === e.pointerId) { pendingSelection = null; return; }
    if (!dragSelection || dragSelection.pointerId !== e.pointerId) return;
    const state = dragSelection;
    const ids = selectedInBox(e.clientX, e.clientY, state);
    const endRow = document.elementFromPoint(e.clientX, e.clientY)?.closest('.row');
    const anchor = state.anchor || ids[0] || '';
    const focus = endRow && ids.includes(endRow.dataset.id) ? endRow.dataset.id : (ids[ids.length - 1] || '');
    dragSelection = null;
    selectionBox.hidden = true;
    suppressListClick = true;
    setTimeout(() => { suppressListClick = false; }, 0);
    ajax('POST', '/sel/drag', { ids: ids.join(','), anchor, focus, ctrl: state.ctrl ? 1 : 0 });
  }, true);
  document.addEventListener('pointercancel', (e) => {
    if (pendingSelection && pendingSelection.pointerId === e.pointerId) pendingSelection = null;
    if (!dragSelection || dragSelection.pointerId !== e.pointerId) return;
    $$('.row', list).forEach((row) => {
      const selected = dragSelection.original.has(row.dataset.id);
      row.classList.toggle('sel', selected);
      row.setAttribute('aria-selected', String(selected));
    });
    dragSelection = null;
    selectionBox.hidden = true;
  }, true);
  document.addEventListener('click', (e) => {
    if (suppressListClick) { suppressListClick = false; e.preventDefault(); return; }
    // the small buttons that show when the pointer is over a line
    const q = e.target.closest('.rq');
    if (q) { e.stopPropagation(); e.preventDefault(); ajax('POST', q.dataset.act, { id: q.closest('.row').dataset.id }); return; }
    const row = rowOf(e);
    if (row && list.contains(row)) {
      row.focus({ preventScroll: true });
      ajax('POST', '/sel/click', { id: row.dataset.id, ctrl: e.ctrlKey || e.metaKey ? 1 : 0, shift: e.shiftKey ? 1 : 0 });
    }
  });
  document.addEventListener('dblclick', (e) => {
    const row = rowOf(e);
    if (row && list.contains(row)) ajax('POST', '/act/activate', { id: row.dataset.id });
  });
  document.addEventListener('contextmenu', (e) => {
    const row = rowOf(e);
    if (row && list.contains(row)) {
      e.preventDefault(); closeMenus(); openMenu = null;
      htmx.ajax('POST', '/ctx', { source: '#list', target: '#ctx', swap: 'innerHTML', values: { id: row.dataset.id, x: e.clientX, y: e.clientY } });
    } else if (!inField(e.target)) e.preventDefault();
  });

  /* ------------------------------------------------------------ keyboard */
  document.addEventListener('keydown', (e) => {
    const menu = e.target.closest('.menu');
    if (menu) {
      const items = $$('.mi:not(.off)', menu).filter((item) => item.offsetParent !== null);
      const current = items.indexOf(e.target.closest('.mi'));
      if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) {
        e.preventDefault();
        const step = e.key === 'ArrowUp' ? -1 : 1;
        const next = e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : (current + step + items.length) % items.length;
        items[next]?.focus({ preventScroll: true });
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        closeMenus();
        openMenu?.focus({ preventScroll: true });
        openMenu = null;
        return;
      }
      if (e.key === 'ArrowRight' && current >= 0 && items[current].classList.contains('has-sub')) {
        e.preventDefault();
        const first = $('.mi:not(.off)', items[current].querySelector('.submenu'));
        first?.focus({ preventScroll: true });
        return;
      }
      if (e.key === 'ArrowLeft' && e.target.closest('.submenu')) {
        e.preventDefault();
        e.target.closest('.submenu').parentElement?.focus({ preventScroll: true });
        return;
      }
      if ((e.key === 'Enter' || e.key === ' ') && current >= 0 && !items[current].classList.contains('has-sub')) {
        e.preventDefault();
        items[current].click();
        return;
      }
      return;
    }
    const activeDialog = e.target.closest('dialog[open][data-modal]') || $('dialog[open][data-modal]');
    if (activeDialog && e.key === 'Tab') {
      const items = focusable(activeDialog);
      if (items.length) {
        const current = items.indexOf(document.activeElement);
        const next = current < 0 ? (e.shiftKey ? items.length - 1 : 0) : (e.shiftKey ? (current === 0 ? items.length - 1 : current - 1) : (current + 1) % items.length);
        e.preventDefault();
        items[next].focus({ preventScroll: true });
      }
      return;
    }
    if (e.key === 'Escape') {
      if (appShell && appShell.classList.contains('side-open')) { setCategoriesOpen(false); e.preventDefault(); return; }
      if (!drop.hidden && drop.firstChild || !ctx.hidden && ctx.firstChild) { closeMenus(); openMenu = null; e.preventDefault(); }
      return;
    }
    if (modalOpen()) return;
    const commandControl = e.target.closest('button,a,select,textarea,input,[role="menuitem"],[role="tab"],[contenteditable="true"]');
    if (commandControl) return;
    const typing = inField(e.target);
    const mod = e.ctrlKey || e.metaKey;
    const k = e.key;
    if (mod && !e.altKey) {
      if (k === 'n' || k === 'N') { e.preventDefault(); dialogGet('/dlg/add'); return; }
      if (k === 'f' || k === 'F') { e.preventDefault(); dialogGet('/dlg/find'); return; }
      if (typing) return;
      if (k === 'v' || k === 'V') { e.preventDefault(); ajax('POST', '/act/paste'); return; }
      if (k === 'a' || k === 'A') { e.preventDefault(); ajax('POST', '/sel/all'); return; }
      if (k === ',') { e.preventDefault(); dialogGet('/dlg/settings'); return; }
      return;
    }
    if (typing) return;
    if (k === 'F1' || (k === '?' && !mod)) { e.preventDefault(); dialogGet('/dlg/shortcuts'); return; }
    if (k === 'F3') { e.preventDefault(); ajax('POST', '/act/findnext'); return; }
    if (k === 'Delete') { e.preventDefault(); ajax('POST', '/act/delete'); return; }
    if (k === 'Enter') {
      const row = e.target.closest('.row') || $('.row.foc');
      if (row && row.dataset.id) { e.preventDefault(); ajax('POST', '/act/activate', { id: row.dataset.id }); }
      return;
    }
    const map = { ArrowUp: 'up', ArrowDown: 'down', Home: 'home', End: 'end', PageUp: 'pgup', PageDown: 'pgdn' };
    if (map[k]) {
      e.preventDefault();
      ajax('POST', '/sel/key', { k: map[k], shift: e.shiftKey ? 1 : 0 });
      requestAnimationFrame(() => setTimeout(() => { const f = $('.row.foc'); if (f) { f.scrollIntoView({ block: 'nearest' }); f.focus({ preventScroll: true }); } }, 60));
    }
  });

  /* ------------------------------------------------------------ columns: resize and move */
  let drag = null;
  const setCols = (key, w) => {
    const head = $('#lhead'); if (!head) return;
    const keys = $$('.hc', head).map((c) => c.dataset.key);
    const cols = getComputedStyle(head).gridTemplateColumns.split(' ').map((v) => parseFloat(v));
    const i = keys.indexOf(key); if (i < 0) return;
    cols[i] = w;
    const val = cols.map((v) => Math.round(v) + 'px').join(' ');
    const total = cols.reduce((a, b) => a + b, 0);
    [head, list].forEach((el) => { el.style.setProperty('--cols', val); el.style.minWidth = total + 'px'; });
  };
  document.addEventListener('pointerdown', (e) => {
    const rs = e.target.closest('.rs');
    if (rs) {
      e.preventDefault(); e.stopPropagation();
      const cell = rs.parentElement;
      drag = { type: 'col', key: rs.dataset.key, x: e.clientX, w: cell.getBoundingClientRect().width, rtl: getComputedStyle(document.documentElement).direction === 'rtl', el: rs };
      rs.classList.add('drag'); rs.setPointerCapture(e.pointerId);
      return;
    }
    const sp = e.target.closest('#split');
    if (sp) {
      e.preventDefault();
      drag = { type: 'side', x: e.clientX, w: $('.side').getBoundingClientRect().width, rtl: getComputedStyle(document.documentElement).direction === 'rtl', el: sp };
      sp.classList.add('drag'); sp.setPointerCapture(e.pointerId);
    }
  }, true);
  document.addEventListener('pointermove', (e) => {
    if (!drag) return;
    const dx = (e.clientX - drag.x) * (drag.rtl ? -1 : 1);
    if (drag.type === 'col') setCols(drag.key, Math.max(36, Math.min(2000, drag.w + dx)));
    else $('.main').style.setProperty('--side-w', Math.max(150, Math.min(520, drag.w + dx)) + 'px');
  });
  document.addEventListener('pointerup', () => {
    if (!drag) return;
    const d = drag; drag = null; d.el.classList.remove('drag');
    if (d.type === 'col') {
      const head = $('#lhead'), keys = $$('.hc', head).map((c) => c.dataset.key);
      const w = parseFloat(getComputedStyle(head).gridTemplateColumns.split(' ')[keys.indexOf(d.key)]);
      ajax('POST', '/cols/width', { key: d.key, w: Math.round(w) });
    } else { try { localStorage.setItem('side', $('.main').style.getPropertyValue('--side-w')); } catch (_) {} }
  });
  document.addEventListener('click', (e) => { if (e.target.closest('.rs')) { e.stopPropagation(); e.preventDefault(); } }, true);
  try { const s = localStorage.getItem('side'); if (s) $('.main').style.setProperty('--side-w', s); } catch (_) {}
  // move a column by dragging its title
  let moving = null;
  document.addEventListener('dragstart', (e) => {
    const hc = e.target.closest && e.target.closest('.hc');
    if (hc) { moving = hc.dataset.key; e.dataTransfer.setData('application/x-batiie-col', moving); e.dataTransfer.effectAllowed = 'move'; }
  });
  document.addEventListener('dragover', (e) => {
    if (!moving) return;
    const hc = e.target.closest('.hc'); $$('.hc.dragover').forEach((c) => c.classList.remove('dragover'));
    if (hc && hc.dataset.key !== moving) { e.preventDefault(); hc.classList.add('dragover'); }
  });
  document.addEventListener('drop', (e) => {
    if (!moving) return;
    const hc = e.target.closest('.hc');
    if (hc && hc.dataset.key !== moving) { e.preventDefault(); e.stopPropagation(); ajax('POST', '/cols/move', { key: moving, before: hc.dataset.key }); }
    $$('.hc.dragover').forEach((c) => c.classList.remove('dragover')); moving = null;
  }, true);
  document.addEventListener('dragend', () => { moving = null; $$('.hc.dragover').forEach((c) => c.classList.remove('dragover')); });

  /* ------------------------------------------------------------ drag & drop onto the window */
  let depth = 0;
  const hasStuff = (e) => e.dataTransfer && Array.from(e.dataTransfer.types || []).some((t) => t === 'Files' || t === 'text/uri-list' || t === 'text/plain');
  addEventListener('dragenter', (e) => { if (hasStuff(e) && !moving) { depth++; document.body.classList.add('dragging'); } });
  addEventListener('dragleave', () => { if (depth > 0 && --depth === 0) document.body.classList.remove('dragging'); });
  addEventListener('dragover', (e) => { if (hasStuff(e) && !moving) e.preventDefault(); });
  addEventListener('drop', async (e) => {
    document.body.classList.remove('dragging'); depth = 0;
    if (moving || !e.dataTransfer) return;
    e.preventDefault();
    const files = Array.from(e.dataTransfer.files || []);
    if (files.length) {
      const tor = files.filter((f) => /\.torrent$/i.test(f.name));
      if (tor.length) {
        const f = tor[0];
        const r = await fetch('/upload/torrent', { method: 'POST', headers: { 'X-Batiie': '1', 'X-Filename': encodeURIComponent(f.name) }, body: f });
        if (r.ok) dialogGet('/dlg/torrent?upload=1');
        if (tor.length > 1) toast(tor.length + ' ✕ .torrent');
      } else toast(boot.onlyTorrent || 'Only .torrent files can be dropped on the window');
      return;
    }
    const text = e.dataTransfer.getData('text/uri-list') || e.dataTransfer.getData('text/plain');
    if (text) ajax('POST', '/drop', { text });
  });

  /* ------------------------------------------------------------ small helpers for dialogs */
  // a text box that should check itself after a pause (Add window)
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && e.target.matches('dialog input.in[type=text],dialog input.in[type=password],dialog input.in.num')) {
      const f = e.target.closest('form'); if (f && !e.target.closest('[data-noenter]')) { e.preventDefault(); const b = f.querySelector('[data-enter]') || f.querySelector('button.primary[type=submit]'); if (b) b.click(); }
    }
  });
  // all / none in lists of check boxes
  document.addEventListener('click', (e) => {
    const b = e.target.closest('[data-checkall]'); if (!b) return;
    const scope = b.closest('dialog,form') || document;
    let changed = false;
    $$(b.dataset.checkall, scope).forEach((c) => { const checked = b.dataset.state !== '0'; if (c.checked !== checked) { c.checked = checked; changed = true; } });
    // One bulk update even for torrents with thousands of files, not one request per checkbox.
    if (changed) { const list = b.closest('.tor-file-list'); if (list) htmx.trigger(list, 'change'); }
  });
  // fields that follow another one (a "use this" check box that enables inputs)
  const syncDeps = (root) => $$('[data-enable]', root || document).forEach((el) => {
    const src = $(el.dataset.enable); if (!src) return;
    const on = src.type === 'checkbox' ? src.checked : !!src.value;
    $$('input,select,textarea,button', el).forEach((c) => { if (c !== src) c.disabled = !on; });
    el.classList.toggle('disabled', !on);
  });
  document.addEventListener('change', (e) => { if (e.target.closest('dialog')) syncDeps(e.target.closest('dialog')); });
  document.body.addEventListener('htmx:afterSettle', (e) => { const d = e.target.closest && e.target.closest('dialog'); if (d) syncDeps(d); });
  new MutationObserver((m) => m.forEach((r) => r.addedNodes.forEach((n) => { if (n.nodeType === 1 && n.matches('dialog')) setTimeout(() => syncDeps(n), 0); }))).observe(host, { childList: true });

  // links in dialogs (About, Update): the real browser
  document.addEventListener('click', (e) => {
    const a = e.target.closest('a[data-ext]');
    if (a) { e.preventDefault(); ajax('POST', '/act/openurl', { url: a.dataset.ext }); }
  });

  // merge a dialog checkbox into the hx-vals of the dialog's OK button
  // (used by the delete dialogs: "Also delete the file(s) from the PC")
  document.body.addEventListener('htmx:configRequest', (e) => {
    const btn = e.detail.elt; if (!btn || !btn.closest) return;
    const d = btn.closest('dialog'); if (!d) return;
    const ck = d.querySelector('.dlg-check input[type=checkbox]'); if (!ck) return;
    e.detail.parameters.remove_files = ck.checked;
  });

  // "Remove" next to a picture box: empty it and tell htmx it changed
  document.addEventListener('click', (e) => {
    const c = e.target.closest('[data-clear]'); if (!c) return;
    const i = $(c.dataset.clear); if (i) { i.value = ''; htmx.trigger(i, 'change'); }
  });
  // a box that was filled by a picker answers with the change it just had
  document.body.addEventListener('htmx:afterSettle', (e) => {
    const t = e.detail.elt || e.target;
    if (t && t.dataset && t.dataset.fire) htmx.trigger(t, 'change');
  });

  // copy a value
  document.addEventListener('click', (e) => {
    const c = e.target.closest('[data-copy],[data-copy-from]');
    if (!c || !navigator.clipboard) return;
    const value = c.dataset.copyFrom ? $(c.dataset.copyFrom)?.value : c.dataset.copy;
    if (value) navigator.clipboard.writeText(value).then(() => toast(boot.copied || 'Copied')).catch(() => {});
  });
})();
