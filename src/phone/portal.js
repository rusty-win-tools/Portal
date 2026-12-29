"use strict";

const $ = id => document.getElementById(id);
const each = (selector, fn) => document.querySelectorAll(selector).forEach(fn);
let ticket = "", ready = false, pollTimer, feedbackTimer, failures = 0;

function notify(message, error = false) {
  $("feedback").textContent = message;
  $("feedback").classList.toggle("error", error);
  $("feedback").hidden = false;
  clearTimeout(feedbackTimer);
  feedbackTimer = setTimeout(() => { $("feedback").hidden = true; }, error ? 6000 : 3000);
}

function end(message, tellPC = false) {
  if (tellPC && ticket) {
    fetch("/leave", {
      method: "POST", mode: "same-origin", credentials: "omit", redirect: "error",
      headers: { Authorization: "Bearer " + ticket }, keepalive: true
    }).catch(() => {});
  }
  ticket = "";
  ready = false;
  clearTimeout(pollTimer);
  $("link").textContent = "Offline";
  $("link").classList.remove("live");
  $("tools").hidden = $("check").hidden = $("leave").hidden = $("feedback").hidden = true;
  $("check").textContent = "";
  $("join").hidden = false;
  $("join-title").textContent = "Not connected";
  $("join-note").textContent = message;
}

async function post(path, body, key = ticket) {
  if (!key) throw new Error("Session ended.");
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), body ? 22000 : 5500);
  try {
    const response = await fetch(path, {
      method: "POST", mode: "same-origin", credentials: "omit", redirect: "error",
      headers: { Authorization: "Bearer " + key },
      body, signal: controller.signal
    });
    const data = await response.json();
    if (!response.ok) {
      if (response.status === 401) end(data.error);
      throw Object.assign(new Error(data.error), { status: response.status });
    }
    return data;
  } catch (error) {
    if (error.status) throw error;
    throw new Error("No reply from the PC. Check Wi-Fi and the session on the PC.");
  } finally {
    clearTimeout(timeout);
  }
}

async function poll() {
  if (!ticket) return;
  try {
    const state = await post("/status");
    if (!ticket) return;
    failures = 0;
    ready = state.ready;
    $("join").hidden = ready;
    $("tools").hidden = !ready;
    $("link").classList.toggle("live", ready);
    $("link").textContent = ready
      ? `Linked · ${Math.ceil(state.seconds / 60)} min`
      : `Waiting · ${state.seconds}s`;
    if (ready) updateRemote(state);
  } catch (error) {
    if (!ticket) return;
    $("link").classList.remove("live");
    $("link").textContent = "Reconnecting";
    if (++failures >= 3) return end("Lost contact with the PC. Open a fresh QR code to reconnect.", true);
  }
  pollTimer = setTimeout(poll, ready ? 3000 : 1000);
}

async function pair() {
  const invite = location.hash.slice(1);
  history.replaceState(null, "", "/");
  if (!/^[a-f0-9]{48}$/.test(invite)) {
    return end("Open Rusty Portal on the PC and scan a fresh QR code. Reloading ends this tab’s access.");
  }
  try {
    const response = await post("/pair", null, invite);
    ticket = response.token;
    $("join-title").textContent = "Check these digits";
    $("join-note").textContent = "Choose Approve on the PC only if both screens show the same number.";
    $("check").textContent = response.check;
    $("check").hidden = $("leave").hidden = false;
    poll();
  } catch (error) {
    end(error.message);
  }
}

$("leave").onclick = () => end("Disconnected. Scan a new QR code when you’re ready.", true);
window.addEventListener("pagehide", e => {
  if (!e.persisted && ticket) end("Session closed.", true);
});

const modes = {
  photo: ["Document camera", "Take a still photo or choose an image. Only the selected area is sent to your PC.", "Send photo to PC"],
  scan: ["Scan a page", "Keep the camera parallel to the page. Crop and enhance here, then save a PDF or image on the PC.", "Send scan to PC"],
  code: ["Read a code", "Frame one QR or barcode with a clear margin. Your PC reads the image locally and returns the text.", "Read code on PC"]
};
let mode = "photo", source, working, crop, drag;
const preview = $("preview");
const canvas = (w, h) => Object.assign(document.createElement("canvas"), { width: w, height: h });

