'use strict';

const T = window.__TAURI__;
const invoke = T.core.invoke;
const $ = (id) => document.getElementById(id);
const isTouch = matchMedia('(pointer: coarse)').matches;

const state = {
  info: null,
  viewer: null, // { id, peer, quality, monitors, current }
  hosts: new Map(), // host sessions: id -> peer name
  drawerSession: null,
  files: new Map(),
  pendingSave: null,
};

/* ---------------- helpers ---------------- */

function groupId(id) {
  return id.match(/.{1,4}/g).join(' ');
}
function shortId(id) {
  return `${id.slice(0, 4)} ${id.slice(4, 8)} … ${id.slice(-4)}`;
}
function fmtBytes(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(0)} KB`;
  if (n < 1073741824) return `${(n / 1048576).toFixed(1)} MB`;
  return `${(n / 1073741824).toFixed(2)} GB`;
}
let toastTimer;
function toast(text, action) {
  const el = $('toast');
  el.replaceChildren(Object.assign(document.createElement('span'), { textContent: text }));
  if (action) {
    const b = Object.assign(document.createElement('button'), { className: 'btn', textContent: action.label });
    b.onclick = () => { action.run(); el.hidden = true; };
    el.append(b);
  }
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (el.hidden = true), action ? 8000 : 3200);
}
async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = Object.assign(document.createElement('textarea'), { value: text });
    document.body.append(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    return ok;
  }
}

function setStamp(text, kind) {
  $('homeStampText').textContent = text;
  $('homeStamp').className = `pill-status ${kind || ''}`;
}

/* ---------------- home ---------------- */

async function loadInfo() {
  const info = await invoke('info');
  state.info = info;
  $('myId').textContent = groupId(info.id);
  $('myCode').textContent = info.code;
  $('myName').textContent = info.name;
  $('pageSub').textContent = new Date().toLocaleDateString('es', { weekday: 'long', day: 'numeric', month: 'long' });
  $('myPw').textContent = info.password;
  showFixed(info.hasFixed);
  $('allowAccess').checked = info.allowAccess;
  $('allowRequests').checked = info.allowRequests;
  $('accessText').textContent = info.allowAccess ? 'Permitido' : 'Bloqueado';
  $('qr').innerHTML = info.qr;
  $('hostPart').hidden = !info.canHost;
  document.body.classList.toggle('viewer-only', !info.canHost);
  renderDevices(info.devices);
  if (info.platform === 'android') {
    // Android asks for the screen on each session; only touch needs a setting.
    $('permTitle').textContent = 'Para que te controlen';
    $('permScreen').hidden = true;
    $('permInputText').textContent = 'Accesibilidad: tocar y escribir';
  }
  if (info.canHost) checkPermissions();
}

async function goOnline() {
  setStamp('Conectando');
  const ok = await invoke('wait_online').catch(() => false);
  setStamp(ok ? 'En línea' : 'Sin red', ok ? 'ok' : 'bad');
  if (!ok) setTimeout(goOnline, 8000);
}

async function checkPermissions() {
  const p = await invoke('permissions');
  $('permScreen').classList.toggle('done', p.screen);
  $('permInput').classList.toggle('done', p.input);
  $('perm').hidden = p.screen && p.input;
}

function renderDevices(devices) {
  state.info.devices = devices;
  const list = $('deviceList');
  list.replaceChildren();
  $('deviceEmpty').hidden = devices.length > 0;
  $('devCount').textContent = devices.length;
  $('navCount').textContent = devices.length || '';
  for (const d of devices) {
    const li = document.createElement('li');
    li.className = 'device';
    const main = document.createElement('button');
    main.className = 'device-main';
    main.innerHTML = '<span class="device-name"></span><span class="device-chips"><span class="chip mono"></span></span>';
    main.querySelector('.device-name').textContent = d.name;
    main.querySelector('.chip').textContent = d.code || shortId(d.id);
    if (d.password) main.querySelector('.device-chips').insertAdjacentHTML('beforeend', '<span class="chip hl">Un toque</span>');
    main.title = 'Rellenar el formulario con este equipo';
    main.onclick = () => {
      $('peerId').value = d.code || d.id;
      selectView('connect');
      $('peerPw').value = d.password || '';
      (d.password ? $('connectBtn') : $('peerPw')).focus();
    };
    const go = Object.assign(document.createElement('button'), { className: 'btn dark', textContent: 'Conectar' });
    go.onclick = () => {
      if (!d.password) return main.onclick();
      startConnect(d.id, d.password, false);
    };
    const del = document.createElement('button');
    del.className = 'icon-btn';
    del.setAttribute('aria-label', `Quitar ${d.name}`);
    del.title = 'Quitar';
    del.innerHTML = '<svg class="ico"><use href="#i-trash"/></svg>';
    del.onclick = async () => {
      if (!li.classList.contains('confirm')) {
        li.classList.add('confirm');
        del.title = 'Toca otra vez para quitar';
        setTimeout(() => li.classList.remove('confirm'), 3000);
        return;
      }
      renderDevices(await invoke('remove_device', { id: d.id }));
    };
    li.append(main, go, del);
    list.append(li);
  }
}

$('copyId').onclick = async () => {
  if (state.info && (await copyText(state.info.code))) toast('ID copiado');
};
$('toggleQr').onclick = () => {
  const el = $('myId');
  el.hidden = !el.hidden;
  $('toggleQr').setAttribute('aria-expanded', String(!el.hidden));
  $('toggleQr').textContent = el.hidden ? 'Mostrar' : 'Ocultar';
};
$('allowAccess').addEventListener('change', (e) => ($('accessText').textContent = e.target.checked ? 'Permitido' : 'Bloqueado'));

/* Sections: tabs on phones, sidebar anchors on desktop. */
const wide = matchMedia('(min-width: 900px)');
function selectView(name) {
  document.body.dataset.view = name;
  document.querySelectorAll('[data-go]').forEach((b) => b.toggleAttribute('aria-current', b.dataset.go === name));
  document.querySelectorAll('[data-go][aria-current]').forEach((b) => b.setAttribute('aria-current', 'page'));
  if (wide.matches) document.querySelector(`.main [data-view~="${name}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  else window.scrollTo(0, 0);
}
document.querySelectorAll('[data-go]').forEach((b) => (b.onclick = () => selectView(b.dataset.go)));
$('newPw').onclick = async () => {
  $('myPw').textContent = await invoke('set_password');
  toast('Nueva contraseña automática');
};
function showFixed(has) {
  $('fixedNote').hidden = !has;
  $('editPw').textContent = has ? 'Cambiar contraseña fija' : 'Fijar contraseña';
}
$('clearPw').onclick = async () => {
  await invoke('set_fixed_password', { password: null });
  showFixed(false);
  toast('Contraseña fija quitada');
};
$('editPw').onclick = () => {
  const f = $('pwForm');
  f.hidden = !f.hidden;
  if (!f.hidden) $('pwInput').focus();
};
$('pwForm').onsubmit = async (e) => {
  e.preventDefault();
  try {
    await invoke('set_fixed_password', { password: $('pwInput').value });
    showFixed(true);
    $('pwForm').hidden = true;
    $('pwError').textContent = '';
    $('pwInput').value = '';
    toast('Contraseña fija guardada');
  } catch (err) {
    $('pwError').textContent = err;
  }
};
$('allowAccess').onchange = (e) => invoke('set_allow_access', { allow: e.target.checked });
$('allowRequests').onchange = (e) => invoke('set_allow_requests', { allow: e.target.checked });

