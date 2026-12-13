const PRESETS = {
  "Dengeli": { bass: 1.5, freq: 80, eq: [0.5, 0, 0, 0.5, 1.0], width: 1.0 },
  "Derin Bass": { bass: 4.5, freq: 85, eq: [2.0, 0.5, 0.0, 1.0, 1.5], width: 1.08 },
  "Sinema & TV": { bass: 5.5, freq: 75, eq: [2.5, -1.0, 2.0, 2.5, 2.0], width: 1.24 },
  "Parti": { bass: 8.5, freq: 95, eq: [4.5, 1.5, -1.0, 2.0, 3.5], width: 1.18 },
  "Netlik": { bass: 0.0, freq: 70, eq: [-1.0, -0.5, 2.5, 3.5, 4.0], width: 1.06 }
};

const ICON_BY_KIND = {
  tv: "📺",
  aux: "🎧",
  laptop: "💻",
  usb: "🔌",
  bluetooth: "📶",
  virtual: "🎛️",
  speaker: "🔊"
};

let appState = null;
let saveTimer = null;

function sendIpc(payload) {
  if (window.ipc) {
    window.ipc.postMessage(JSON.stringify(payload));
  }
}

function pushConfig() {
  if (!appState) return;
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    sendIpc({ cmd: "set_config", config: appState.config });
  }, 25);
}

// Titlebar drag & buttons
document.getElementById("titlebar").addEventListener("mousedown", (e) => {
  if (e.target.closest("button")) return;
  sendIpc({ cmd: "window_drag" });
});
document.getElementById("btnMin").addEventListener("click", () => sendIpc({ cmd: "window_minimize" }));
document.getElementById("btnMax").addEventListener("click", () => sendIpc({ cmd: "window_toggle_maximize" }));
document.getElementById("btnClose").addEventListener("click", () => sendIpc({ cmd: "window_close" }));
document.getElementById("btnRefreshDevices").addEventListener("click", () => sendIpc({ cmd: "refresh_devices" }));
document.getElementById("btnSoundSettings").addEventListener("click", () => sendIpc({ cmd: "open_sound_settings" }));

document.getElementById("btnPower").addEventListener("click", () => {
  if (!appState) return;
  appState.config.routing_active = !appState.config.routing_active;
  renderPowerButton();
  pushConfig();
});

document.getElementById("btnSelectAllOutputs").addEventListener("click", () => {
  if (!appState) return;
  const physical = appState.render_devices.filter(d => !d.is_virtual);
  const allOn = physical.length > 0 && physical.every(d => appState.config.outputs[d.id]?.enabled);
  for (const dev of physical) {
    ensureOutputCfg(dev.id).enabled = !allOn;
  }
  renderOutputs();
  pushConfig();
});

// Source mode tabs
document.querySelectorAll("#sourceModeTabs .seg-btn").forEach(btn => {
  btn.addEventListener("click", () => {
    if (!appState) return;
    appState.config.source_mode = btn.dataset.mode;
    renderSourceControls();
    renderOutputs();
    pushConfig();
  });
});

// Bass & DSP sliders
const rngBassBoost = document.getElementById("rngBassBoost");
const rngBassFreq = document.getElementById("rngBassFreq");
const rngWidth = document.getElementById("rngWidth");
const rngMasterVol = document.getElementById("rngMasterVol");
const rngBufferMs = document.getElementById("rngBufferMs");
const chkLimiter = document.getElementById("chkLimiter");
const chkMono = document.getElementById("chkMono");
const btnMasterMute = document.getElementById("btnMasterMute");

rngBassBoost.addEventListener("input", () => {
  if (!appState) return;
  appState.config.dsp.bass_boost_db = parseFloat(rngBassBoost.value);
  appState.config.dsp.preset_name = "Özel";
  renderDspControls();
  pushConfig();
});

rngBassFreq.addEventListener("input", () => {
  if (!appState) return;
  appState.config.dsp.bass_freq_hz = parseFloat(rngBassFreq.value);
  renderDspControls();
  pushConfig();
});