function switchTool(tool) {
  mode = tool;
  each("[data-tool]", b => b.setAttribute("aria-pressed", String(b.dataset.tool === tool)));
  $("tablet").hidden = tool !== "tablet";
  $("remote").hidden = tool !== "remote";
  $("capture").hidden = !modes[tool];
  $("result").hidden = true;
  if (modes[tool]) {
    [$("capture-title").textContent, $("capture-help").textContent, $("send").textContent] = modes[tool];
    $("filter-row").hidden = tool !== "scan";
    refreshImage();
  }
  window.scrollTo(0, 0);
}
each("[data-tool]", button => {
  button.onclick = () => switchTool(button.dataset.tool);
});

async function choose(file) {
  if (!file) return;
  if (file.size > 32 * 1024 * 1024) return notify("Choose a photo under 32 MiB.", true);
  if (file.type && !/^image\/(jpe?g|png|webp|heic|heif|avif|gif|bmp)$/i.test(file.type)) {
    return notify("Choose a camera photo, JPEG or PNG.", true);
  }
  const url = URL.createObjectURL(file);
  try {
    const img = new Image();
    await new Promise((resolve, reject) => {
      img.onload = resolve;
      img.onerror = reject;
      img.src = url;
    });
    const w = img.naturalWidth, h = img.naturalHeight;
    if (!w || !h || w * h > 80000000) throw new Error();
    const scale = Math.min(1, 2400 / Math.max(w, h));
    const resized = canvas(Math.max(1, Math.round(w * scale)), Math.max(1, Math.round(h * scale)));
    const ctx = resized.getContext("2d");
    ctx.fillStyle = "white";
    ctx.fillRect(0, 0, resized.width, resized.height);
    ctx.drawImage(img, 0, 0, resized.width, resized.height);
    source = resized;
    crop = null;
    $("result").hidden = true;
    refreshImage();
  } catch {
    notify("This browser couldn’t open that photo. Try a smaller JPEG or PNG.", true);
  } finally {
    URL.revokeObjectURL(url);
  }
}
for (const input of [$("camera"), $("library")]) {
  input.onchange = () => {
    choose(input.files[0]);
    input.value = "";
  };
}

function refreshImage() {
  $("editor").hidden = !source;
  $("empty").hidden = Boolean(source);
  if (!source) return;
  working = source;
  const { width: w, height: h } = source;
  const finish = $("filter").value;
  if (mode === "scan" && finish !== "color") {
    working = canvas(w, h);
    const pixels = source.getContext("2d").getImageData(0, 0, w, h);
    const p = pixels.data;
    for (let i = 0; i < p.length; i += 4) {
      const gray = (p[i] * 77 + p[i + 1] * 150 + p[i + 2] * 29) >> 8;
      p[i] = p[i + 1] = p[i + 2] = finish === "paper" ? 1.52 * gray - 48 : gray > 151 ? 255 : 0;
    }
    working.getContext("2d").putImageData(pixels, 0, 0);
  }
  const k = Math.min(1, 1152 / Math.max(w, h));
  preview.width = Math.max(1, Math.round(w * k));
  preview.height = Math.max(1, Math.round(h * k));
  if (!crop) crop = { l: 0, t: 0, r: w, b: h };
  drawCrop();
}