/* ---------------- access requests (no password, a person accepts) ---------------- */

let request = null;
T.event.listen('request', ({ payload: r }) => {
  clearInterval(request?.timer);
  request = { id: r.id, left: 30 };
  $('reqName').textContent = r.name || 'Otro equipo';
  $('reqCode').textContent = r.code;
  $('reqLeft').textContent = '30';
  $('reqSheet').hidden = false;
  request.timer = setInterval(() => {
    $('reqLeft').textContent = String(Math.max(0, --request.left));
  }, 1000);
  $('reqNo').focus();
});
T.event.listen('request-closed', ({ payload: id }) => {
  if (request?.id === id) closeRequest();
});
function closeRequest() {
  clearInterval(request?.timer);
  request = null;
  $('reqSheet').hidden = true;
}
function answerRequest(accept) {
  if (!request) return;
  invoke('answer_request', { id: request.id, accept });
  closeRequest();
}
$('reqYes').onclick = () => answerRequest(true);
$('reqNo').onclick = () => answerRequest(false);
document.querySelectorAll('[data-perm]').forEach((b) => {
  b.onclick = () => invoke('request_permission', { kind: b.dataset.perm });
});
window.addEventListener('focus', () => state.info?.canHost && checkPermissions());
document.addEventListener('visibilitychange', () => !document.hidden && state.info?.canHost && checkPermissions());

// Mobile data → start in the low-bandwidth preset.
if (navigator.connection && navigator.connection.type === 'cellular') $('quality').value = 'Low';

$('connectForm').onsubmit = (e) => {
  e.preventDefault();
  const id = $('peerId').value.trim();
  const pw = $('peerPw').value;
  $('peerId').setAttribute('aria-invalid', String(!id));
  if (!id) return showConnectError('Escribe el ID de 9 números del otro equipo.', $('peerId'));
  startConnect(id, pw, $('remember').checked);
};
function showConnectError(msg, field) {
  $('connectError').textContent = msg;
  field?.focus();
}

async function startConnect(id, password, remember) {
  const btn = $('connectBtn');
  $('connectError').textContent = '';
  btn.disabled = true;
  btn.classList.add('loading');
  btn.textContent = password ? 'Buscando equipo…' : 'Esperando que te acepten…';
  const quality = $('quality').value;
  const channel = new T.core.Channel();
  const video = new VideoSink($('screen'));
  channel.onmessage = (buf) => video.push(buf);
  try {
    const res = await invoke('connect', { id, password, quality, frames: channel });
    state.viewer = { id: res.session, quality, monitors: 1, current: 0, video };
    state.pendingSave = remember ? { id: res.id, password } : null;
    openSession();
  } catch (err) {
    showConnectError(String(err));
    video.close();
  } finally {
    btn.disabled = false;
    btn.classList.remove('loading');
    connectLabel();
  }
}
// An empty password means "ask the other screen to accept".
function connectLabel() {
  if (!$('connectBtn').disabled) $('connectBtn').textContent = $('peerPw').value ? 'Conectar' : 'Pedir acceso';
}
$('peerPw').addEventListener('input', connectLabel);
connectLabel();

/* ---------------- video (WebCodecs H.264) ---------------- */

