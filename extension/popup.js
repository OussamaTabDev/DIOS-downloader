const fmtSize = (n) => {
  if (!n) return "";
  const units = ["B", "KB", "MB", "GB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i ? 1 : 0)} ${units[i]}`;
};

const isAudio = (item) => {
  if (item.yt && (item.yt.quality === "audio" || item.yt.audioOnly)) return true;
  if (item.audioOnly) return true;
  if (String(item.label || "").toLowerCase().startsWith("audio/")) return true;
  return /(?:aac|flac|m4a|mp3|ogg|opus|wav|weba|wma)$/i.test(String(item.ext || ""));
};

const safeSource = (value) => {
  if (!value) return "";
  try {
    const url = new URL(value);
    return `${url.hostname}${url.pathname}`;
  } catch {
    return String(value);
  }
};

async function init() {
  const extOk = () => {
    try { return !!(chrome.runtime && chrome.runtime.id); } catch { return false; }
  };
  const sendMsg = (msg) => new Promise((resolve) => {
    if (!extOk()) return resolve(null);
    try {
      chrome.runtime.sendMessage(msg, (res) => {
        if (chrome.runtime.lastError) return resolve(null);
        resolve(res);
      });
    } catch (_) {
      resolve(null);
    }
  });
  const storageGet = (area, defaults) => new Promise((resolve) => {
    try {
      if (!extOk() || !chrome.storage?.[area]) return resolve(defaults);
      chrome.storage[area].get(defaults, (v) => resolve(v || defaults));
    } catch (_) { resolve(defaults); }
  });
  const storageSet = (area, value) => {
    try { if (extOk() && chrome.storage?.[area]) chrome.storage[area].set(value); } catch (_) {}
  };

  const settingsBtn = document.getElementById("settings");
  if (settingsBtn) {
    settingsBtn.addEventListener("click", () => {
      try { if (extOk()) chrome.runtime.openOptionsPage(); } catch (_) {}
      window.close();
    });
  }

  const status = document.getElementById("status");
  if (status) status.textContent = "";


  let filter = "all";
  let detected = [];
  let activeTab = null;
  let loading = false;
  const mediaBox = document.getElementById("media");
  const filters = [...document.querySelectorAll("[data-filter]")];

  const render = () => {
    try {
      const tab = activeTab;
      const audioCount = detected.filter(isAudio).length;
      const videoCount = detected.length - audioCount;
      const setText = (id, value) => {
        const el = document.getElementById(id);
        if (el) el.textContent = value;
      };
      setText("count-all", detected.length);
      setText("count-video", videoCount);
      setText("count-audio", audioCount);
      filters.forEach((button) => button.setAttribute("aria-pressed", String(button.dataset.filter === filter)));
      mediaBox.replaceChildren();

      const shown = detected.filter((item) => filter === "all" || (filter === "audio") === isAudio(item));
      if (!shown.length) {
        const empty = document.createElement("div");
        empty.className = "empty";
        const title = document.createElement("strong");
        title.textContent = detected.length ? `No ${filter} media found` : "No media detected yet";
        const note = document.createElement("span");
        note.textContent = detected.length
          ? "Choose another filter to see the detected formats."
          : "Play a video or audio track on this page and it will appear here automatically.";
        empty.append(title, note);
        mediaBox.appendChild(empty);
        return;
      }

      const safeTitle = ((tab && tab.title) || "download").replace(/[<>:"/\\|?*\u0000-\u001f]/g, "_").slice(0, 120) || "download";
      shown.forEach((item) => {
        const audio = isAudio(item);
        const row = document.createElement("div");
        row.className = "media-row";

        const tags = document.createElement("div");
        tags.className = "media-tags";
        const kind = document.createElement("span");
        kind.className = `kind-badge${audio ? " audio" : ""}`;
        kind.textContent = audio ? "AUDIO" : "VIDEO";
        const format = document.createElement("span");
        format.className = "format-badge";
        format.textContent = String(item.ext || (item.yt && item.yt.ext) || (audio ? "audio" : "media")).toUpperCase();
        tags.append(kind, format);

        const info = document.createElement("div");
        info.className = "media-info";
        const label = document.createElement("div");
        label.className = "media-title";
        label.textContent = item.label || (audio ? "Audio track" : "Video");
        const sub = document.createElement("div");
        sub.className = "media-sub";
        const subText = safeSource(item.sub) || item.name || (item.size ? fmtSize(item.size) : "");
        sub.textContent = subText;
        sub.title = item.sub || subText;
        info.append(label, sub);

        const button = document.createElement("button");
        button.type = "button";
        button.className = "download-action";
        button.textContent = audio ? "Download audio" : "Download";
        button.setAttribute("aria-label", `${button.textContent}: ${item.label || "media"}`);
        button.disabled = !!item.disabled;
        button.addEventListener("click", async () => {
          if (!extOk()) return;
          button.disabled = true;
          const fileName = item.name
            ? item.name
            : `${safeTitle}.${item.ext || (item.yt && item.yt.ext) || (audio ? "mp3" : "mp4")}`;
          const result = await sendMsg({
            type: "dios-download",
            item,
            title: (tab && tab.title) || "download",
            referrer: (tab && tab.url) || "",
            fileName,
          });
          const sent = !!(result && result.ok);
          button.textContent = sent ? "Sent to Batiie" : "Try again";
          button.classList.toggle("failed", !sent);
          button.disabled = !!sent || !!item.disabled;
        });
        row.append(tags, info, button);
        mediaBox.appendChild(row);
      });
    } catch (_) {
      // ignore render errors from stale popup context
    }
  };

  const loadMedia = async (force = false) => {
    if (!activeTab || loading || !extOk()) return;
    loading = true;
    try {
      const items = await sendMsg({ type: "dios-get-media", tabId: activeTab.id, force });
      if (Array.isArray(items)) detected = items;

      if (force) {
        try { if (extOk()) await chrome.tabs.sendMessage(activeTab.id, { type: "dios-open-panel-soft" }); } catch (_) {}
        const items2 = await sendMsg({ type: "dios-get-media", tabId: activeTab.id });
        if (Array.isArray(items2)) detected = items2;
      }

      render();
    } catch (_) {
      // ignore stale/closed context errors
    } finally {
      loading = false;
    }
  };

  filters.forEach((button) =>
    button.addEventListener("click", () => {
      filter = button.dataset.filter;
      render();
    })
  );



  try {
    if (!extOk()) return;
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    if (!tab) return;
    activeTab = tab;

    try {
      chrome.storage.onChanged.addListener((changes, area) => {
        if (!activeTab || !extOk()) return;
        if (area !== "session" && area !== "local") return;
        const keys = [`media_${activeTab.id}`, `yt_${activeTab.id}`, `res_${activeTab.id}`];
        if (keys.some((k) => Object.prototype.hasOwnProperty.call(changes, k))) {
          loadMedia(false);
        }
      });
    } catch (_) {}

    await loadMedia(true);

    setInterval(() => {
      if (!extOk()) return;
      loadMedia(false).catch(() => {});
    }, 1500);
  } catch (_) {
    // ignore
  }
}

init().catch(() => {});
