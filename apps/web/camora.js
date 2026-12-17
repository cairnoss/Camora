"use strict";

const $ = id => document.getElementById(id);
const labels = { overview: "Overview", sources: "Sources", routes: "Routes", outputs: "Outputs", cameras: "Virtual cameras", services: "Services", settings: "Settings" };
const descriptions = {
  overview: "Any Camera. Any Protocol. Any Destination.",
  sources: "Manage the video feeds available to your routes.",
  routes: "Connect sources to destinations and monitor each stream.",
  outputs: "Configure where Camora sends video.",
  cameras: "Manage virtual camera feeds on the daemon host.",
  services: "Check the media engine, local streaming services, and connected capture agents.",
  settings: "Manage your connection to the Camora daemon."
};
const glyphs = { sources: "video", routes: "route", outputs: "output", cameras: "camera" };
const sourceKinds = [
  { value: "test", label: "Test pattern" },
  { value: "camera", label: "Physical camera" },
  { value: "screen", label: "Screen capture" },
  { value: "file", label: "Media file" },
  { value: "rtsp", label: "RTSP stream" },
  { value: "rtmp", label: "RTMP stream" },
  { value: "http", label: "HTTP stream" },
  { value: "udp", label: "UDP stream" },
  { value: "srt", label: "SRT stream" }
];
const outputKinds = [
  { value: "null", label: "Test only (discard video)" },
  { value: "file", label: "Record to MPEG-TS file" },
  { value: "hls", label: "HLS (HTTP stream)" },
  { value: "udp", label: "UDP stream" },
  { value: "srt", label: "SRT stream" },
  { value: "rtmp", label: "RTMP stream" },
  { value: "rtsp", label: "RTSP stream" }
];
const state = { config: null, status: null, capabilities: null, logs: [], preview: "", previewUrl: null, previewRequest: 0, session: 0 };
let token = sessionStorage.getItem("camora-token") || "";
let dialogTask;
let rendered = "";
let refreshSequence = 0;

function el(tag, text, className) {
  const element = document.createElement(tag);
  if (text !== undefined) element.textContent = text;
  if (className) element.className = className;
  return element;
}

function button(text, handler, style = "") {
  const element = el("button", text, "button " + style);
  element.type = "button";
  element.addEventListener("click", handler);
  return element;
}

function icon(name) {
  const namespace = "http://www.w3.org/2000/svg";
  const element = document.createElementNS(namespace, "svg");
  const use = document.createElementNS(namespace, "use");
  element.classList.add("icon");
  element.setAttribute("aria-hidden", "true");
  use.setAttribute("href", "/icons.svg#" + name);
  element.append(use);
  return element;
}

async function api(path, options = {}) {
  const headers = new Headers(options.headers);
  if (token) headers.set("Authorization", "Bearer " + token);
  if (options.body) headers.set("Content-Type", "application/json");
  const response = await fetch("/api/v1/" + path, { ...options, headers, cache: "no-store" });
  if (!response.ok) {
    let message = "Request failed (HTTP " + response.status + ").";
    const payload = await response.json().catch(() => null);
    if (payload?.error) message = payload.error;
    const error = new Error(message);
    error.status = response.status;
    throw error;
  }
  if (response.status === 204) return null;
  return response.headers.get("Content-Type").startsWith("image/") ? response.blob() : response.json();
}

function notice(text = "") {
  $("notice").textContent = text;
  $("notice").hidden = !text;
}

async function refresh() {
  const session = state.session;
  const sequence = ++refreshSequence;
  try {
    const [status, config, logs, capabilities] = await Promise.all([
      api("status"),
      api("config"),
      api("logs"),
      api("capabilities")
    ]);
    if (session !== state.session || sequence !== refreshSequence) return;
    state.capabilities = capabilities;
    Object.assign(state, { status, config, logs });
    $("connection").textContent = "Daemon online";
    $("connection-dot").className = "daemon-dot online";
    $("version").textContent = "Camora " + status.version;
  } catch (error) {
    if (session !== state.session || sequence !== refreshSequence) return;
    state.status = null;
    state.config = null;
    state.logs = [];
    state.capabilities = null;
    clearPreview();
    $("connection").textContent = error.status === 401 ? "Token required" : "Daemon unavailable";
    $("connection-dot").className = "daemon-dot offline";
    $("version").textContent = "Camora daemon";
    notice(error.status === 401 ? "Enter your Camora API token to connect." : error.message);
  }
  render();
}