class VideoSink {
  constructor(canvas) {
    this.canvas = canvas;
    this.ctx = canvas.getContext('2d', { alpha: false, desynchronized: true });
    this.decoder = null;
    this.size = '';
    this.waitKey = true;
    this.width = 0;
    this.height = 0;
    // Zoomed detail: frames that show only part of the screen go to #detail,
    // drawn over the last full picture. Keyed by chunk timestamp.
    this.detail = $('detail');
    this.dctx = this.detail.getContext('2d', { alpha: false });
    this.regions = new Map();
    this.region = null;
    this.ts = 0;
  }
  push(buf) {
    const bytes = new Uint8Array(buf);
    const key = (bytes[0] & 1) === 1;
    const w = bytes[1] | (bytes[2] << 8);
    const h = bytes[3] | (bytes[4] << 8);
    let data = bytes.subarray(9);
    let region = null;
    if (bytes[0] & 2) {
      const u = (i) => (bytes[9 + i] | (bytes[10 + i] << 8)) / 65535;
      region = { x: u(0), y: u(2), w: u(4), h: u(6) };
      data = bytes.subarray(17);
    }
    if (key) {
      const size = `${w}x${h}`;
      if (!this.decoder || this.decoder.state !== 'configured' || size !== this.size) this.configure(data, w, h);
      this.waitKey = false;
    } else if (this.waitKey || !this.decoder) {
      return;
    }
    // Falling behind: drop to the next keyframe instead of piling up latency.
    if (!key && this.decoder.decodeQueueSize > 4) {
      this.waitKey = true;
      requestKeyframe();
      return;
    }
    try {
      const timestamp = ++this.ts;
      if (region) this.regions.set(timestamp, region);
      this.decoder.decode(new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp, data }));
    } catch (e) {
      this.fail(e);
    }
  }
  configure(data, w, h) {
    if (this.decoder && this.decoder.state !== 'closed') this.decoder.close();
    this.size = `${w}x${h}`;
    this.decoder = new VideoDecoder({
      output: (frame) => this.draw(frame),
      error: (e) => this.fail(e),
    });
    this.decoder.configure({ codec: codecFromSps(data), optimizeForLatency: true, hardwareAcceleration: 'no-preference' });
    this.canvas.width = w;
    this.canvas.height = h;
    this.width = w;
    this.height = h;
    layoutStage();
  }
  draw(frame) {
    const region = this.regions.get(frame.timestamp) || null;
    this.regions.delete(frame.timestamp);
    if (region) {
      if (this.detail.width !== frame.displayWidth) this.detail.width = frame.displayWidth;
      if (this.detail.height !== frame.displayHeight) this.detail.height = frame.displayHeight;
      this.dctx.drawImage(frame, 0, 0, this.detail.width, this.detail.height);
    } else {
      this.ctx.drawImage(frame, 0, 0, this.canvas.width, this.canvas.height);
    }
    frame.close();
    this.region = region;
    this.detail.hidden = !region;
    placeDetail();
    $('stageMsg').hidden = true;
  }
  fail(e) {
    console.warn('decoder', e);
    this.decoder = null;
    this.waitKey = true;
    requestKeyframe();
  }
  close() {
    if (this.decoder && this.decoder.state !== 'closed') this.decoder.close();
    this.decoder = null;
    this.detail.hidden = true;
  }
}

/* Puts the detail picture exactly over the part of the screen it shows. */
function placeDetail() {
  const v = state.viewer?.video;
  if (!v || !v.region || !v.width) return;
  const s = view.fit * view.scale;
  const r = v.region;
  const el = v.detail;
  el.style.transform = `translate(${view.x + r.x * v.width * s}px, ${view.y + r.y * v.height * s}px) scale(${(r.w * v.width * s) / el.width}, ${(r.h * v.height * s) / el.height})`;
}

/* Zoomed in: tell the host which part we look at, so it sends that part at
   full detail. Debounced: each change costs the host a fresh keyframe. */
let viewTimer = 0;
let sentView = '';
function scheduleView() {
  if (!state.viewer?.region) return;
  clearTimeout(viewTimer);
  viewTimer = setTimeout(() => {
    const v = state.viewer?.video;
    if (!v || !v.width) return;
    const stage = $('stage');
    const s = view.fit * view.scale;
    let rect = { x: 0, y: 0, w: 1, h: 1 };
    if (view.scale > 1.05) {
      const w = Math.min(1, stage.clientWidth / (v.width * s));
      const h = Math.min(1, stage.clientHeight / (v.height * s));
      rect = { x: Math.max(0, -view.x / (v.width * s)), y: Math.max(0, -view.y / (v.height * s)), w, h };
    }
    const key = [rect.x, rect.y, rect.w, rect.h].map((n) => n.toFixed(2)).join();
    if (key === sentView) return;
    sentView = key;
    sendInput({ t: 'View', ...rect });
  }, 250);
}

/* "avc1.PPCCLL" from the first SPS NAL unit of an Annex B buffer. */
function codecFromSps(d) {
  for (let i = 0; i + 7 < d.length; i++) {
    if (d[i] === 0 && d[i + 1] === 0 && d[i + 2] === 1 && (d[i + 3] & 0x1f) === 7) {
      const hex = (b) => b.toString(16).padStart(2, '0');
      return `avc1.${hex(d[i + 4])}${hex(d[i + 5])}${hex(d[i + 6])}`;
    }
  }
  return 'avc1.42E01F';
}

let lastKeyReq = 0;
function requestKeyframe() {
  if (!state.viewer || performance.now() - lastKeyReq < 500) return;
  lastKeyReq = performance.now();
  sendInput({ t: 'Keyframe' });
}

/* ---------------- session view ---------------- */

const view = { scale: 1, fit: 1, x: 0, y: 0 }; // zoom factor on top of fit, pan offset

function layoutStage() {
  const v = state.viewer?.video;
  if (!v || !v.width) return;
  const stage = $('stage');
  const sw = stage.clientWidth;
  const sh = stage.clientHeight;
  view.fit = Math.min(sw / v.width, sh / v.height);
  const s = view.fit * view.scale;
  const cw = v.width * s;
  const ch = v.height * s;
  // Keep the picture inside the stage; centre it when smaller.
  view.x = cw <= sw ? (sw - cw) / 2 : Math.min(0, Math.max(sw - cw, view.x));
  view.y = ch <= sh ? (sh - ch) / 2 : Math.min(0, Math.max(sh - ch, view.y));
  $('screen').style.transform = `translate(${view.x}px, ${view.y}px) scale(${s})`;
  placeDetail();
  scheduleView();
  drawPointer();
}
window.addEventListener('resize', layoutStage);

/* Stage point → normalised remote coordinates, or null when off the picture. */
function toRemote(clientX, clientY) {
  const v = state.viewer?.video;
  if (!v || !v.width) return null;
  const r = $('stage').getBoundingClientRect();
  const s = view.fit * view.scale;
  const x = (clientX - r.left - view.x) / (v.width * s);
  const y = (clientY - r.top - view.y) / (v.height * s);
  if (x < 0 || y < 0 || x > 1 || y > 1) return null;
  return { x, y };
}

function sendInput(input) {
  if (!state.viewer) return;
  invoke('send_input', { session: state.viewer.id, input }).catch(() => {});
}

/* The status pill covers the screen: show it briefly, then fade it out. */
let statusTimer = 0;
function flashStatus() {
  $('sStatus').classList.remove('faded');
  clearTimeout(statusTimer);
  statusTimer = setTimeout(() => $('sStatus').classList.add('faded'), 4000);
}

