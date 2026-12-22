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
  document.getElementById("settings").addEventListener("click", () => {
    chrome.runtime.openOptionsPage();
    window.close();
  });

  const sizes = [...document.querySelectorAll("#sizes button")];
  const markSize = (value) => sizes.forEach((button) => button.classList.toggle("on", button.dataset.size === value));
  chrome.storage.local.get({ bubbleSize: "normal" }, (opts) =>
    markSize(["small", "normal", "large"].includes(opts.bubbleSize) ? opts.bubbleSize : "normal")
  );
  sizes.forEach((button) =>
    button.addEventListener("click", () => {
      chrome.storage.local.set({ bubbleSize: button.dataset.size });
      markSize(button.dataset.size);
    })
  );

  const status = document.getElementById("status");
  chrome.runtime.sendMessage({ type: "dios-status" }, (result) => {
    const connected = !chrome.runtime.lastError && !!(result && result.ok);
    status.textContent = connected ? "Connected" : "App not running";
    status.classList.toggle("on", connected);
  });

  let filter = "all";
  let detected = [];
  let activeTab = null;
  const mediaBox = document.getElementById("media");
  const countText = document.getElementById("media-count");
  const filters = [...document.querySelectorAll("[data-filter]")];

  const render = (tab) => {
    const audioCount = detected.filter(isAudio).length;
    const videoCount = detected.length - audioCount;
    document.getElementById("count-all").textContent = detected.length;
    document.getElementById("count-video").textContent = videoCount;
    document.getElementById("count-audio").textContent = audioCount;
    countText.textContent = `${detected.length} ${detected.length === 1 ? "item" : "items"}`;
    filters.forEach((button) => button.setAttribute("aria-pressed", String(button.dataset.filter === filter)));
    mediaBox.replaceChildren();

    const shown = detected.filter((item) => filter === "all" || (filter === "audio") === isAudio(item));
    if (!shown.length) {
      const empty = document.createElement("div");
      empty.className = "empty";
      const title = document.createElement("strong");
      title.textContent = detected.length ? `No ${filter} media found` : "No media detected yet";
      const note = document.createElement("span");
      note.textContent = detected.length ? "Choose another filter to see the detected formats." : "Start a video or audio track, then check here again.";
      empty.append(title, note);
      mediaBox.appendChild(empty);
      return;
    }

    const safeTitle = (tab.title || "download").replace(/[<>:"/\\|?*\u0000-\u001f]/g, "_").slice(0, 120) || "download";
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
      sub.textContent = safeSource(item.sub) || (item.size ? fmtSize(item.size) : "");
      sub.title = sub.textContent;
      info.append(label, sub);

      const button = document.createElement("button");
      button.type = "button";
      button.className = "download-action";
      button.textContent = audio ? "Download audio" : "Download";
      button.setAttribute("aria-label", `${button.textContent}: ${item.label || "media"}`);
      button.disabled = !!item.disabled;
      button.addEventListener("click", () => {
        button.disabled = true;
        chrome.runtime.sendMessage(
          {
            type: "dios-download",
            item,
            title: tab.title,
            referrer: tab.url,
            fileName: `${safeTitle}.${item.ext || (item.yt && item.yt.ext) || (audio ? "mp3" : "mp4")}`,
          },
          (result) => {
            const sent = !chrome.runtime.lastError && result && result.ok;
            button.textContent = sent ? "Sent to Batiie" : "Try again";
            button.classList.toggle("failed", !sent);
            button.disabled = !!sent || !!item.disabled;
          }
        );
      });
      row.append(tags, info, button);
      mediaBox.appendChild(row);
    });
  };

  filters.forEach((button) => button.addEventListener("click", () => {
    filter = button.dataset.filter;
    if (activeTab) render(activeTab);
  }));

  try {
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    if (!tab) return;
    activeTab = tab;
    chrome.runtime.sendMessage({ type: "dios-get-media", tabId: tab.id }, (items) => {
      detected = !chrome.runtime.lastError && Array.isArray(items) ? items : [];
      render(activeTab);
    });
  } catch {
    detected = [];
    mediaBox.innerHTML = '<div class="empty"><strong>Page unavailable</strong>Open a regular web page to detect media.</div>';
  }
}

init();