function page() {
  const hash = location.hash.slice(1);
  return Object.hasOwn(labels, hash) ? hash : "overview";
}

function card(title, action) {
  const panel = el("section", undefined, "card");
  const header = el("div", undefined, "card-header");
  header.append(el("h2", title));
  if (action) header.append(action);
  panel.append(header);
  return panel;
}

function empty(title, description, action) {
  const panel = el("div", undefined, "empty");
  panel.append(el("h3", title), el("p", description));
  if (action) panel.append(action);
  return panel;
}

function render(force = false) {
  const current = page();
  const signature = JSON.stringify([current, state.config, state.status?.workers, state.status?.services, state.logs, state.capabilities, state.preview]);
  if (!force && signature === rendered) return;
  rendered = signature;
  for (const link of document.querySelectorAll("[data-page]")) {
    if (link.dataset.page === current) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  $("breadcrumb").textContent = labels[current];
  $("title").textContent = labels[current];
  $("subtitle").textContent = descriptions[current];
  const content = $("content");
  const primary = $("primary");
  primary.hidden = true;
  content.replaceChildren();
  if (current === "settings") {
    content.append(settings());
  } else if (!state.config) {
    content.append(card("Connection"));
    content.firstChild.append(empty("Connect to Camora", "Set an API token if the daemon requires one, or retry the connection.",
      button("Open settings", () => { location.hash = "settings"; })));
  } else if (current === "services") {
    content.append(services());
  } else if (current === "overview") {
    const stats = el("div", undefined, "stats");
    for (const key of ["sources", "routes", "outputs", "cameras"]) {
      const link = el("a", undefined, "stat");
      link.href = "#" + key;
      const heading = el("div");
      heading.append(el("span", labels[key]), icon(glyphs[key]));
      link.append(heading, el("strong", state.status[key]));
      stats.append(link);
    }
    content.append(stats);
    const overview = el("div", undefined, "overview");
    overview.append(preview(), activity());
    content.append(overview);
    configurePrimary("Add source", () => edit("sources"));
    content.append(resources("routes", 5));
  } else {
    const singular = { sources: "source", routes: "route", outputs: "output", cameras: "camera" }[current];
    configurePrimary("Add " + singular, () => edit(current));
    content.append(resources(current));
  }
}

function configurePrimary(title, handler) {
  $("primary").hidden = false;
  $("primary").replaceChildren(icon("plus"), title);
  $("primary").onclick = handler;
}

function clearPreview() {
  state.previewRequest += 1;
  if (state.previewUrl) URL.revokeObjectURL(state.previewUrl);
  state.previewUrl = null;
}

function preview() {
  const ids = Object.keys(state.config.sources);
  if (!ids.includes(state.preview)) {
    clearPreview();
    state.preview = ids[0] || "";
  }
  const controls = el("div", undefined, "preview-controls");
  if (ids.length) {
    const select = selectInput("preview-source", ids, state.preview);
    select.setAttribute("aria-label", "Preview source");
    select.addEventListener("change", () => {
      clearPreview();
      state.preview = select.value;
      render(true);
    });
    controls.append(select, button("Snapshot", capture));
  }
  const panel = card("Source preview", controls);
  const stage = el("div", undefined, "preview");
  stage.id = "preview-stage";
  if (state.previewUrl) {
    const image = el("img");
    image.src = state.previewUrl;
    image.alt = "Snapshot from " + state.preview;
    stage.append(image);
  } else {
    const message = el("div", undefined, "preview-message");
    message.append(icon("video"), el("h3", ids.length ? "Preview ready" : "No source connected"),
      el("p", ids.length ? "Capture a snapshot from the selected source." : "Add a source to see its video here."));
    if (!ids.length) message.append(button("Use a test pattern", addTest));
    stage.append(message);
  }
  panel.append(stage);
  return panel;
}

async function capture(event) {
  const clicked = event.currentTarget;
  clicked.disabled = true;
  const request = ++state.previewRequest;
  try {
    const image = await api("sources/" + encodeURIComponent(state.preview) + "/snapshot");
    if (request !== state.previewRequest) return;
    clearPreview();
    state.previewUrl = URL.createObjectURL(image);
    notice();
    render(true);
  } catch (error) {
    if (request === state.previewRequest) notice(error.message);
  } finally {
    clicked.disabled = false;
  }
}

async function addTest() {
  try {
    await mutate({ action: "put_source", id: "test-pattern", source: { kind: "test", input: null } }, true);
  } catch (error) { notice(error.message); }
}

function activity() {
  const panel = card("Recent activity");
  const list = el("ul", undefined, "activity");
  for (const entry of state.logs.slice(-5).reverse()) {
    const boundary = entry.indexOf(" ");
    const item = el("li", entry.slice(boundary + 1));
    const date = new Date(Number(entry.slice(0, boundary)) * 1000);
    const time = el("time", date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }));
    item.append(time);
    list.append(item);
  }
  if (state.logs.length) panel.append(list);
  else panel.append(empty("No recent activity", "Daemon and route events appear here."));
  return panel;
}