function openSession() {
  flashStatus();
  $('home').hidden = true;
  $('session').hidden = false;
  $('stageMsg').hidden = false;
  $('stageMsg').textContent = 'Esperando imagen…';
  view.scale = 1;
  $('tKeyboard').hidden = !isTouch;
  for (const b of ['tBack', 'tHome', 'tRecents']) $(b).hidden = true;
  $('tClip').hidden = false;
  $('tFiles').hidden = false;
  $('tMode').hidden = !isTouch;
  ptr.x = 0.5;
  ptr.y = 0.5;
  if (isTouch && !prefs.get('rd.sheetSeen')) openSheet();
  $('tQualityText').textContent = qualityName(state.viewer.quality);
  $('stage').focus();
  layoutStage();
}

function closeSession(reason) {
  const v = state.viewer;
  if (!v) return;
  v.video.close();
  state.viewer = null;
  $('session').hidden = true;
  $('keys').hidden = true;
  $('session').classList.remove('keys-open');
  $('home').hidden = false;
  if (state.drawerSession === v.id) closeDrawer();
  if (reason) toast(reason);
}

const QUALITIES = ['Auto', 'Low', 'High'];
function qualityName(q) {
  return { Auto: 'Auto', Low: 'Datos', High: 'Alta' }[q];
}
$('tQuality').onclick = () => {
  const v = state.viewer;
  v.quality = QUALITIES[(QUALITIES.indexOf(v.quality) + 1) % QUALITIES.length];
  $('tQualityText').textContent = qualityName(v.quality);
  sendInput({ t: 'Quality', quality: v.quality });
  toast({ Auto: 'Calidad automática', Low: 'Calidad para datos móviles', High: 'Calidad alta' }[v.quality]);
};
$('tMonitor').onclick = () => {
  const v = state.viewer;
  sendInput({ t: 'Monitor', index: (v.current + 1) % v.monitors });
};
$('tEnd').onclick = () => {
  invoke('disconnect', { session: state.viewer.id });
  closeSession();
};
const androidKey = (key) => {
  sendInput({ t: 'Key', key, down: true });
  sendInput({ t: 'Key', key, down: false });
};
$('tBack').onclick = () => androidKey('AndroidBack');
$('tHome').onclick = () => androidKey('AndroidHome');
$('tRecents').onclick = () => androidKey('AndroidRecents');
$('tChat').onclick = () => openDrawer(state.viewer.id, 'chat');
$('tFiles').onclick = () => openDrawer(state.viewer.id, 'files');
$('tClip').onclick = async () => {
  let text = '';
  try {
    text = await navigator.clipboard.readText();
  } catch {}
  // Phones often refuse to read the clipboard: let the user paste it by hand.
  if (!text) {
    $('pasteText').value = '';
    $('pasteSheet').hidden = false;
    return $('pasteText').focus();
  }
  sendClipboard(text);
};
function sendClipboard(text) {
  invoke('send_clipboard', { session: state.viewer.id, text });
  toast('Listo: pega en el otro equipo con Ctrl+V / Cmd+V');
}
$('pasteForm').onsubmit = (e) => {
  e.preventDefault();
  const text = $('pasteText').value;
  $('pasteSheet').hidden = true;
  if (text && state.viewer) sendClipboard(text);
};
$('pasteCancel').onclick = () => ($('pasteSheet').hidden = true);
$('tKeyboard').onclick = () => {
  const keys = $('keys');
  keys.hidden = !keys.hidden;
  $('session').classList.toggle('keys-open', !keys.hidden);
  $('tKeyboard').setAttribute('aria-pressed', String(!keys.hidden));
  if (!keys.hidden) $('kbdInput').focus();
};

/* ----- mouse (desktop) ----- */
const stage = $('stage');
let movePending = null;
function queueMove(p) {
  if (!movePending) requestAnimationFrame(() => {
    sendInput({ t: 'Move', x: movePending.x, y: movePending.y });
    movePending = null;
  });
  movePending = p;
}
const BUTTONS = ['Left', 'Middle', 'Right'];

stage.addEventListener('contextmenu', (e) => e.preventDefault());
stage.addEventListener('pointerdown', (e) => {
  if (e.pointerType === 'touch') return touchDown(e);
  stage.focus();
  const p = toRemote(e.clientX, e.clientY);
  if (!p) return;
  stage.setPointerCapture(e.pointerId);
  sendInput({ t: 'Move', ...p });
  sendInput({ t: 'Button', button: BUTTONS[e.button] || 'Left', down: true });
});
stage.addEventListener('pointermove', (e) => {
  if (e.pointerType === 'touch') return touchMove(e);
  const p = toRemote(e.clientX, e.clientY);
  if (p) queueMove(p);
});
stage.addEventListener('pointerup', (e) => {
  if (e.pointerType === 'touch') return touchUp(e);
  sendInput({ t: 'Button', button: BUTTONS[e.button] || 'Left', down: false });
});
stage.addEventListener('pointercancel', (e) => e.pointerType === 'touch' && touchUp(e, true));
let wheelAcc = 0;
stage.addEventListener('wheel', (e) => {
  e.preventDefault();
  wheelAcc += e.deltaMode === 1 ? e.deltaY * 30 : e.deltaY;
  const steps = Math.trunc(wheelAcc / 60);
  if (steps) {
    wheelAcc -= steps * 60;
    sendInput({ t: 'Scroll', dx: 0, dy: steps });
  }
}, { passive: false });

/* ----- keyboard (desktop) ----- */
const MODS = new Set(['Control', 'Alt', 'Meta']);
stage.addEventListener('keydown', (e) => {
  if (!state.viewer) return;
  e.preventDefault();
  if (e.key === 'Shift' || e.key === 'Dead' || e.key === 'Process') return;
  const printable = e.key.length === 1;
  if (printable && !e.ctrlKey && !e.metaKey && !e.altKey) return sendInput({ t: 'Text', text: e.key });
  sendInput({ t: 'Key', key: e.key, down: true });
  if (!MODS.has(e.key)) sendInput({ t: 'Key', key: e.key, down: false });
});
stage.addEventListener('keyup', (e) => {
  if (state.viewer && MODS.has(e.key)) sendInput({ t: 'Key', key: e.key, down: false });
});
window.addEventListener('blur', () => {
  if (state.viewer) for (const k of MODS) sendInput({ t: 'Key', key: k, down: false });
});