rngWidth.addEventListener("input", () => {
  if (!appState) return;
  appState.config.dsp.stereo_width = parseFloat(rngWidth.value) / 100.0;
  renderDspControls();
  pushConfig();
});

rngMasterVol.addEventListener("input", () => {
  if (!appState) return;
  appState.config.dsp.master_volume = parseFloat(rngMasterVol.value) / 100.0;
  renderDspControls();
  pushConfig();
});

rngBufferMs.addEventListener("input", () => {
  if (!appState) return;
  appState.config.buffer_ms = parseFloat(rngBufferMs.value);
  document.getElementById("lblBufferMs").textContent = `${appState.config.buffer_ms} ms`;
  pushConfig();
});

chkLimiter.addEventListener("change", () => {
  if (!appState) return;
  appState.config.dsp.limiter_enabled = chkLimiter.checked;
  pushConfig();
});

chkMono.addEventListener("change", () => {
  if (!appState) return;
  appState.config.dsp.mono = chkMono.checked;
  pushConfig();
});

btnMasterMute.addEventListener("click", () => {
  if (!appState) return;
  appState.config.dsp.master_muted = !appState.config.dsp.master_muted;
  renderDspControls();
  pushConfig();
});

document.querySelectorAll(".v-slider").forEach(slider => {
  slider.addEventListener("input", () => {
    if (!appState) return;
    const band = parseInt(slider.dataset.band, 10);
    appState.config.dsp.eq_bands_db[band] = parseFloat(slider.value);
    appState.config.dsp.preset_name = "Özel";
    renderDspControls();
    pushConfig();
  });
});

document.querySelectorAll("#presetPills .preset-pill").forEach(pill => {
  pill.addEventListener("click", () => {
    if (!appState) return;
    const name = pill.dataset.preset;
    const p = PRESETS[name];
    if (!p) return;
    appState.config.dsp.bass_boost_db = p.bass;
    appState.config.dsp.bass_freq_hz = p.freq;
    appState.config.dsp.eq_bands_db = [...p.eq];
    appState.config.dsp.stereo_width = p.width;
    appState.config.dsp.preset_name = name;
    renderDspControls();
    pushConfig();
  });
});

function ensureOutputCfg(id) {
  if (!appState.config.outputs[id]) {
    appState.config.outputs[id] = {
      enabled: false,
      volume: 1.0,
      muted: false,
      delay_ms: 0.0,
      balance: 0.0,
      allow_default_mirror: false
    };
  }
  return appState.config.outputs[id];
}

function renderPowerButton() {
  const active = appState?.config?.routing_active;
  const btn = document.getElementById("btnPower");
  btn.classList.toggle("active", !!active);
  document.getElementById("btnPowerText").textContent = active ? "Aktif" : "Duraklatıldı";
}