function target(value) {
  if (!value) return "—";
  if (value.includes("://")) {
    try {
      const address = new URL(value);
      return address.protocol + "//" + address.host;
    } catch { return "Network address"; }
  }
  return value;
}

function outputAccess(output) {
  if (!output || output.kind === "null") return { hint: "Test output discards video." };
  if (output.kind === "file") return { address: output.destination, hint: "Recording on the daemon host" };
  if (output.playback_url) return { address: output.playback_url, hint: "Viewer URL" };

  let destination;
  try {
    destination = new URL(output.destination);
  } catch {
    return { hint: "Set the playback URL on the output." };
  }
  if (output.kind === "rtsp") {
    return {
      address: destination.protocol + "//" + destination.host + destination.pathname,
      hint: "Open in an RTSP player when the stream is running."
    };
  }
  if (output.kind === "hls") {
    let pathname = destination.pathname || "/";
    if (!pathname.toLowerCase().endsWith(".m3u8")) {
      pathname = (pathname.endsWith("/") ? pathname : pathname + "/") + "index.m3u8";
    }
    const wildcard = destination.hostname === "0.0.0.0" || destination.hostname === "[::]";
    const host = wildcard
      ? location.hostname + (destination.port ? ":" + destination.port : "")
      : destination.host;
    return {
      address: destination.protocol + "//" + host + pathname,
      hint: wildcard
        ? "Open in an HLS player, VLC, or browser (use host.docker.internal from containers on Docker Desktop)."
        : "Open in an HLS player, VLC, or FFmpeg when the stream is running."
    };
  }
  if (output.kind === "udp" && destination.port) {
    const host = destination.hostname;
    const ipv6 = host.startsWith("[");
    const multicast = (ipv6 && host.toLowerCase().startsWith("[ff"))
      || /^(22[4-9]|23[0-9])(?:\.\d{1,3}){3}$/.test(host);
    const listenHost = multicast ? host : (ipv6 ? "[::]" : "0.0.0.0");
    return {
      address: "udp://" + listenHost + ":" + destination.port,
      hint: multicast ? "Open in a UDP player on the multicast network." : "Open in a UDP player on the receiving host, " + host + "."
    };
  }
  if (output.kind === "srt" && destination.port) {
    const mode = destination.searchParams.get("mode") || "caller";
    const host = destination.hostname;
    if (mode === "listener" && host !== "0.0.0.0" && host !== "[::]") {
      return { address: "srt://" + destination.host + "?mode=caller", hint: "Open in an SRT player." };
    }
    if (mode === "listener") {
      return {
        address: "srt://" + location.hostname + ":" + destination.port + "?mode=caller",
        hint: "Use the daemon’s reachable address if it differs from the dashboard host."
      };
    }
    if (mode === "caller") {
      const listenHost = host.startsWith("[") ? "[::]" : "0.0.0.0";
      return {
        address: "srt://" + listenHost + ":" + destination.port + "?mode=listener",
        hint: "Open in an SRT player on the receiving host, " + host + "."
      };
    }
  }
  return { hint: "Set a Playback URL on the output using the viewer address provided by your server." };
}

function renderAccess(container, output) {
  const { address, hint } = outputAccess(output);
  container.replaceChildren();
  if (address) {
    const value = el("code", address, "output-address");
    const copy = button("Copy", async () => {
      try {
        await navigator.clipboard.writeText(address);
        copy.textContent = "Copied";
      } catch {
        const range = document.createRange();
        range.selectNodeContents(value);
        const selection = window.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
        feedback.textContent = "Address selected. Press Ctrl+C or use your browser’s Copy command.";
      }
    });
    copy.setAttribute("aria-label", output.kind === "file" ? "Copy recording path" : "Copy playback address");
    const actions = el("div", undefined, "address-line");
    actions.append(value, copy);
    container.append(actions);
  }
  const feedback = el("span", hint, "field-hint muted");
  feedback.setAttribute("aria-live", "polite");
  container.append(feedback);
}