/* ----- touch: tap = click, hold = right click, drag = drag, two fingers = scroll / zoom ----- */
const touches = new Map();
let gesture = null;

function showDot(x, y) {
  const dot = $('cursorDot');
  const r = stage.getBoundingClientRect();
  dot.style.left = `${x - r.left}px`;
  dot.style.top = `${y - r.top}px`;
  dot.hidden = false;
}
function touchDown(e) {
  if (ctl.mode === 'trackpad') return tpDown(e);
  stage.setPointerCapture(e.pointerId);
  touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
  if (touches.size === 1) {
    gesture = { kind: 'pending', x0: e.clientX, y0: e.clientY, t0: performance.now() };
    gesture.hold = setTimeout(() => {
      if (gesture?.kind !== 'pending') return;
      const p = toRemote(gesture.x0, gesture.y0);
      if (!p) return;
      gesture.kind = 'done';
      navigator.vibrate?.(20);
      sendInput({ t: 'Move', ...p });
      sendInput({ t: 'Button', button: 'Right', down: true });
      sendInput({ t: 'Button', button: 'Right', down: false });
    }, 550);
  } else if (touches.size === 2) {
    if (gesture?.kind === 'drag') sendInput({ t: 'Button', button: 'Left', down: false });
    clearTimeout(gesture?.hold);
    const [a, b] = [...touches.values()];
    gesture = { kind: 'two', dist: Math.hypot(a.x - b.x, a.y - b.y), cx: (a.x + b.x) / 2, cy: (a.y + b.y) / 2, scroll: 0 };
  }
}
function touchMove(e) {
  if (ctl.mode === 'trackpad') return tpMove(e);
  if (!touches.has(e.pointerId)) return;
  touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
  if (!gesture) return;
  if (gesture.kind === 'pending' && Math.hypot(e.clientX - gesture.x0, e.clientY - gesture.y0) > 10) {
    clearTimeout(gesture.hold);
    const p = toRemote(gesture.x0, gesture.y0);
    if (!p) return (gesture.kind = 'done');
    gesture.kind = 'drag';
    sendInput({ t: 'Move', ...p });
    sendInput({ t: 'Button', button: 'Left', down: true });
  }
  if (gesture.kind === 'drag') {
    const p = toRemote(e.clientX, e.clientY);
    if (p) queueMove(p);
    showDot(e.clientX, e.clientY);
  } else if (gesture.kind === 'two' && touches.size === 2) {
    const [a, b] = [...touches.values()];
    const dist = Math.hypot(a.x - b.x, a.y - b.y);
    const cx = (a.x + b.x) / 2;
    const cy = (a.y + b.y) / 2;
    const r = stage.getBoundingClientRect();
    if (Math.abs(dist - gesture.dist) > 4) {
      // Pinch zoom around the fingers' midpoint.
      const old = view.fit * view.scale;
      view.scale = Math.min(5, Math.max(1, view.scale * (dist / gesture.dist)));
      const s = view.fit * view.scale;
      view.x = cx - r.left - ((cx - r.left - view.x) * s) / old;
      view.y = cy - r.top - ((cy - r.top - view.y) * s) / old;
      gesture.dist = dist;
    }
    if (view.scale > 1.01) {
      view.x += cx - gesture.cx;
      view.y += cy - gesture.cy;
    } else {
      gesture.scroll += cy - gesture.cy;
      const steps = Math.trunc(gesture.scroll / 40);
      if (steps) {
        gesture.scroll -= steps * 40;
        sendInput({ t: 'Scroll', dx: 0, dy: -steps });
      }
    }
    gesture.cx = cx;
    gesture.cy = cy;
    layoutStage();
  }
}
function touchUp(e, cancelled) {
  if (ctl.mode === 'trackpad') return tpUp(e, cancelled);
  touches.delete(e.pointerId);
  if (!gesture) return;
  clearTimeout(gesture.hold);
  if (gesture.kind === 'pending' && !cancelled) {
    const p = toRemote(gesture.x0, gesture.y0);
    if (p) {
      sendInput({ t: 'Move', ...p });
      sendInput({ t: 'Button', button: 'Left', down: true });
      sendInput({ t: 'Button', button: 'Left', down: false });
      showDot(gesture.x0, gesture.y0);
    }
  } else if (gesture.kind === 'drag') {
    sendInput({ t: 'Button', button: 'Left', down: false });
  }
  if (touches.size === 0) gesture = null;
}

/* ----- trackpad mode: the phone is a laptop trackpad ----- */
const prefs = {
  get: (k) => { try { return localStorage.getItem(k); } catch { return null; } },
  set: (k, v) => { try { localStorage.setItem(k, v); } catch {} },
};
const ctl = {
  mode: prefs.get('rd.mode') || (isTouch ? 'trackpad' : 'touch'),
  sens: Number(prefs.get('rd.sens')) || 1,
};
const ptr = { x: 0.5, y: 0.5, localAt: 0 }; // normalised pointer on the remote screen
let tp = null;
let lastTapEnd = { t: 0, x: 0, y: 0 };