function drawCrop() {
  const c = preview.getContext("2d");
  const { width: w, height: h } = working;
  const { l, r, t, b } = crop;
  c.setTransform(preview.width / w, 0, 0, preview.height / h, 0, 0);
  c.drawImage(working, 0, 0);
  c.fillStyle = "rgba(3,12,23,.6)";
  c.beginPath();
  c.rect(0, 0, w, h);
  c.rect(l, t, r - l, b - t);
  c.fill("evenodd");
  const unit = w / (preview.getBoundingClientRect().width || w);
  c.lineWidth = 2 * unit;
  c.strokeStyle = "#11cfac";
  c.strokeRect(l, t, r - l, b - t);
  c.fillStyle = "white";
  for (const x of [l, r]) {
    for (const y of [t, b]) {
      c.beginPath();
      c.arc(x, y, 10 * unit, 0, 2 * Math.PI);
      c.fill();
      c.stroke();
    }
  }
  $("selection").textContent = `${r - l} × ${b - t}`;
}
const clamp = (value, min, max) => Math.max(min, Math.min(value, max));
function position(event, element, image = element) {
  const bounds = element.getBoundingClientRect();
  return {
    x: Math.round((event.clientX - bounds.left) * image.width / bounds.width),
    y: Math.round((event.clientY - bounds.top) * image.height / bounds.height)
  };
}
preview.onpointerdown = e => {
  if (drag || !e.isPrimary) return;
  const { x, y } = position(e, preview, source);
  const { l, r, t, b } = crop;
  const d = 30 * source.width / preview.getBoundingClientRect().width;
  const left = x < (l + r) / 2, top = y < (t + b) / 2;
  const corner = Math.abs((left ? l : r) - x) < d && Math.abs((top ? t : b) - y) < d;
  if (!corner && (x < l || x > r || y < t || y > b)) return;
  drag = { id: e.pointerId, x, y, left, top, corner, start: { ...crop } };
  preview.setPointerCapture(e.pointerId);
};
preview.onpointermove = e => {
  if (!drag || drag.id !== e.pointerId) return;
  const { x, y } = position(e, preview, source);
  const { l, t, r, b } = drag.start;
  const { width: w, height: h } = source;
  const dx = x - drag.x, dy = y - drag.y;
  const min = Math.min(w, h, 40);
  if (drag.corner) {
    if (drag.left) crop.l = clamp(l + dx, 0, r - min);
    else crop.r = clamp(r + dx, l + min, w);
    if (drag.top) crop.t = clamp(t + dy, 0, b - min);
    else crop.b = clamp(b + dy, t + min, h);
  } else {
    crop.l = clamp(l + dx, 0, w - (r - l));
    crop.t = clamp(t + dy, 0, h - (b - t));
    crop.r = crop.l + (r - l);
    crop.b = crop.t + (b - t);
  }
  drawCrop();
};
preview.onlostpointercapture = () => { drag = null; };
window.addEventListener("resize", () => { if (source && modes[mode]) drawCrop(); });
$("filter").onchange = refreshImage;
$("reset").onclick = () => { crop = null; refreshImage(); };
$("rotate").onclick = () => {
  const rotated = canvas(source.height, source.width);
  const ctx = rotated.getContext("2d");
  ctx.translate(source.height, 0);
  ctx.rotate(Math.PI / 2);
  ctx.drawImage(source, 0, 0);
  const { l, r, t, b } = crop;
  crop = { l: source.height - b, r: source.height - t, t: l, b: r };
  source = rotated;
  refreshImage();
};
$("discard").onclick = () => {
  source = working = crop = drag = null;
  preview.width = preview.height = 1;
  $("result").hidden = true;
  refreshImage();
};

function blob(image, type, quality) {
  return new Promise((resolve, reject) => {
    image.toBlob(file => file ? resolve(file) : reject(new Error("Couldn’t prepare the image.")), type, quality);
  });
}
$("send").onclick = async () => {
  const tool = mode;
  const { l, r, t, b } = crop;
  const out = canvas(r - l, b - t);
  out.getContext("2d").drawImage(working, l, t, r - l, b - t, 0, 0, r - l, b - t);
  $("send").disabled = true;
  $("send").textContent = tool === "code" ? "Reading…" : "Sending…";
  $("result").hidden = true;
  try {
    let data = await blob(out, "image/jpeg", .94);
    if (data.size > 6 * 1024 * 1024) data = await blob(out, "image/jpeg", .78);
    if (data.size > 6 * 1024 * 1024) throw new Error("Crop a smaller area to stay under 6 MiB.");
    const response = await post("/" + tool, data);
    if (tool === "code" && mode === tool) {
      $("format").textContent = response.format;
      $("value").textContent = response.text;
      $("result").hidden = false;
      $("result").scrollIntoView({ block: "nearest" });
    } else {
      notify(tool === "code" ? "Code received on PC." : "Received in Captures. Save it on the PC.");
    }
  } catch (error) {
    notify(error.message, true);
  } finally {
    $("send").disabled = false;
    $("send").textContent = modes[mode]?.[2] || "";
  }
};

const ink = $("ink"), pen = ink.getContext("2d");
const strokes = [];
let drawing, color = "#152033", points = 0, dirty = false, sendingInk = false, inkTimer;
each("[data-ink]", button => {
  button.onclick = () => {
    color = button.dataset.ink;
    each("[data-ink]", item => item.setAttribute("aria-pressed", String(item === button)));
  };
});