function resources(key, limit = Infinity) {
  const list = Object.entries(state.config[key]);
  const panel = card(limit === Infinity && key === page() ? labels[key] : "Recent routes",
    limit !== Infinity ? button("View routes", () => { location.hash = "routes"; }) : null);
  if (key === "cameras" && !state.capabilities?.virtual_camera) {
    panel.append(empty("Virtual camera provider unavailable", state.capabilities?.virtual_camera_detail || "The daemon could not report camera support."));
    if (!list.length) return panel;
  }
  if (!list.length) {
    const copy = {
      sources: ["No sources yet", "Add a camera, stream, media file, screen or test pattern."],
      routes: ["No routes yet", "Create a route to connect a source to an output."],
      outputs: ["No outputs yet", "Add a network, recording or test destination."],
      cameras: ["No virtual cameras yet", state.capabilities?.platform === "windows"
        ? "Connect a source to a Windows virtual camera slot."
        : "Connect a source to an existing loopback device."]
    }[key];
    panel.append(empty(...copy, button("Get started", () => edit(key))));
    return panel;
  }
  const headings = {
    sources: ["Source", "Type", "Input"],
    outputs: ["Output", "Type", "Destination"],
    routes: ["Route", "Source → output", "Playback address", "Format", "State"],
    cameras: ["Camera", "Display name", "Device", "Source", "Format", "State"]
  }[key];
  const wrap = el("div", undefined, "table-wrap");
  const table = el("table");
  const header = table.createTHead().insertRow();
  for (const label of [...headings, "Actions"]) {
    const heading = el("th", label);
    heading.scope = "col";
    header.append(heading);
  }
  const body = table.createTBody();
  list.slice(0, limit).forEach(([id, data], index) => {
    const row = body.insertRow();
    row.insertCell().append(el("strong", id));
    if (key === "sources" || key === "outputs") {
      row.insertCell().textContent = data.kind.toUpperCase();
      row.insertCell().textContent = target(data.input ?? data.destination);
    } else {
      const worker = state.status.workers[(key === "routes" ? "route/" : "camera/") + id];
      if (key === "routes") {
        row.insertCell().textContent = data.source + " → " + data.output;
        renderAccess(row.insertCell(), state.config.outputs[data.output]);
        row.insertCell().textContent = data.video.width + " × " + data.video.height + " · " + data.video.fps + " fps";
      } else {
        row.insertCell().textContent = data.display_name || ("Camora Virtual Camera" + (list.length === 1 ? "" : " " + (index + 1)));
        row.insertCell().textContent = data.device;
        row.insertCell().textContent = data.source;
        row.insertCell().textContent = data.video.width + " × " + data.video.height + " · " + data.video.fps + " fps";
      }
      const status = worker?.state || (data.enabled ? "starting" : "paused");
      const cell = row.insertCell();
      cell.append(el("span", status, "state " + status));
      if (worker?.error) cell.append(el("div", worker.error, "muted"));
    }
    const actions = el("div", undefined, "actions");
    actions.append(button("Edit", () => edit(key, id)));
    if (key === "routes") actions.append(button(data.enabled ? "Pause" : "Resume", () => modify({
      action: "set_route_enabled", id, enabled: !data.enabled
    })));
    if (key === "cameras") actions.append(button(data.enabled ? "Pause" : "Resume", () => modify({
      action: "set_camera_enabled", id, enabled: !data.enabled
    })));
    actions.append(button("Remove", () => remove(key, id)));
    row.insertCell().append(actions);
  });
  wrap.append(table);
  panel.append(wrap);
  return panel;
}

function services() {
  const panel = card("Service status");
  const list = state.status.services || [];
  if (!list.length) {
    panel.append(empty("Service information unavailable", "Connect to an updated Camora daemon for live service status."));
    return panel;
  }

  const wrap = el("div", undefined, "table-wrap");
  const table = el("table");
  const heading = table.createTHead().insertRow();
  for (const label of ["Service", "Status", "Details", "Process ID"]) {
    const column = el("th", label);
    column.scope = "col";
    heading.append(column);
  }
  const body = table.createTBody();
  for (const service of list) {
    const row = body.insertRow();
    row.insertCell().append(el("strong", service.name));
    row.insertCell().append(el("span", service.state, "state " + service.state));
    row.insertCell().textContent = service.detail;
    row.insertCell().textContent = service.pid ?? "—";
  }
  wrap.append(table);
  panel.append(wrap);
  return panel;
}