function pictureScale() {
  return view.fit * view.scale;
}
function drawPointer() {
  const v = state.viewer?.video;
  const el = $('pointer');
  // SVG elements have no .hidden property: toggle the attribute itself.
  if (!v || !v.width || !isTouch) return el.toggleAttribute('hidden', true);
  const s = pictureScale();
  el.style.transform = `translate(${view.x + ptr.x * v.width * s}px, ${view.y + ptr.y * v.height * s}px)`;
  el.toggleAttribute('hidden', false);
}
/* Keeps the pointer inside the visible part of a zoomed picture. */
function followPointer() {
  const v = state.viewer?.video;
  if (!v || view.scale <= 1.01) return;
  const s = pictureScale();
  const r = stage.getBoundingClientRect();
  const m = Math.min(r.width, r.height) * 0.15;
  const px = view.x + ptr.x * v.width * s;
  const py = view.y + ptr.y * v.height * s;
  if (px < m) view.x += m - px;
  if (px > r.width - m) view.x -= px - (r.width - m);
  if (py < m) view.y += m - py;
  if (py > r.height - m) view.y -= py - (r.height - m);
}
function movePointerBy(dx, dy, dt) {
  const v = state.viewer?.video;
  if (!v || !v.width) return;
  // Faster swipes travel further, like a laptop trackpad.
  const speed = Math.hypot(dx, dy) / Math.max(dt, 8);
  const gain = 1.4 * ctl.sens * (1 + Math.min(speed, 2.5) * 0.9);
  const s = pictureScale();
  ptr.x = Math.min(1, Math.max(0, ptr.x + (dx * gain) / (v.width * s)));
  ptr.y = Math.min(1, Math.max(0, ptr.y + (dy * gain) / (v.height * s)));
  ptr.localAt = performance.now();
  queueMove({ x: ptr.x, y: ptr.y });
  followPointer();
  layoutStage();
}
function click(button, times = 1) {
  sendInput({ t: 'Move', x: ptr.x, y: ptr.y });
  for (let i = 0; i < times; i++) {
    sendInput({ t: 'Button', button, down: true });
    sendInput({ t: 'Button', button, down: false });
  }
}
function tpDown(e) {
  stage.setPointerCapture(e.pointerId);
  const now = performance.now();
  touches.set(e.pointerId, { x: e.clientX, y: e.clientY, t: now });
  if (touches.size === 1) {
    // A touch right after a tap, near it, starts tap-and-drag.
    const again = now - lastTapEnd.t < 320 && Math.hypot(e.clientX - lastTapEnd.x, e.clientY - lastTapEnd.y) < 40;
    tp = { kind: again ? 'maybe-drag' : 'pending', x0: e.clientX, y0: e.clientY, t0: now, moved: 0 };
  } else if (touches.size === 2) {
    if (tp?.kind === 'drag') sendInput({ t: 'Button', button: 'Left', down: false });
    const [a, b] = [...touches.values()];
    tp = { kind: 'two', t0: now, moved: 0, dist: Math.hypot(a.x - b.x, a.y - b.y), cx: (a.x + b.x) / 2, cy: (a.y + b.y) / 2, sx: 0, sy: 0, zoomed: false };
  } else if (tp) {
    tp.kind = 'done';
  }
}
function tpMove(e) {
  const prev = touches.get(e.pointerId);
  if (!prev || !tp) return;
  const now = performance.now();
  const dx = e.clientX - prev.x;
  const dy = e.clientY - prev.y;
  touches.set(e.pointerId, { x: e.clientX, y: e.clientY, t: now });
  if (tp.kind === 'pending' || tp.kind === 'maybe-drag' || tp.kind === 'move' || tp.kind === 'drag') {
    tp.moved += Math.hypot(dx, dy);
    if (tp.moved < 6 && (tp.kind === 'pending' || tp.kind === 'maybe-drag')) return;
    if (tp.kind === 'maybe-drag') {
      tp.kind = 'drag';
      sendInput({ t: 'Move', x: ptr.x, y: ptr.y });
      sendInput({ t: 'Button', button: 'Left', down: true });
    } else if (tp.kind === 'pending') tp.kind = 'move';
    movePointerBy(dx, dy, now - prev.t);
  } else if (tp.kind === 'two' && touches.size === 2) {
    const [a, b] = [...touches.values()];
    const dist = Math.hypot(a.x - b.x, a.y - b.y);
    const cx = (a.x + b.x) / 2;
    const cy = (a.y + b.y) / 2;
    tp.moved += Math.hypot(cx - tp.cx, cy - tp.cy) + Math.abs(dist - tp.dist);
    if (Math.abs(dist - tp.dist) > 6 || tp.zoomed) {
      // Pinch: zoom around the fingers.
      tp.zoomed = true;
      const r = stage.getBoundingClientRect();
      const old = pictureScale();
      view.scale = Math.min(6, Math.max(1, view.scale * (dist / tp.dist)));
      const sc = pictureScale();
      view.x = cx - r.left - ((cx - r.left - view.x) * sc) / old + (cx - tp.cx);
      view.y = cy - r.top - ((cy - r.top - view.y) * sc) / old + (cy - tp.cy);
      layoutStage();
    } else {
      // Two-finger scroll, natural direction like macOS.
      tp.sx += cx - tp.cx;
      tp.sy += cy - tp.cy;
      const sy = Math.trunc(tp.sy / 22);
      const sx = Math.trunc(tp.sx / 22);
      if (sy || sx) {
        tp.sy -= sy * 22;
        tp.sx -= sx * 22;
        sendInput({ t: 'Scroll', dx: -sx, dy: -sy });
      }
    }
    tp.dist = dist;
    tp.cx = cx;
    tp.cy = cy;
  }
}
function tpUp(e, cancelled) {
  const now = performance.now();
  touches.delete(e.pointerId);
  if (!tp) return;
  if (!cancelled) {
    if ((tp.kind === 'pending' || tp.kind === 'maybe-drag') && now - tp.t0 < 300) {
      click('Left');
      lastTapEnd = { t: now, x: e.clientX, y: e.clientY };
      flashPointer();
    } else if (tp.kind === 'two' && !tp.zoomed && tp.moved < 12 && now - tp.t0 < 350) {
      click('Right');
      flashPointer();
      tp.kind = 'done';
    }
  }
  if (tp.kind === 'drag') sendInput({ t: 'Button', button: 'Left', down: false });
  if (touches.size === 0) tp = null;
  else if (tp.kind === 'two') tp.kind = 'done';
}
function flashPointer() {
  const el = $('pointer');
  el.classList.remove('tap');
  void el.getBoundingClientRect();
  el.classList.add('tap');
}