function renderSourceControls() {
  if (!appState) return;
  const mode = appState.config.source_mode;
  document.querySelectorAll("#sourceModeTabs .seg-btn").forEach(b => {
    b.classList.toggle("active", b.dataset.mode === mode);
  });

  const extra = document.getElementById("sourceExtraArea");
  if (mode === "system_loopback") {
    extra.innerHTML = `<div class="info-hint">
      <strong>Akıllı Sistem Sesi:</strong> Bilgisayardaki tüm sesleri (YouTube, Spotify, Oyun) yakalar ve seçtiğin diğer çıkışlara (TV, AUX, USB) bas/EQ uygulayarak anlık dağıtır. Tam EQ'yu <em>tüm</em> hoparlörlerde duymak için Windows sesinden bir sanal hoparlörü (örn. Steam Streaming) varsayılan yapıp <strong>Sanal / Cihaz Loopback</strong> modunu da seçebilirsin.
    </div>`;
  } else if (mode === "device_loopback") {
    const opts = appState.render_devices.map(d => {
      const sel = appState.config.source_device_id === d.id ? "selected" : "";
      const tag = d.is_virtual ? " [Sanal]" : (d.is_default ? " [Varsayılan]" : "");
      return `<option value="${escapeHtml(d.id)}" ${sel}>${escapeHtml(d.name)}${tag}</option>`;
    }).join("");
    extra.innerHTML = `<select class="glass-select" id="selSourceDevice">${opts}</select>`;
    document.getElementById("selSourceDevice")?.addEventListener("change", (e) => {
      appState.config.source_device_id = e.target.value;
      pushConfig();
    });
  } else if (mode === "input_device") {
    const opts = appState.capture_devices.map(d => {
      const sel = appState.config.source_device_id === d.id ? "selected" : "";
      return `<option value="${escapeHtml(d.id)}" ${sel}>${escapeHtml(d.name)}</option>`;
    }).join("");
    extra.innerHTML = opts
      ? `<select class="glass-select" id="selSourceDevice">${opts}</select>`
      : `<div class="info-hint">Aktif mikrofon veya hat girişi bulunamadı.</div>`;
    document.getElementById("selSourceDevice")?.addEventListener("change", (e) => {
      appState.config.source_device_id = e.target.value;
      pushConfig();
    });
  } else if (mode === "test_signal") {
    const kinds = [
      { id: "bass_groove", label: "🎵 Sub-Bass & Akor Groove (Hoparlör + Bass Testi)" },
      { id: "sine_60", label: "🔊 60 Hz Saf Sub-Bass Sinyali" },
      { id: "stereo_check", label: "🎧 Sol / Sağ Stereo Kontrolü" },
      { id: "pink_noise", label: "🌊 Pembe Gürültü (Oda & EQ Ayarı)" }
    ];
    const opts = kinds.map(k => {
      const sel = appState.config.test_signal_kind === k.id ? "selected" : "";
      return `<option value="${k.id}" ${sel}>${k.label}</option>`;
    }).join("");
    extra.innerHTML = `<select class="glass-select" id="selTestKind">${opts}</select>`;
    document.getElementById("selTestKind")?.addEventListener("change", (e) => {
      appState.config.test_signal_kind = e.target.value;
      pushConfig();
    });
  }
}

function renderDspControls() {
  if (!appState) return;
  const dsp = appState.config.dsp;
  rngBassBoost.value = dsp.bass_boost_db;
  rngBassFreq.value = dsp.bass_freq_hz;
  rngWidth.value = Math.round(dsp.stereo_width * 100);
  rngMasterVol.value = Math.round(dsp.master_volume * 100);
  rngBufferMs.value = appState.config.buffer_ms;
  chkLimiter.checked = dsp.limiter_enabled;
  chkMono.checked = dsp.mono;

  const bassStr = `+${dsp.bass_boost_db.toFixed(1)} dB`;
  document.getElementById("bassReadout").textContent = bassStr;
  document.getElementById("bassCenterVal").textContent = `+${dsp.bass_boost_db.toFixed(1)}`;
  document.getElementById("lblBassGain").textContent = bassStr;
  document.getElementById("lblBassFreq").textContent = `${Math.round(dsp.bass_freq_hz)} Hz`;
  document.getElementById("lblWidth").textContent = `${Math.round(dsp.stereo_width * 100)}%`;
  document.getElementById("lblMasterVol").textContent = `${Math.round(dsp.master_volume * 100)}%`;
  document.getElementById("lblBufferMs").textContent = `${appState.config.buffer_ms} ms`;

  // Update SVG bass ring (circumference 2 * pi * 64 = 402.1)
  const pct = Math.min(1, Math.max(0, dsp.bass_boost_db / 15.0));
  document.getElementById("bassArc").style.strokeDashoffset = (402 * (1 - pct)).toFixed(1);

  btnMasterMute.classList.toggle("active", dsp.master_muted);
  btnMasterMute.textContent = dsp.master_muted ? "Sesi Aç" : "Sustur";

  dsp.eq_bands_db.forEach((v, i) => {
    const sl = document.querySelector(`.v-slider[data-band="${i}"]`);
    if (sl) sl.value = v;
    const lbl = document.getElementById(`eqVal${i}`);
    if (lbl) lbl.textContent = (v >= 0 ? `+${v.toFixed(1)}` : v.toFixed(1));
  });

  document.querySelectorAll("#presetPills .preset-pill").forEach(pill => {
    pill.classList.toggle("active", pill.dataset.preset === dsp.preset_name);
  });
}