function settings() {
  const panel = card("Daemon connection");
  const layout = el("div", undefined, "settings-list");
  const credentials = el("section");
  credentials.append(el("h3", "API token"), el("p", "The token stays in this browser tab."),
    button(token ? "Change token" : "Set token", () => {
      const control = input("token", "", "password");
      control.autocomplete = "off";
      open("Camora API token", [field("API token", control)], async () => {
        token = control.value.trim();
        if (token) sessionStorage.setItem("camora-token", token);
        else sessionStorage.removeItem("camora-token");
        state.session += 1;
        state.capabilities = null;
        notice();
        await refresh();
      }, "Connect");
    }), button("Retry connection", () => { notice(); refresh(); }));
  layout.append(credentials);
  if (state.capabilities) {
    const system = el("section");
    system.append(el("h3", "Host capabilities"), el("p", "Platform: " + state.capabilities.platform),
      el("p", "FFmpeg: " + (state.capabilities.ffmpeg ? "available" : "unavailable")),
      el("p", state.capabilities.virtual_camera_detail),
      button("Discover local devices", async () => {
        try {
          const devices = await api("devices");
          const list = el("div");
          for (const device of devices) list.append(el("p", device.name + " (" + device.input + ")"));
          if (!devices.length) list.append(el("p", "No local devices were detected."));
          open("Local devices", [list], async () => {}, "Done");
        } catch (error) { notice(error.message); }
      }));
    layout.append(system);
  }
  panel.append(layout);
  return panel;
}

function input(name, value = "", type = "text") {
  const control = el("input");
  Object.assign(control, { name, value: value ?? "", type });
  return control;
}

function selectInput(name, choices, selected) {
  const select = el("select");
  select.name = name;
  for (const choice of choices) {
    const option = el("option", choice.label ?? choice);
    option.value = choice.value ?? choice;
    select.append(option);
  }
  if (selected) select.value = selected;
  return select;
}

function field(title, control) {
  const label = el("label");
  label.append(el("span", title), control);
  return label;
}

function open(title, fields, submit, action = "Save") {
  dialogTask = submit;
  $("dialog-title").textContent = title;
  $("fields").replaceChildren(...fields);
  $("form-error").hidden = true;
  $("submit").textContent = action;
  $("dialog").showModal();
}

function suggestedId(items, base) {
  let id = base;
  for (let suffix = 2; Object.hasOwn(items, id); suffix++) id = base + "-" + suffix;
  return id;
}

function presetField(title, name, choices, value, configure) {
  const isPreset = choices.some(choice => choice.value === value);
  const select = selectInput(name, [...choices, { value: "custom", label: "Custom…" }], isPreset ? value : "custom");
  const custom = input(name + "-custom", value);
  configure(custom);
  const customField = field("Custom " + title.toLowerCase(), custom);
  const update = () => {
    customField.hidden = select.value !== "custom";
    custom.required = !customField.hidden;
  };
  select.addEventListener("change", update);
  update();
  return { fields: [field(title, select), customField], value: () => select.value === "custom" ? custom.value : select.value };
}

function videoEditor(current) {
  const resolution = presetField("Resolution", "resolution", [
    { value: "640x360", label: "360p (640 × 360)" },
    { value: "854x480", label: "480p (854 × 480)" },
    { value: "1280x720", label: "720p HD (1280 × 720)" },
    { value: "1920x1080", label: "1080p Full HD (1920 × 1080)" },
    { value: "2560x1440", label: "1440p (2560 × 1440)" },
    { value: "3840x2160", label: "4K UHD (3840 × 2160)" }
  ], current ? current.width + "x" + current.height : "1280x720", control => {
    control.pattern = "[0-9]+x[0-9]+";
    control.placeholder = "WIDTHxHEIGHT";
  });
  const fps = presetField("Frame rate", "fps", [24, 25, 30, 50, 60].map(rate => (
    { value: String(rate), label: rate + " fps" }
  )), String(current?.fps ?? 30), control => Object.assign(control, { type: "number", min: 1, max: 120 }));
  return {
    fields: [...resolution.fields, ...fps.fields],
    value: () => {
      const [width, height] = resolution.value().split("x").map(Number);
      return { width, height, fps: Number(fps.value()) };
    }
  };
}