// One in flight, one coalesced redraw. A slow link never queues a history of frames.
async function flushInk() {
  inkTimer = null;
  if (!ready || !dirty || sendingInk) return;
  dirty = false;
  sendingInk = true;
  let delay = 130;
  try {
    await post("/ink", await blob(ink, "image/png"));
    $("ink-note").textContent = dirty ? "Updating" : "Live on PC";
  } catch (error) {
    dirty = error.status === 429 || !error.status;
    delay = 550;
    $("ink-note").textContent = dirty ? "Retrying" : "Not sent";
    if (!dirty) notify(error.message, true);
  } finally {
    sendingInk = false;
    if (dirty && ready) inkTimer = setTimeout(flushInk, delay);
  }
}
function changed() {
  $("keep").disabled = !strokes.length;
  $("ink-note").textContent = "Updating";
  dirty = true;
  if (!sendingInk && !inkTimer) inkTimer = setTimeout(flushInk, 115);
}
function strokeSegment(style, a, b) {
  pen.beginPath();
  pen.strokeStyle = pen.fillStyle = style.color;
  pen.lineWidth = style.width;
  pen.lineCap = "round";
  if (b) {
    pen.moveTo(a.x, a.y);
    pen.lineTo(b.x, b.y);
    pen.stroke();
  } else {
    pen.arc(a.x, a.y, style.width / 2, 0, 2 * Math.PI);
    pen.fill();
  }
}
ink.onpointerdown = e => {
  if (drawing || !e.isPrimary) return;
  if (points >= 16000 || strokes.length >= 180) return notify("Keep a snapshot, then clear to continue.", true);
  ink.setPointerCapture(e.pointerId);
  const at = position(e, ink);
  drawing = { id: e.pointerId, color, width: Number($("width").value), path: [at] };
  strokes.push(drawing);
  points++;
  strokeSegment(drawing, at);
  changed();
};
ink.onpointermove = e => {
  if (!drawing || drawing.id !== e.pointerId || points >= 16000) return;
  const at = position(e, ink);
  const path = drawing.path, last = path[path.length - 1];
  if (at.x === last.x && at.y === last.y) return;
  strokeSegment(drawing, last, at);
  points++;
  path.push(at);
  changed();
};
ink.onlostpointercapture = () => { drawing = null; };
function redraw() {
  drawing = null;
  pen.clearRect(0, 0, ink.width, ink.height);
  points = 0;
  for (const stroke of strokes) {
    points += stroke.path.length;
    strokeSegment(stroke, stroke.path[0]);
    for (let i = 1; i < stroke.path.length; i++) strokeSegment(stroke, stroke.path[i - 1], stroke.path[i]);
  }
  changed();
}
$("undo").onclick = () => { if (strokes.pop()) redraw(); };
$("clear").onclick = () => {
  if (strokes.length && confirm("Clear the live canvas on both screens? Kept snapshots stay on the PC.")) {
    strokes.length = 0;
    redraw();
  }
};
$("keep").onclick = async () => {
  $("keep").disabled = true;
  try {
    const frame = await blob(ink, "image/png");
    if (frame.size > 1024 * 1024) throw new Error("Drawing exceeds 1 MiB. Try a simpler sketch.");
    await post("/signature", frame);
    notify("Snapshot kept in Captures. Save it as PNG on the PC.");
  } catch (error) {
    notify(error.message, true);
  } finally {
    $("keep").disabled = !strokes.length;
  }
};

async function press(path) {
  try {
    const result = await post(path);
    notify(result.action + " sent");
  } catch (error) {
    notify(error.message, true);
  }
}
$("previous").onclick = () => press("/previous");
$("next").onclick = () => press("/next");
const slots = Array.from({ length: 6 }, (_, index) => {
  const button = document.createElement("button");
  button.disabled = true;
  button.onclick = () => press("/deck/" + index);
  $("deck").append(button);
  return button;
});
function updateRemote(state) {
  $("previous").disabled = $("next").disabled = !state.slides;
  $("slide-info").textContent = state.slides ? "Page Up / Down · Focus your slideshow first." : "Disabled on PC";
  $("deck-info").textContent = state.deck ? "Media and volume keys · Layout set on PC" : "Disabled on PC";
  $("deck").hidden = !state.deck;
  slots.forEach((button, index) => {
    const label = state.deck?.[index];
    button.textContent = label || "Off";
    button.disabled = !label;
  });
}

switchTool("photo");
pair();