function renderOutputs() {
  if (!appState) return;
  const list = document.getElementById("outputsList");
  const mode = appState.config.source_mode;
  let activeCount = 0;

  list.innerHTML = appState.render_devices.map(dev => {
    const cfg = ensureOutputCfg(dev.id);
    if (cfg.enabled) activeCount++;
    const icon = ICON_BY_KIND[dev.kind] || "🔊";
    const badges = [];
    if (dev.is_default) badges.push(`<span class="badge default">Windows Varsayılan</span>`);
    if (dev.is_virtual) badges.push(`<span class="badge virtual">Sanal</span>`);
    badges.push(`<span class="badge">${(dev.sample_rate / 1000).toFixed(1)} kHz • ${dev.channels}ch</span>`);
    badges.push(`<span class="badge streaming" data-status-badge="${escapeHtml(dev.id)}">Hazır</span>`);

    const showEchoWarn = cfg.enabled && mode === "system_loopback" && dev.is_default && !cfg.allow_default_mirror;

    return `
      <div class="output-item ${cfg.enabled ? "enabled" : ""}" data-dev-id="${escapeHtml(dev.id)}">
        <div class="output-top">
          <div class="output-info">
            <div class="dev-icon">${icon}</div>
            <div class="dev-meta">
              <div class="dev-name" title="${escapeHtml(dev.name)}">${escapeHtml(dev.name)}</div>
              <div class="dev-sub">${badges.join("")}</div>
            </div>
          </div>
          <label class="toggle-switch">
            <input type="checkbox" class="chk-out-enable" data-id="${escapeHtml(dev.id)}" ${cfg.enabled ? "checked" : ""} />
            <span class="switch-ui"></span>
          </label>
        </div>

        ${cfg.enabled ? `
          <div class="output-controls">
            <div class="mini-ctrl">
              <div class="mini-ctrl-head">
                <span>Ses Seviyesi</span>
                <span class="lbl-out-vol">${Math.round(cfg.volume * 100)}%</span>
              </div>
              <input type="range" class="rng-out-vol" data-id="${escapeHtml(dev.id)}" min="0" max="150" step="1" value="${Math.round(cfg.volume * 100)}" />
            </div>
            <div class="mini-ctrl">
              <div class="mini-ctrl-head">
                <span>Gecikme Senkronu</span>
                <span class="lbl-out-delay">${Math.round(cfg.delay_ms)} ms</span>
              </div>
              <input type="range" class="rng-out-delay" data-id="${escapeHtml(dev.id)}" min="0" max="240" step="1" value="${Math.round(cfg.delay_ms)}" />
            </div>
            <button class="glass-chip btn-out-mute ${cfg.muted ? "active" : ""}" data-id="${escapeHtml(dev.id)}">
              ${cfg.muted ? "Aç" : "Sustur"}
            </button>
          </div>
        ` : ""}

        ${showEchoWarn ? `
          <div class="echo-warning">
            <span>Windows bu çıkışı zaten doğrudan çaldığı için çift ses olmaması adına atlandı.</span>
            <button class="glass-chip btn-force-mirror" data-id="${escapeHtml(dev.id)}">Yine de Çal</button>
          </div>
        ` : ""}
      </div>
    `;
  }).join("");

  document.getElementById("activeCountBadge").textContent = `${activeCount} Aktif`;

  // Bind events
  list.querySelectorAll(".chk-out-enable").forEach(el => {
    el.addEventListener("change", () => {
      ensureOutputCfg(el.dataset.id).enabled = el.checked;
      renderOutputs();
      pushConfig();
    });
  });

  list.querySelectorAll(".rng-out-vol").forEach(el => {
    el.addEventListener("input", () => {
      const cfg = ensureOutputCfg(el.dataset.id);
      cfg.volume = parseFloat(el.value) / 100.0;
      el.closest(".mini-ctrl").querySelector(".lbl-out-vol").textContent = `${el.value}%`;
      pushConfig();
    });
  });

  list.querySelectorAll(".rng-out-delay").forEach(el => {
    el.addEventListener("input", () => {
      const cfg = ensureOutputCfg(el.dataset.id);
      cfg.delay_ms = parseFloat(el.value);
      el.closest(".mini-ctrl").querySelector(".lbl-out-delay").textContent = `${el.value} ms`;
      pushConfig();
    });
  });

  list.querySelectorAll(".btn-out-mute").forEach(el => {
    el.addEventListener("click", () => {
      const cfg = ensureOutputCfg(el.dataset.id);
      cfg.muted = !cfg.muted;
      el.classList.toggle("active", cfg.muted);
      el.textContent = cfg.muted ? "Aç" : "Sustur";
      pushConfig();
    });
  });

  list.querySelectorAll(".btn-force-mirror").forEach(el => {
    el.addEventListener("click", () => {
      ensureOutputCfg(el.dataset.id).allow_default_mirror = true;
      renderOutputs();
      pushConfig();
    });
  });
}

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