function devicePicker(title, address, initial, loadDevices, matches, placeholder) {
  const group = el("div", undefined, "form-group");
  const select = selectInput(address + "-device", [{ value: "", label: "Enter manually" }]);
  const manual = input(address, initial);
  manual.placeholder = placeholder;
  manual.autocomplete = "off";
  const manualField = field(title + " (manual)", manual);
  const message = el("p", "Looking for devices…", "field-hint");
  const update = () => {
    manualField.hidden = Boolean(select.value);
    manual.required = !manualField.hidden;
  };
  select.addEventListener("change", update);
  update();
  group.append(field(title, select), message, manualField);
  loadDevices().then(devices => {
    const found = new Map();
    for (const device of devices.filter(matches)) found.set(device.input, device.name);
    for (const [id, label] of found) {
      const option = el("option", label);
      option.value = id;
      select.insertBefore(option, select.lastElementChild);
    }
    if (found.has(manual.value)) select.value = manual.value;
    else if (!manual.value && found.size) select.value = found.keys().next().value;
    message.textContent = "No matching devices detected. Enter the device on the daemon host manually.";
    message.hidden = found.size > 0;
    update();
  }).catch(() => { message.textContent = "Device discovery failed. Enter the device manually."; });
  return { field: group, value: () => select.value || manual.value.trim() };
}

const sourceFields = {
  file: ["Media file path on the daemon host"],
  rtsp: ["RTSP URL", "rtsp://camera-host:554/stream"],
  rtmp: ["RTMP URL", "rtmp://stream-host/live/feed"],
  http: ["HTTP or HTTPS URL", "https://stream-host/live.m3u8"],
  udp: ["UDP listen URL", "udp://0.0.0.0:5000"],
  srt: ["SRT URL", "srt://0.0.0.0:9000?mode=listener"]
};
const outputFields = {
  file: ["Recording path on the daemon host", "Absolute path ending in .ts"],
  hls: ["HLS HTTP URL", "http://127.0.0.1:8888/live/index.m3u8"],
  udp: ["UDP destination", "udp://127.0.0.1:5000"],
  srt: ["SRT destination", "srt://receiver-host:9000?mode=caller"],
  rtmp: ["RTMP destination", "rtmp://stream-host/live/feed"],
  rtsp: ["RTSP destination", "rtsp://127.0.0.1:8554/camora"]
};

function targetEditor(key, original, loadDevices) {
  const isSource = key === "sources";
  const type = selectInput("kind", isSource ? sourceKinds : outputKinds, original.kind || (isSource ? "test" : "null"));
  const parameters = el("div");
  const editors = new Map();
  function editor(kind) {
    const initial = kind === original.kind ? original.input ?? original.destination : "";
    if (isSource && (kind === "camera" || kind === "screen")) {
      const camera = kind === "camera";
      const platform = state.capabilities?.platform;
      const hint = camera
        ? { windows: "DirectShow device name", linux: "/dev/video0", macos: "AVFoundation index" }[platform]
        : { windows: "desktop", linux: ":0", macos: "AVFoundation screen index" }[platform];
      return devicePicker(camera ? "Camera device" : "Screen", "address", initial, loadDevices,
        device => device.kind === kind, hint || "");
    }
    const description = (isSource ? sourceFields : outputFields)[kind];
    if (!description) return { value: () => null };
    const [title, example = "Absolute path"] = description;
    const address = input("address", initial || (!isSource && kind === "udp" && kind !== original.kind ? example : ""));
    Object.assign(address, { required: true, placeholder: example, autocomplete: "off" });
    const addressField = field(title, address);
    if (isSource && kind === "file") {
      const loop = input("loop", "", "checkbox");
      loop.checked = !original.play_once;
      const group = el("div", undefined, "form-group");
      const option = field("Loop video", loop);
      option.className = "checkbox-field";
      group.append(addressField, option);
      return { field: group, value: () => address.value.trim(), playOnce: () => !loop.checked };
    }
    if (!isSource && kind !== "file") {
      const playbackUrl = input("playback-url", kind === original.kind ? original.playback_url : "");
      Object.assign(playbackUrl, { autocomplete: "off", placeholder: "https://stream-host/watch" });
      const group = el("div", undefined, "form-group");
      group.append(addressField);
      if (kind === "rtsp") {
        group.append(el("p", "Use localhost for playback on this PC, or enter this PC’s LAN IP for playback on your local network.", "field-hint"));
      }
      if (kind === "hls") {
        group.append(el("p", "Use 127.0.0.1 for local playback, 0.0.0.0 to serve containers/LAN clients, or a remote http(s):// server for HTTP PUT push.", "field-hint"));
      }
      group.append(field("Playback URL (optional)", playbackUrl));
      return { field: group, value: () => address.value.trim(), playbackUrl: () => playbackUrl.value.trim() };
    }
    return { field: addressField, value: () => address.value.trim() };
  }
  const update = () => {
    const kind = type.value;
    if (!editors.has(kind)) editors.set(kind, editor(kind));
    const control = editors.get(kind).field;
    parameters.hidden = !control;
    parameters.replaceChildren(...(control ? [control] : []));
  };
  type.addEventListener("change", update);
  update();
  return {
    fields: [field("Type", type), parameters],
    type,
    value: () => {
      const current = editors.get(type.value);
      const payload = { kind: type.value, [isSource ? "input" : "destination"]: current.value() };
      if (current.playOnce) payload.play_once = current.playOnce();
      if (current.playbackUrl) payload.playback_url = current.playbackUrl() || null;
      return payload;
    }
  };
}