function setMode(mode) {
  ctl.mode = mode;
  prefs.set('rd.mode', mode);
  $('tModeText').textContent = mode === 'trackpad' ? 'Trackpad' : 'Toque';
  document.querySelectorAll('[data-mode]').forEach((b) => b.setAttribute('aria-checked', String(b.dataset.mode === mode)));
  $('gTrackpad').hidden = mode !== 'trackpad';
  $('gTouch').hidden = mode === 'trackpad';
  $('sensRow').hidden = mode !== 'trackpad';
  drawPointer();
}
function setSens(v) {
  ctl.sens = v;
  prefs.set('rd.sens', String(v));
  document.querySelectorAll('[data-sens]').forEach((b) => b.setAttribute('aria-checked', String(Number(b.dataset.sens) === v)));
}
document.querySelectorAll('[data-mode]').forEach((b) => (b.onclick = () => setMode(b.dataset.mode)));
document.querySelectorAll('[data-sens]').forEach((b) => (b.onclick = () => setSens(Number(b.dataset.sens))));
function openSheet() {
  $('sheet').hidden = false;
  $('sheetDone').focus();
}
$('sheetDone').onclick = () => {
  $('sheet').hidden = true;
  prefs.set('rd.sheetSeen', '1');
  stage.focus();
};
$('sheet').onclick = (e) => e.target === $('sheet') && $('sheetDone').onclick();
$('tMode').onclick = openSheet;
$('tMenu').onclick = () => {
  const open = $('session').classList.toggle('rail-open');
  $('tMenu').setAttribute('aria-expanded', String(open));
};
setMode(ctl.mode);
setSens(ctl.sens);

/* ----- on-screen keyboard (phone) ----- */
const held = new Set();
document.querySelectorAll('#keys [data-key]').forEach((b) => {
  b.addEventListener('pointerdown', (e) => e.preventDefault());
  b.onclick = () => {
    sendInput({ t: 'Key', key: b.dataset.key, down: true });
    sendInput({ t: 'Key', key: b.dataset.key, down: false });
    releaseMods();
    $('kbdInput').focus();
  };
});
document.querySelectorAll('#keys [data-mod]').forEach((b) => {
  b.addEventListener('pointerdown', (e) => e.preventDefault());
  b.onclick = () => {
    const k = b.dataset.mod;
    const on = !held.has(k);
    on ? held.add(k) : held.delete(k);
    b.setAttribute('aria-pressed', String(on));
    sendInput({ t: 'Key', key: k, down: on });
    $('kbdInput').focus();
  };
});
function releaseMods() {
  for (const k of held) sendInput({ t: 'Key', key: k, down: false });
  held.clear();
  document.querySelectorAll('#keys [data-mod]').forEach((b) => b.setAttribute('aria-pressed', 'false'));
}
const kbd = $('kbdInput');
function typeOnRemote(text) {
  if (!text) return;
  if (held.size) {
    // With a modifier held, send real key presses (Ctrl+C and friends).
    for (const ch of text) {
      sendInput({ t: 'Key', key: ch, down: true });
      sendInput({ t: 'Key', key: ch, down: false });
    }
    releaseMods();
  } else {
    sendInput({ t: 'Text', text });
  }
}
kbd.addEventListener('input', (e) => {
  if (e.isComposing) return;
  if (e.inputType && e.inputType.startsWith('delete')) {
    sendInput({ t: 'Key', key: 'Backspace', down: true });
    sendInput({ t: 'Key', key: 'Backspace', down: false });
  } else {
    typeOnRemote(kbd.value);
  }
  kbd.value = '';
});
kbd.addEventListener('compositionend', (e) => {
  typeOnRemote(e.data);
  kbd.value = '';
});
kbd.addEventListener('keydown', (e) => {
  if (e.key === 'Enter' || e.key === 'Backspace' && !kbd.value) {
    e.preventDefault();
    sendInput({ t: 'Key', key: e.key, down: true });
    sendInput({ t: 'Key', key: e.key, down: false });
  }
});

/* ---------------- drawer: chat + files ---------------- */

const chats = new Map(); // session -> [{fromMe, text, at}]

function openDrawer(session, tab) {
  state.drawerSession = session;
  $('drawer').hidden = false;
  selectTab(tab);
  renderChat();
  renderFiles();
  if (tab === 'chat') $('chatInput').focus();
}
function closeDrawer() {
  $('drawer').hidden = true;
  state.drawerSession = null;
  state.viewer && stage.focus();
}
function selectTab(tab) {
  const chat = tab === 'chat';
  $('tabChat').setAttribute('aria-selected', String(chat));
  $('tabFiles').setAttribute('aria-selected', String(!chat));
  $('paneChat').hidden = !chat;
  $('paneFiles').hidden = chat;
  if (chat) $('chatBadge').hidden = true;
}
$('tabChat').onclick = () => selectTab('chat');
$('tabFiles').onclick = () => selectTab('files');
$('drawerClose').onclick = closeDrawer;
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !$('drawer').hidden && document.activeElement !== stage) closeDrawer();
});

function renderChat() {
  const log = $('chatLog');
  const items = chats.get(state.drawerSession) || [];
  log.replaceChildren(...items.map((m) => {
    const li = document.createElement('li');
    li.className = m.fromMe ? 'me' : '';
    li.textContent = m.text;
    const t = document.createElement('small');
    t.textContent = m.at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    li.append(t);
    return li;
  }));
  $('chatEmpty').hidden = items.length > 0;
  log.scrollTop = log.scrollHeight;
}
$('chatForm').onsubmit = (e) => {
  e.preventDefault();
  const text = $('chatInput').value.trim();
  if (!text || state.drawerSession == null) return;
  invoke('send_chat', { session: state.drawerSession, text }).catch((err) => toast(String(err)));
  $('chatInput').value = '';
};

function renderFiles() {
  const list = $('fileList');
  const items = [...state.files.values()].filter((f) => f.session === state.drawerSession).reverse();
  list.replaceChildren(...items.map((f) => {
    const li = document.createElement('li');
    const done = f.done >= f.size;
    li.className = f.failed ? 'failed' : done ? 'done' : '';
    const name = Object.assign(document.createElement('div'), { className: 'fname', textContent: f.name });
    const meta = document.createElement('div');
    meta.className = 'fmeta';
    meta.textContent = f.failed
      ? `No se pudo ${f.incoming ? 'recibir' : 'enviar'}: ${f.failed}`
      : done
        ? `${f.incoming ? 'Recibido' : 'Enviado'} · ${fmtBytes(f.size)}${f.path ? ` · ${f.path}` : ''}`
        : `${f.incoming ? 'Recibiendo' : 'Enviando'} · ${fmtBytes(f.done)} de ${fmtBytes(f.size)}`;
    li.append(name, meta);
    if (!done && !f.failed) {
      const p = document.createElement('progress');
      p.max = f.size || 1;
      p.value = f.done;
      li.append(p);
    }
    return li;
  }));
}
$('fileInput').onchange = async (e) => {
  const session = state.drawerSession;
  for (const file of e.target.files) {
    const key = `${session}:out:${file.name}`;
    state.files.set(key, { session, name: file.name, done: 0, size: file.size, incoming: false });
    renderFiles();
    try {
      const data = new Uint8Array(await file.arrayBuffer());
      await invoke('send_file', data, { headers: { 'x-session': String(session), 'x-name': encodeURIComponent(file.name) } });
    } catch (err) {
      state.files.get(key).failed = String(err);
      renderFiles();
    }
  }
  e.target.value = '';
};