// Live Spectrum & Bass Reactive Liquid Orbs
const canvas = document.getElementById("spectrumCanvas");
const ctx = canvas.getContext("2d");

function drawSpectrum(spectrum) {
  const w = canvas.width;
  const h = canvas.height;
  ctx.clearRect(0, 0, w, h);

  const count = spectrum.length;
  const gap = 8;
  const barW = (w - gap * (count - 1)) / count;

  for (let i = 0; i < count; i++) {
    const val = Math.max(0.03, Math.min(1.0, spectrum[i] || 0));
    const barH = val * (h - 8);
    const x = i * (barW + gap);
    const y = h - barH;

    const grad = ctx.createLinearGradient(0, y, 0, h);
    grad.addColorStop(0, "rgba(94, 234, 212, 0.95)");
    grad.addColorStop(0.55, "rgba(96, 165, 250, 0.85)");
    grad.addColorStop(1, "rgba(167, 139, 250, 0.45)");

    ctx.fillStyle = grad;
    ctx.beginPath();
    ctx.roundRect(x, y, barW, barH, [6, 6, 2, 2]);
    ctx.fill();
  }
}

window.__onState = function(snapshot) {
  appState = snapshot;
  renderPowerButton();
  renderSourceControls();
  renderDspControls();
  renderOutputs();
  if (snapshot.telemetry) {
    window.__onTelemetry(snapshot.telemetry);
  }
};

window.__onTelemetry = function(t) {
  const dot = document.getElementById("engineDot");
  const statusTxt = document.getElementById("sourceStatusText");

  dot.classList.remove("paused", "error");
  if (!t.running) {
    dot.classList.add("paused");
    statusTxt.textContent = "Yönlendirme Duraklatıldı";
  } else if (t.source_error) {
    dot.classList.add("error");
    statusTxt.textContent = `${t.source_status}: ${t.source_error}`;
  } else {
    statusTxt.textContent = t.source_status;
  }

  document.getElementById("vuL").style.width = `${Math.min(100, Math.round(t.rms_l * 165))}%`;
  document.getElementById("vuR").style.width = `${Math.min(100, Math.round(t.rms_r * 165))}%`;

  drawSpectrum(t.spectrum || []);

  // Bass-reactive Liquid Glass orbs
  const bass = Math.min(1, t.bass_energy * 1.45);
  document.getElementById("orb1").style.transform = `scale(${1 + bass * 0.28}) translate(${bass * 16}px, ${bass * 10}px)`;
  document.getElementById("orb2").style.transform = `scale(${1 + bass * 0.22}) translate(${-bass * 14}px, ${bass * 12}px)`;
  document.getElementById("orb3").style.transform = `scale(${1 + bass * 0.32})`;

  // Per-output status badges
  if (t.output_statuses) {
    document.querySelectorAll("[data-status-badge]").forEach(el => {
      const id = el.getAttribute("data-status-badge");
      const st = t.output_statuses[id];
      if (st) {
        el.textContent = st.message;
      }
    });
  }
};

window.addEventListener("DOMContentLoaded", () => {
  sendIpc({ cmd: "init" });
});