function edit(key, id) {
  const config = state.config;
  if (!config) return;
  if (key === "cameras" && !state.capabilities?.virtual_camera && !id) {
    notice(state.capabilities?.virtual_camera_detail || "Virtual camera support is unavailable.");
    return;
  }
  if ((key === "routes" || key === "cameras") && Object.keys(config.sources).length === 0) {
    notice("Add a source before creating a " + (key === "routes" ? "route." : "virtual camera."));
    location.hash = "sources";
    return;
  }
  if (key === "routes" && Object.keys(config.outputs).length === 0) {
    notice("Add an output before creating a route.");
    location.hash = "outputs";
    return;
  }

  const original = id ? config[key][id] : {};
  const singular = { sources: "source", outputs: "output", routes: "route", cameras: "camera" }[key];
  const base = { sources: "test-pattern", outputs: "test-output", routes: "route", cameras: "camera" }[key];
  const identifier = input("id", id || suggestedId(config[key], base));
  Object.assign(identifier, { required: true, pattern: "[A-Za-z0-9_\\-]+", maxLength: 64, readOnly: Boolean(id) });
  const fields = [field("ID", identifier)];
  let devices;
  const loadDevices = () => (devices ??= api("devices"));

  let value;
  if (key === "sources" || key === "outputs") {
    const editor = targetEditor(key, original, loadDevices);
    fields.push(...editor.fields);
    if (!id) {
      let suggestion = identifier.value;
      editor.type.addEventListener("change", () => {
        if (identifier.value !== suggestion) return;
        const kind = editor.type.value;
        const defaultId = { test: "test-pattern", null: "test-output" }[kind] || kind + "-" + singular;
        suggestion = suggestedId(config[key], defaultId);
        identifier.value = suggestion;
      });
    }
    value = editor.value;
  } else {
    const source = selectInput("source", Object.keys(config.sources), original.source);
    const video = videoEditor(original.video);
    fields.push(field("Source", source));
    if (key === "routes") {
      const inUse = new Set(Object.entries(config.routes)
        .filter(([routeId, route]) => routeId !== id && route.enabled).map(([, route]) => route.output));
      const outputIds = Object.keys(config.outputs);
      const free = outputIds.find(outputId => !inUse.has(outputId));
      const output = selectInput("output", outputIds.map(outputId => (
        { value: outputId, label: outputId + (inUse.has(outputId) ? " (in use)" : "") }
      )), original.output || free);
      const enabled = selectInput("enabled", [{ value: "yes", label: "Enabled" }, { value: "no", label: "Paused" }],
        (original.enabled ?? Boolean(free)) ? "yes" : "no");
      const access = el("div");
      const updateAccess = () => renderAccess(access, config.outputs[output.value]);
      output.addEventListener("change", updateAccess);
      updateAccess();
      fields.push(field("Output", output), access, ...video.fields, field("Route state", enabled));
      value = () => ({ source: source.value, output: output.value, enabled: enabled.value === "yes", video: video.value() });
    } else {
      const inUse = new Set(Object.entries(config.cameras)
        .filter(([cameraId]) => cameraId !== id).map(([, camera]) => camera.device));
      const display = input("display", original.display_name);
      display.placeholder = "Camora Virtual Camera";
      const enabled = selectInput("enabled", [{ value: "yes", label: "Enabled" }, { value: "no", label: "Paused" }],
        (original.enabled ?? true) ? "yes" : "no");
      if (state.capabilities?.platform === "windows") {
        const slots = ["windows-1", "windows-2", "windows-3", "windows-4"].filter(slot => !inUse.has(slot));
        if (!slots.length) {
          notice("All four Windows virtual camera slots are in use.");
          return;
        }
        const selected = slots.includes(original.device) ? original.device : slots[0];
        const device = selectInput("device", slots.map(slot => ({ value: slot, label: "Slot " + slot.at(-1) })), selected);
        fields.push(field("Windows camera slot", device), field("Display name (optional)", display),
          ...video.fields, field("Camera state", enabled));
        value = () => ({ source: source.value, device: device.value, display_name: display.value.trim() || null,
          enabled: enabled.value === "yes", video: video.value() });
      } else {
        const device = devicePicker("Loopback device", "device", original.device, loadDevices,
          entry => entry.virtual_camera && !inUse.has(entry.input), "/dev/video10");
        fields.push(device.field, field("Display name (optional)", display), ...video.fields, field("Camera state", enabled));
        value = () => ({ source: source.value, device: device.value(), display_name: display.value.trim() || null,
          enabled: enabled.value === "yes", video: video.value() });
      }
    }
  }
  open((id ? "Edit " : "Add ") + singular, fields, () =>
    mutate({ action: "put_" + singular, id: identifier.value, [singular]: value() }, !id));
}