/* ---------------- host side ---------------- */

function renderHostBanner() {
  const el = $('hostBanner');
  if (!state.hosts.size) return (el.hidden = true);
  const [id, peer] = [...state.hosts.entries()].pop();
  el.replaceChildren();
  const p = document.createElement('p');
  p.textContent = state.hosts.size > 1 ? `${state.hosts.size} equipos controlan este equipo` : `${peer} está controlando este equipo`;
  const chat = Object.assign(document.createElement('button'), { className: 'btn ghost', textContent: 'Chat' });
  chat.onclick = () => openDrawer(id, 'chat');
  const files = Object.assign(document.createElement('button'), { className: 'btn ghost', textContent: 'Archivos' });
  files.onclick = () => openDrawer(id, 'files');
  const end = Object.assign(document.createElement('button'), { className: 'btn light', textContent: 'Terminar' });
  end.onclick = () => {
    for (const s of state.hosts.keys()) invoke('disconnect', { session: s });
  };
  el.append(p, chat, files, end);
  el.hidden = false;
}

/* Links that leave the app open in the system browser. */
document.querySelectorAll('a[data-external]').forEach((a) => {
  a.onclick = (e) => {
    e.preventDefault();
    (T.opener?.openUrl(a.href) ?? Promise.reject()).catch(() => window.open(a.href, '_blank'));
  };
});

/* ---------------- events from Rust ---------------- */

T.event.listen('session', ({ payload: ev }) => {
  const s = ev.session;
  const isViewer = state.viewer?.id === s;
  switch (ev.kind) {
    case 'started':
      if (ev.role === 'host') {
        state.hosts.set(s, ev.peer);
        renderHostBanner();
      } else {
        $('sPeer').textContent = ev.peer;
        if (state.pendingSave) {
          invoke('save_device', { device: { name: ev.peer, id: state.pendingSave.id, password: state.pendingSave.password } })
            .then(renderDevices)
            .catch(() => {});
          state.pendingSave = null;
        }
      }
      break;
    case 'path':
      if (isViewer) {
        const l = $('sLink');
        // Only reappear when something worth knowing changes: relay or a slow link.
        if (ev.relay !== state.viewer.relay || ev.rttMs > 200) flashStatus();
        state.viewer.relay = ev.relay;
        l.textContent = `${ev.relay ? 'Relay' : 'Directo'} · ${ev.rttMs} ms`;
        l.classList.toggle('relay', ev.relay);
        l.title = ev.relay ? 'Pasando por un servidor de apoyo; puede ir más lento.' : 'Conexión directa entre equipos.';
      }
      break;
    case 'cursor':
      // The real pointer moved (or settled): follow it unless the finger is driving.
      if (isViewer && performance.now() - ptr.localAt > 400) {
        ptr.x = Math.min(1, Math.max(0, ev.x));
        ptr.y = Math.min(1, Math.max(0, ev.y));
        drawPointer();
      }
      break;
    case 'screen':
      if (isViewer) {
        Object.assign(state.viewer, { monitors: ev.monitors, current: ev.current, region: ev.region });
        sentView = '0.00,0.00,1.00,1.00';
        $('tMonitor').hidden = ev.monitors < 2;
        $('tMonitorText').textContent = `Pantalla ${ev.current + 1}`;
        // Controlling a phone: Android's own buttons instead of clipboard and files.
        for (const b of ['tBack', 'tHome', 'tRecents']) $(b).hidden = !ev.touch;
        $('tClip').hidden = ev.touch;
        $('tFiles').hidden = ev.touch;
        if (ev.touch && !$('stageMsg').hidden) $('stageMsg').textContent = 'Esperando que acepten «Empezar» en el celular…';
      }
      break;
    case 'chat': {
      if (!chats.has(s)) chats.set(s, []);
      chats.get(s).push({ fromMe: ev.fromMe, text: ev.text, at: new Date() });
      if (state.drawerSession === s && !$('paneChat').hidden) renderChat();
      else if (!ev.fromMe) {
        if (isViewer) $('chatBadge').hidden = false;
        toast(`Mensaje: ${ev.text.slice(0, 60)}`, { label: 'Ver', run: () => openDrawer(s, 'chat') });
      }
      break;
    }
    case 'clipboard':
      // Desktop already applied it; phones need a tap to write the clipboard.
      if (isTouch && isViewer) toast('Portapapeles recibido', { label: 'Copiar', run: () => copyText(ev.text) });
      break;
    case 'file': {
      const key = `${s}:${ev.incoming ? 'in' : 'out'}:${ev.name}`;
      const f = state.files.get(key) || { session: s, name: ev.name, incoming: ev.incoming };
      Object.assign(f, { done: ev.done, size: ev.size, path: ev.path || f.path });
      state.files.set(key, f);
      if (state.drawerSession === s) renderFiles();
      if (ev.incoming && ev.path) toast(`Archivo recibido: ${ev.name}`);
      break;
    }
    case 'ended':
      if (state.hosts.delete(s)) renderHostBanner();
      if (state.drawerSession === s && !isViewer) closeDrawer();
      if (isViewer) closeSession(ev.reason);
      break;
  }
});

/* ---------------- start ---------------- */

loadInfo().catch((e) => toast(String(e)));
goOnline();
invoke('sessions').then((list) => {
  for (const s of list) if (s.role === 'host') state.hosts.set(s.id, s.peer);
  renderHostBanner();
});