function remove(key, id) {
  const singular = { sources: "source", outputs: "output", routes: "route", cameras: "camera" }[key];
  open("Remove " + id + "?", [el("p", "Remove this " + singular + " from Camora.")],
    () => mutate({ action: "remove_" + singular, id }), "Remove");
}

async function mutate(change, createOnly = false) {
  const headers = createOnly ? { "camora-create-only": "true" } : undefined;
  await api("changes", { method: "POST", headers, body: JSON.stringify(change) });
  if (change.id === state.preview) clearPreview();
  notice();
  await refresh();
}

async function modify(change) {
  try { await mutate(change); }
  catch (error) { notice(error.message); }
}

$("form").addEventListener("submit", async event => {
  event.preventDefault();
  if ($("submit").disabled) return;
  $("submit").disabled = true;
  $("form-error").hidden = true;
  try {
    await dialogTask();
    $("dialog").close();
  } catch (error) {
    $("form-error").textContent = error.message;
    $("form-error").hidden = false;
  } finally {
    $("submit").disabled = false;
  }
});
for (const id of ["close-dialog", "cancel"]) {
  $(id).addEventListener("click", () => {
    if (!$("submit").disabled) $("dialog").close();
  });
}
$("dialog").addEventListener("cancel", event => {
  if ($("submit").disabled) event.preventDefault();
});
function applyTheme(theme) {
  document.documentElement.dataset.theme = theme;
  $("theme").replaceChildren(icon(theme === "dark" ? "sun" : "moon"));
}

applyTheme(localStorage.getItem("camora-theme")
  || (matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark"));
$("theme").addEventListener("click", () => {
  const theme = document.documentElement.dataset.theme === "light" ? "dark" : "light";
  applyTheme(theme);
  localStorage.setItem("camora-theme", theme);
});

function setSidebarCollapsed(collapsed) {
  const toggle = $("sidebar-toggle");
  const label = collapsed ? "Expand sidebar" : "Collapse sidebar";
  $("layout").dataset.sidebarCollapsed = String(collapsed);
  toggle.setAttribute("aria-expanded", String(!collapsed));
  toggle.setAttribute("aria-label", label);
  toggle.title = label;
  toggle.replaceChildren(icon(collapsed ? "sidebar-open" : "sidebar-close"));
}

setSidebarCollapsed(localStorage.getItem("camora-sidebar-collapsed") !== "false");
$("sidebar-toggle").addEventListener("click", () => {
  const collapsed = $("layout").dataset.sidebarCollapsed !== "true";
  setSidebarCollapsed(collapsed);
  localStorage.setItem("camora-sidebar-collapsed", String(collapsed));
});
window.addEventListener("hashchange", () => render(true));
render();
(async function poll() {
  await refresh();
  setTimeout(poll, 3000);
})();
