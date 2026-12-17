import { setupUpdates } from "./updates.js";
import { startSession, decodeKey } from "./ossm-secure.js";
// ---- State ----
// Settings in slider units: depth/stroke/speed in %, sensation -100..100
const DEFAULTS = {pattern: 0, depth: 75, stroke: 50, speed: 75, sensation: 0, duration: 20};
// Live playback runs this far behind the machine, to bridge WiFi jitter. It adapts to the
// measured lateness of the samples, between these limits.
const DELAY_MIN_MS = 60, DELAY_MAX_MS = 600;
const LATE_WINDOW = 500;    // samples (5 s) for the lateness estimate
const LIVE_WINDOW_S = 10;
const $ = id => document.getElementById(id);
const S = {
  mode: "live", units: "rel", delay: 150, late: [], delayT: 0, series: {p: true, v: false, a: false},
  preview: {...DEFAULTS}, device: null, duration: DEFAULTS.duration,
  info: {minPosition: 10, maxPosition: 190, rateHz: 100, patterns: [{idx: 0, name: "Simple Stroke", description: ""}]},  live: [], offset: null, count: 0, rateT: performance.now(), connected: false,
  expected: null, recorder: null, ws: null, control: false, code: null, lastPing: 0, authRetries: 0, notice: null, lastSet: 0, playing: false, playT: 0, lastFrame: performance.now(),
};
const span = () => S.info.maxPosition - S.info.minPosition;
const settings = () => S.mode === "live" && S.device ? S.device : S.preview;
try { const u = localStorage.getItem("ossm-units"); if (u === "abs" || u === "rel") S.units = u; } catch (e) {}

const root = $("device");
const css = name => getComputedStyle(root).getPropertyValue(name).trim();
const symbols={
 sun:'M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0',
 moon:'M20 15a9 9 0 0 1-11-11A9 9 0 1 0 20 15Z',
 options:'M4 6h3m4 0h9M4 12h9m4 0h3M4 18h3m4 0h9M11 6a2 2 0 1 1-4 0 2 2 0 1 1 4 0M17 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0M11 18a2 2 0 1 1-4 0 2 2 0 1 1 4 0',
 live:'M9 8a5 5 0 0 0 0 8m6-8a5 5 0 0 1 0 8M6 4a10 10 0 0 0 0 16M18 4a10 10 0 0 1 0 16M13.5 12a1.5 1.5 0 1 1-3 0 1.5 1.5 0 1 1 3 0',
 preview:'M2 12Q12 -3 22 12Q12 27 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0',
 graphs:'M9 4H4v5m11-5h5v5M9 20H4v-5m11 5h5v-5',
 wave:'M2 12c4 0 3-8 7-8s2 16 6 16 4-8 7-8',
 down:'M6 9l6 6 6-6',arr:'M9 5l7 7-7 7',close:'M6 6l12 12M6 18 18 6',
 depth:'M20 4v16M3 12h13m-5-5 5 5-5 5',stroke:'M3 12h18m-5-5 5 5-5 5M8 7l-5 5 5 5',
 speed:'M3 18a10 10 0 1 1 18 0H3Zm9-5 4-5',sensation:'M3 10v4m4-8v12m5-15v18m5-15v12m4-8v4',
 pause:'M6 4h3.5v16H6zM14.5 4H18v16h-3.5z',play:'M6 4l13 8-13 8z',stop:'M5 5h14v14H5z',
 firmware:'M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3',
 debug:'M8 8h8q2 0 2 3v4a6 6 0 0 1-12 0v-4q0-3 2-3Zm1-1V6a3 3 0 0 1 6 0v1M6 10 3 7m3 7H2m5 3-4 3m15-10 3-3m-3 7h4m-5 3 4 3m-9-6v6',
 update:'M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4',
 check:'M20 10a8 8 0 1 0-1 7m1-13v6h-6'
};
const ico=name=>'<svg class="ico '+name+'" aria-hidden="true" viewBox="0 0 24 24"><path d="'+symbols[name]+'" '+(['stop','pause','play'].includes(name)?'fill="currentColor"':'')+'/></svg>';
function label(id, name, txt="") {
  const button = $(id), key = name + txt;
  if (button.dataset.label === key) return;
  button.dataset.label = key;
  button.innerHTML = ico(name)+txt;
}
label('theme','sun'); label('options','options');label('graphs','graphs');label('close','close');
label('live','live','Live');label('preview','preview','Preview');label('stop','stop','Stop');
$('pick').insertAdjacentHTML('afterbegin',ico('wave'));$('pick').insertAdjacentHTML('beforeend',ico('down'));
label('debug','debug','Debug'+ico('arr'));
const fields=[['depth','Depth'],['stroke','Stroke'],['speed','Speed'],['sensation','Sensation']];
for(const [id,title] of fields){
 $('faders').insertAdjacentHTML('beforeend','<div class="fader"><label class="row" for="'+id+'">'+ico(id)+'<span id="'+id+'Name">'+title+'</span><output id="'+id+'Val" for="'+id+'"></output></label><div class="range"><input type="range" id="'+id+'" min="'+(id==='sensation'?-100:0)+'" max="100" aria-label="'+title+'"></div></div>');
 }
function fillRange(input){
 const pct=100*(+input.value-input.min)/Math.max(1,input.max-input.min),origin=+input.min<0?50:0;
 input.style.setProperty('--from',Math.min(pct,origin)+'%');
 input.style.setProperty('--to',Math.max(pct,origin)+'%');
}

try { root.classList.toggle("light",localStorage.getItem("ossm-theme")==="light"); } catch {}
function renderTheme(){ label("theme",root.classList.contains("light")?"moon":"sun"); }
renderTheme();
$("theme").onclick=()=>{
  root.classList.toggle("light"); renderTheme();
  try { localStorage.setItem("ossm-theme",root.classList.contains("light")?"light":"dark"); } catch {}
};
const titles={resistance:"Torque · Advanced",access:"Pair OSSM",debug:"Debug",graphs:"Motion graph",options:"Settings",firmware:"Firmware"};
function openPanel(id) {
  $("heading").textContent=titles[id];
  for(const name of Object.keys(titles)) $(name+"Panel").hidden=id!==name;
  if(!$("sheet").open) $("sheet").showModal();
  if (id === "graphs" || id === "debug") {
    if (S.recorder) recompute();
    else loadSim();
  }
  if (id === "resistance") { $("trackingMessage").textContent=""; renderResistance(); }
  $(id+"Panel").scrollTop=0;
  $("close").focus();
}
for(const id of Object.keys(titles)) $(id).onclick=()=>openPanel(id);
for(const button of document.querySelectorAll("[data-panel]")) button.onclick=()=>openPanel(button.dataset.panel);
$("close").onclick=()=>$("sheet").close();
const ota=setupUpdates(S,send,renderControls);
// ---- Torque: when it meets resistance ----
// Profiles are presets of the viewer: picking one sends all of its values.
const PROFILES = {
  Soft: {give: 25, hold: 2000, attempts: 2, gspeed: 40, rspeed: 15, rforce: "same", after: "reverse", creep: 0, detect: 350,
    desc: "Backs off far and waits, tries again slowly, then turns around."},
  Balanced: {give: 12, hold: 1000, attempts: 3, gspeed: 60, rspeed: 25, rforce: "same", after: "shorter", creep: 0, detect: 300,
    desc: "Backs off a little, waits a second, tries three times, then shortens the stroke."},
  Firm: {give: 5, hold: 400, attempts: 4, gspeed: 80, rspeed: 40, rforce: "same", after: "shorter", creep: 2, detect: 250,
    desc: "Barely backs off and returns quickly. Creeps 2 mm deeper each stroke."},
  Persistent: {give: 8, hold: 800, attempts: 6, gspeed: 60, rspeed: 20, rforce: "same", after: "shorter", creep: 3, detect: 300,
    desc: "Keeps trying, then shortens the stroke and creeps 3 mm deeper each stroke."},
};
const PROFILE_KEYS = ["give", "hold", "attempts", "gspeed", "rspeed", "rforce", "after", "creep", "detect"];
const RES_SLIDERS = {
  give: {name: "Give way", min: 0, max: 40, value: v => v ? v + " mm" : "stay where pushed", box: "resFaders"},
  hold: {name: "Hold", min: 0, max: 5000, step: 100, value: v => (v / 1000).toFixed(1) + " s", box: "resFaders"},
  attempts: {name: "Attempts", min: 1, max: 6, value: v => v >= 6 ? "keep trying" : String(v), box: "resFaders"},
  gspeed: {name: "Give-way speed", min: 10, max: 120, value: v => v + " mm/s", box: "advGive"},
  rspeed: {name: "Retry speed", min: 5, max: 60, value: v => v + " mm/s", box: "advRetry"},
  creep: {name: "Creep per stroke", hint: "with Shorter stroke", min: 0, max: 10, value: v => v ? v + " mm" : "off", box: "advAfter"},
  detect: {name: "React after", min: 100, max: 1000, step: 50, value: v => v + " ms", box: "advDetect"},
  output: {name: "Motor output", min: 5, max: 100, value: v => v + "%", box: "advMotor"},
  accel: {name: "Recovery acceleration", min: 50, max: 300, step: 10, value: v => v + " mm/s²", box: "advMotor"},
  error: {name: "Position error", min: 2, max: 10, value: v => v + " mm", box: "advMotor"},
};
for (const [k, d] of Object.entries(RES_SLIDERS))
  $(d.box).insertAdjacentHTML("beforeend", '<div class="fader"><label class="row" for="r_' + k + '"><span>' + d.name +
    (d.hint ? ' <span class="hint">· ' + d.hint + '</span>' : '') + '</span><output id="r_' + k + 'Val" for="r_' + k + '"></output></label>' +
    '<div class="range"><input type="range" id="r_' + k + '" min="' + d.min + '" max="' + d.max + '" step="' + (d.step || 1) + '" aria-label="' + d.name + '"></div></div>');
for (const name of [...Object.keys(PROFILES), "Custom"])
  $("profiles").insertAdjacentHTML("beforeend", '<button data-v="' + name + '" aria-pressed="false">' + name + '</button>');
const profileOf = t => Object.keys(PROFILES).find(n => PROFILE_KEYS.every(k => PROFILES[n][k] === t[k])) || "Custom";
// Values just set here, shown until the machine confirms them
const trackingEdit = {values: {}, at: 0, timer: null, pending: {}};
const resAllowed = () => S.mode === "live" && S.control && S.connected && !ota.busy && !!S.tracking;
function setTracking(values) {
  if (!resAllowed()) return;
  Object.assign(trackingEdit.values, values);
  Object.assign(trackingEdit.pending, values);
  Object.assign(S.tracking, values);
  trackingEdit.at = Date.now();
  // At most 10 updates per second, like the sliders
  if (!trackingEdit.timer) trackingEdit.timer = setTimeout(() => {
    if (resAllowed()) send({type: "tracking", ...trackingEdit.pending});
    trackingEdit.pending = {};
    trackingEdit.timer = null;
  }, 100);
  renderResistance();
}
function trackingState(m) {
  if (!m) return null;
  if (Date.now() - trackingEdit.at < 600) return {...m, ...trackingEdit.values};
  trackingEdit.values = {};
  return m;
}
for (const k of Object.keys(RES_SLIDERS)) $("r_" + k).oninput = e => setTracking({[k]: +e.target.value});
$("profiles").onclick = e => {
  const name = e.target.closest("button")?.dataset.v;
  if (!PROFILES[name]) return;
  const {desc, ...values} = PROFILES[name];
  setTracking(values);
};
for (const id of ["rforce", "after"]) $(id).onclick = e => {
  const v = e.target.closest("button")?.dataset.v;
  if (v) setTracking({[id]: v});
};
// Open unless chosen otherwise, as long as Start and Stop stay in view
let resChoice = null, resFits = null;
try { resChoice = localStorage.getItem("ossm-resistance"); } catch {}
$("resHead").insertAdjacentHTML("beforeend", ico("down"));
$("resHead").onclick = () => {
  resChoice = $("res").classList.contains("closed") ? "open" : "closed";
  try { localStorage.setItem("ossm-resistance", resChoice); } catch {}
  renderResistance();
};
$("advDone").onclick = () => $("sheet").close();
const torqueSelected = () => {
  const s = settings(), pattern = S.mode === "live" && S.control && S.selected != null ? S.selected : s.pattern;
  return S.info.patterns.find(p => p.idx === pattern)?.name === "Torque";
};
function renderResistance() {
  const t = S.tracking, supported = t?.give != null;
  const show = S.mode === "live" && supported && torqueSelected();
  $("res").hidden = !show;
  $("screen").classList.toggle("has-res", show);
  $("resistanceOption").hidden = !supported;
  if (!supported) return;
  const open = resChoice ? resChoice === "open" : resFits !== false;
  $("res").classList.toggle("closed", !open);
  $("resHead").setAttribute("aria-expanded", open);
  if (show && !resChoice && resFits === null) requestAnimationFrame(() => {
    if (resFits !== null || $("res").hidden) return;
    const screen = $("screen");
    resFits = screen.scrollHeight <= screen.clientHeight + 1;
    if (!resFits) renderResistance();
  });
  const profile = profileOf(t), allowed = resAllowed();
  $("resSummary").textContent = profile;
  $("profileDesc").textContent = PROFILES[profile]?.desc || "Your own settings.";
  for (const b of $("profiles").children) { b.setAttribute("aria-pressed", b.dataset.v === profile); b.disabled = !allowed; }
  for (const id of ["rforce", "after"]) for (const b of $(id).children) { b.setAttribute("aria-pressed", b.dataset.v === t[id]); b.disabled = !allowed; }
  for (const [k, d] of Object.entries(RES_SLIDERS)) {
    const input = $("r_" + k);
    if (t[k] == null) continue;
    if (document.activeElement !== input || !allowed) input.value = t[k];
    input.disabled = !allowed;
    fillRange(input);
    $("r_" + k + "Val").value = d.value(t[k]);
  }
  if (!allowed) $("trackingMessage").textContent = "Unlock controls to make changes.";
  else if ($("trackingMessage").textContent.startsWith("Unlock")) $("trackingMessage").textContent = "";
}
// The phase of the Torque pattern, for the chip above the graph
const PHASE_COLORS = {give: "#f5b34238", hold: "#5ab4ff38", retry: "#8b5cf640"};
function phaseText(now = performance.now()) {
  const t = S.tracking;
  if (!t?.phase) return null;
  switch (t.phase) {
    case "give": return "Giving way " + t.give + " mm";
    case "hold": return "Holding " + Math.max(0, t.hold / 1000 - (now - (S.holdAt ?? now)) / 1000).toFixed(1) + " s";
    case "retry": return "Retry " + t.attempt + (t.attempts >= 6 ? "" : " of " + t.attempts);
    default: return t.limit != null ? "Shorter stroke · " + Math.round(t.limit - S.info.minPosition) + " mm" : "Pushing";
  }
}
function renderChip(now) {
  const d = S.device, torque = S.info.patterns.find(p => p.idx === d?.pattern)?.name === "Torque";
  const show = S.mode === "live" && S.connected && torque && d.engine === "playing" && !!S.tracking?.phase;
  const chip = $("chip");
  if (chip.hidden !== !show) chip.hidden = !show;
  if (!show) return false;
  const text = phaseText(now), cls = "chip " + (S.tracking.phase === "push" ? "" : S.tracking.phase);
  if (chip.textContent !== text) chip.textContent = text;
  if (chip.className !== cls.trim()) chip.className = cls.trim();
  return true;
}
// ---- Simulation (firmware pattern code compiled to WebAssembly) ----
let loadingSim = false, simFailed = false;
async function loadSim() {
  if (S.recorder || loadingSim) return;
  loadingSim = true;
  simFailed = false;
  $("expTitle").textContent = "Loading simulator…";
  $("stN").textContent = "Loading…";
  try {
    const {default: initRecorder, TrajectoryRecorder} = await import("./trajectory_recorder.js");
    await initRecorder();
    S.recorder = new TrajectoryRecorder();
    $("expTitle").textContent = "Expected trajectory";
    recompute(true);
  } catch (e) {
    console.error(e);
    simFailed = true;
    $("stN").textContent = "Not available";
    $("expTitle").textContent = "Simulator not available";
  } finally {
    loadingSim = false;
  }
}
// Mirror tracking::motion_caps for the slider and the local simulator.
// The controller enforces the limit independently for every client.
const torqueOutput = s => Math.min((s.sensation+100)/2, S.tracking?.output ?? 100);
function speedLimit(s, pattern) {
  if (S.info.patterns.find(p=>p.idx===pattern)?.name !== "Torque") return 100;
  return Math.floor(50*Math.sqrt(torqueOutput(s)/100)+1e-5);
}
// What the sensation slider (x = -100..100) does in each pattern, from
// pattern-engine/src/patterns. scaled() mirrors PatternCtx::scale_sensation.
const scaled = (x, min, max) => min + (max - min) * (x / 100 + 1) / 2;
const steps = (min, max) => x => Math.max(1, Math.floor(scaled(x, min, max) + 1e-9)) + " steps";
const ratio = x => x > 0 ? "+" + x + "% · in faster" : x < 0 ? x + "% · out faster" : "0% · even";
const NO_EFFECT = {name: "Sensation (no effect)", inert: true};
const SENSATION = {
  "Torque": {name: "Force", value: x => (x + 100) / 2 + "%"},
  "Deeper": {name: "Steps", value: steps(2, 22)},
  "Insist": {name: "Steps", value: steps(2, 22)},
  "Jackhammer": {name: "Steps", value: steps(2, 22)},
  "Hammerjack": {name: "Steps", value: steps(2, 22)},
  "Pull": {name: "Steps", value: steps(2, 22)},
  "Push": {name: "Steps", value: steps(2, 22)},
  "Stutter": {name: "Steps & vibration", value: steps(5, 25)},
  "Half'n'Half": {name: "In/out speed ratio", value: ratio},
  "Teasing Pounding": {name: "In/out speed ratio", value: ratio},
  "Humanize": {name: "Variation", value: x => "up to " + Math.floor(scaled(x, 5, 40) + 1e-9) + "%"},
  "Knot": {name: "Knot position", value: x => Math.round(scaled(x, 10, 90)) + "%"},
  "Robo Stroke": {name: "Smooth ↔ robotic", value: x => Math.round(scaled(x, 0, 100)) + "%"},
  "Stop'n'Go": {name: "Pause length", value: x => (Math.floor(scaled(x, 100, 10000) + 1e-9) / 1000).toFixed(1) + " s"},
  "Simple Stroke": NO_EFFECT,
  "None": NO_EFFECT,
};
const sensationMeta = name => SENSATION[name] || {name: "Sensation"};
let lastKey = "";
function recompute(force) {
  if (!S.recorder) return;
  if (S.mode === "live" && (!$("sheet").open || ($("graphsPanel").hidden && $("debugPanel").hidden))) return;
  const s = settings(), speed = Math.min(s.speed, speedLimit(s, s.pattern));
  const key = [S.info.minPosition, S.info.maxPosition, s.pattern, s.depth, s.stroke, speed, s.sensation, S.duration].join();
  if (key === lastKey && !force) return;
  lastKey = key;
  const dt = S.recorder.timestep_ms(), n = Math.round(S.duration * 1000 / dt);
  const r = S.recorder.record(s.pattern, s.depth / 100, s.stroke / 100, speed / 100, s.sensation / 100, n);
  // The recorder works in fractions of the machine range
  const rp = r.position, rv = r.velocity, ra = r.acceleration, m = rp.length;
  r.free();
  const e = {n: m, t: new Float32Array(m), p: new Float32Array(m), v: new Float32Array(m), a: new Float32Array(m), peakV: 0, peakA: 0};
  for (let i = 0; i < m; i++) {
    e.t[i] = i * dt; e.p[i] = S.info.minPosition + rp[i] * span(); e.v[i] = rv[i] * span(); e.a[i] = ra[i] * span();
    e.peakV = Math.max(e.peakV, Math.abs(e.v[i])); e.peakA = Math.max(e.peakA, Math.abs(e.a[i]));
  }
  S.expected = e; S.playT = 0;
  updateStats();
}

// ---- Units ----

function fmtRate(x, unit) { return S.units === "rel" ? `${(x / span()).toFixed(3)} /${unit}` : `${x.toFixed(0)} mm/${unit}`; }
function updateStats() {
  const e = S.expected; if (!e) return;
  $("stVel").textContent = fmtRate(e.peakV, "s");
  $("stAcc").textContent = fmtRate(e.peakA, "s²");
  $("stN").textContent = e.n.toLocaleString();
}

// ---- Controls ----
const SLIDERS = ["depth", "stroke", "speed", "sensation"];
function playPauseAction() {
  switch (S.device?.engine) {
    case "idle":
    case "ready":
      return {type: "play", label: "Start"};
    case "playing":
    case "manual":
    case "homing":
      return {type: "pause", label: "Pause"};
    case "paused":
      return S.selected != null && S.selected !== S.device.pattern
        ? {type: "play", label: "Start"} : {type: "resume", label: "Resume"};
    default:
      return null;
  }
}

function renderPlayPause() {
  renderResistance();
  const live=S.mode==="live", action=playPauseAction();
  const unlocked=S.control && S.connected && !ota.busy;
  const showStop=unlocked && (live || !["idle","ready"].includes(S.device?.engine));
  $("fixedPin").hidden = !unlocked || !!S.info.codeChange;
  $("changePin").hidden = !unlocked || !S.info.codeChange;
  $("access").hidden = !!S.key;
  $("forget").hidden = !S.key;
  $("forget").disabled = ota.busy || (S.control && S.status?.motor !== "disabled");
  $("ctrlBtn").hidden=!live || unlocked;
  $("ctrlBtn").disabled=ota.busy || !!S.authPending || (S.connected && !S.info.control);
  $("ctrlBtn").textContent=ota.busy?"Update in progress…":!S.key?"Pair OSSM":!S.connected?"Connect":S.info.control?"Unlock controls":"View only";
  $("toggle").hidden=live && !unlocked;
  $("toggle").disabled=live && (!action || !!S.status?.fault || !S.status);
  const title=live ? action?.label || "Start" : S.playing ? "Pause" : "Start";
  label("toggle",title==="Pause"?"pause":"play",title);
  $("stop").hidden=!showStop;
  $("sheetStop").hidden=!unlocked || S.status?.motor==="disabled";
  label("stop","stop",live?"Stop":"Stop OSSM");
}
function renderControls(){
  const s=settings(),live=S.mode==="live";
  const sel=$("pattern");
  if(sel.patterns!==S.info.patterns) {
    sel.patterns=S.info.patterns;
    sel.replaceChildren(...sel.patterns.map(p=>new Option(p.name,p.idx)));
  }
  const pattern=live && S.control && S.selected!=null?S.selected:s.pattern;
  sel.value=pattern;
  const meta=S.info.patterns.find(p=>p.idx===pattern);
  $("patternName").textContent=meta?.name || "Choose pattern";
  $("patternDesc").textContent=meta?.description || "";
  const locked=live && (!S.control || !S.device || ota.busy);
  sel.disabled=locked;
  const limit=live && s.engine==="manual" && S.selected==null ? 100 : speedLimit(s,pattern);
  $("speed").max=limit;
  const feel=sensationMeta(meta?.name);
  if($("sensationName").textContent!==feel.name){
    $("sensationName").textContent=feel.name;
    $("sensation").setAttribute("aria-label",feel.name);
  }
  $("sensation").closest(".fader").classList.toggle("inert",!!feel.inert);
  for(const k of SLIDERS){
    const input=$(k);
    input.value=s[k];input.disabled=locked || (k==="speed" && !limit);fillRange(input);
    let value=s[k]+"%";
    if(k==="speed" && limit<100) value=input.value+"% · max. "+limit+"%";
    if(k==="sensation" && feel.value) value=feel.value(s[k]);
    // Torque: show the motor output when the tracking settings cap the force
    if(k==="sensation" && limit<100 && torqueOutput(s)<(s[k]+100)/2) value+=" · output "+torqueOutput(s)+"%";
    if(S.units==="abs" && (k==="depth" || k==="stroke")){
      const percent=k==="depth"?s.depth:Math.min(s.depth,s.stroke);
      value=Math.round(percent*span()/100)+" mm";
    }
    $(k+"Val").value=value;
  }
  $("duration").value=S.duration; $("durationV").value=S.duration+" s";fillRange($("duration"));
  $("modeNote").textContent=live
    ? S.control?"Drag the head to move it by hand. If the connection drops, the machine pauses.":"Unlock controls with your PIN."
    : "Preview runs locally. A pattern running on the machine keeps going.";
  $("liveCard").hidden=!live;
  $("reset").disabled=live;
  $("period").textContent=live?"Last 10 s":S.duration+" s";
  $("assembly").classList.toggle("manual",live && S.control && !ota.busy);
  for(const m of ["live","preview"]) $(m).setAttribute("aria-pressed",m===S.mode);
  for(const b of $("unitSeg").children) b.setAttribute("aria-pressed",b.dataset.v===S.units);
  label("firmware","firmware","Firmware"+(S.connected && /^\d+\.\d+\.\d+$/.test(S.info.firmware?.version)?" v"+S.info.firmware.version:"")+ico("arr"));
  renderPlayPause();
  ota.render();
}
for(const mode of ["live","preview"]) $(mode).onclick=()=>{
  if(mode==="preview") loadSim();
  if(S.mode===mode)return;
  if(mode==="preview" && S.device) S.preview={...S.device};
  S.mode=mode; S.playing=mode==="preview"; S.playT=0;
  cancelDrag(); renderControls(); recompute(true);
};
$("unitSeg").onclick = e => {
  const v = e.target.dataset.v; if (!v) return;
  S.units = v; updateStats(); renderControls();
  try { localStorage.setItem("ossm-units", v); } catch (e) {}
};
$("pattern").onchange = e => {
  const idx = +e.target.value;
  if (S.mode === "live" && (!S.control || !S.device || ota.busy)) return;
  if (S.mode === "live") {
    // Switches the running pattern; otherwise Play starts it
    S.selected = idx;
    if (S.device.engine === "playing") send({type: "play", pattern: idx});
  } else {
    S.preview.pattern = idx;
  }
  renderControls(); recompute();
};
for (const k of SLIDERS) $(k).oninput = e => {
  const value = +e.target.value;
  if (S.mode === "live" && (!S.control || !S.device || ota.busy)) return;
  const s = settings(), live = S.mode === "live";
  s[k] = value;
  if (live) sendSetting(k, value);
  // A higher output should not revive a previously capped speed.
  if (k === "sensation" && +$("speed").max < 100) {
    const speed = Math.min(+$("speed").value, speedLimit(s, +$("pattern").value));
    if (speed < s.speed) {
      s.speed = speed;
      if (live) sendSetting("speed", speed);
    }
  }
  renderControls(); recompute();
};
// ---- Control ----
function send(message) {
  if (S.ws && S.ws.readyState === 1 && S.session) S.ws.send(S.session.encrypt(JSON.stringify(message)));
}
const pendingSet = {};
function sendSetting(k, value) {
  pendingSet[k] = value / 100;
  S.lastSet = Date.now();
  // At most 10 updates per second
  if (!S.setTimer) S.setTimer = setTimeout(() => {
    if(S.control && !ota.busy) send({type: "set", ...pendingSet});
    for (const key in pendingSet) delete pendingSet[key];
    S.setTimer = null;
  }, 100);
}
// The machine stops if it does not hear from the controlling page for 2 s.
// Browsers slow down timers in background tabs to once a minute, so the
// heartbeat comes from a worker (not slowed down) and from incoming samples.
const PING_MS = 500;
let heartbeat = null;
try {
  heartbeat = new Worker(URL.createObjectURL(new Blob([`setInterval(() => postMessage(0), ${PING_MS})`])));
  heartbeat.onmessage = () => ping();
} catch (e) { setInterval(() => ping(), PING_MS); }
function ping() {
  if (!S.control || performance.now() - S.lastPing < PING_MS * 0.8) return;
  S.lastPing = performance.now();
  send({type: "ping"});
}
function setControl(on) {
  S.control = on;
  if (!on) {
    cancelDrag();
    clearTimeout(S.setTimer);
    S.setTimer = null;
    for (const key of Object.keys(pendingSet)) delete pendingSet[key];
  }
  S.selected = null;
  S.lastPing = 0;
  if (on) ping();
  renderControls();
}
function authenticate() {
  if (!S.connected || !S.code || !S.info.control || S.authPending || S.control) return;
  S.authPending = true;
  $("accessSubmit").disabled = true;
  renderPlayPause();
  send({type:"auth",code:S.code});
}

$("ctrlBtn").onclick=()=>{
  if (!S.key) return showAccess("pair");
  if (!S.connected) {
    if (!S.ws || S.ws.readyState === WebSocket.CLOSED) connect();
    return;
  }
  if (!S.control && S.info.control && !ota.busy) showAccess("unlock");
};
$("toggle").onclick=()=>{
  if(S.mode==="preview"){S.playing=!S.playing;renderPlayPause();return;}
  if(ota.busy || !S.status || S.status.fault)return;
  const action = playPauseAction();
  if (S.mode !== "live" || !S.control || !action) return;
  if (action.type === "play") send({type: "play", pattern: S.selected ?? settings().pattern});
  else send({type: action.type});
};

$("stop").onclick=$("sheetStop").onclick=()=>{
  cancelDrag();
  if(S.control) send({type:"stop"});
};
// The M5 and setup helper put credentials in the URL fragment. Never mix a
// new device's key with the PIN remembered for another device on this host.
const validPin = value => /^[0-9]{6}$/.test(value);
function restoreAccess() {
  const hash = new URLSearchParams(location.hash.slice(1));
  if (location.hash) history.replaceState(null, "", location.pathname);
  let savedKey = "", savedPin;
  try {
    savedKey = localStorage.getItem("ossm-key") || "";
    savedPin = localStorage.getItem("ossm-code");
  } catch {}
  S.keyText = hash.get("key") ?? savedKey;
  S.key = decodeKey(S.keyText);
  S.setup = hash.get("setup") === "1";
  const pin = hash.get("code") ?? (S.keyText === savedKey ? savedPin : null);
  S.code = S.key && validPin(pin) ? pin : null;
  S.codeRemembered = !!S.code && !hash.has("code");
  S.remember = !!S.code && !S.setup;
}
function rememberPin() {
  try {
    if (localStorage.getItem("ossm-key") !== S.keyText) return;
    if (S.remember) localStorage.setItem("ossm-code", S.code);
    else localStorage.removeItem("ossm-code");
  } catch {}
}
function forgetAccess() {
  try {
    if (localStorage.getItem("ossm-key") === S.keyText) {
      localStorage.removeItem("ossm-code");
      localStorage.removeItem("ossm-key");
    }
  } catch {}
  S.key = S.code = null;
  S.keyText = "";
  S.remember = S.codeRemembered = S.setup = false;
}
const accessOpen = () => $("sheet").open && !$("accessPanel").hidden;
function showAccess(mode, message = "") {
  const pair = mode === "pair", change = mode === "change";
  S.accessMode = mode;
  $("accessPanel").reset();
  $("helper").hidden = change;
  $("pairFields").hidden = !pair;
  $("accessKey").required = pair;
  $("pin").required = !pair;
  $("repeatRow").hidden = !change;
  $("repeatPin").required = change;
  $("remember").checked = S.remember;
  $("pinLabel").textContent = change ? "New PIN · 6 digits" : pair ? "PIN · optional" : "PIN · 6 digits";
  $("accessNote").textContent = pair ? "Pair once to use Live. This device remembers the key." :
    change ? "Choose 6 digits for the controls. Use the new PIN on your other devices too." :
    "Enter the PIN of your OSSM. You can also find it with the pairing helper or on the M5.";
  $("accessSubmit").textContent = pair ? "Pair" : change ? "Save PIN" : "Unlock";
  $("accessSubmit").disabled = !!S.pendingPin || S.authPending;
  $("accessMessage").textContent = message;
  openPanel("access");
  $("heading").textContent = pair ? "Pair OSSM" : change ? "Choose your own PIN" : "Unlock controls";
  if (!pair) $("pin").focus();
}
$("sheet").addEventListener("close", () => $("accessPanel").reset());
$("access").onclick = () => showAccess("pair");
$("changePin").onclick = () => showAccess("change");
$("forget").onclick = () => {
  if (!confirm("Remove the key and PIN of this OSSM from this browser? You will need to pair again.")) return;
  forgetAccess();
  location.reload();
};
$("accessPanel").onsubmit = event => {
  event.preventDefault();
  const pin = $("pin").value;
  const error = message => $("accessMessage").textContent = message;
  if (S.accessMode === "pair") {
    const value = $("accessKey").value.trim();
    const link = new URLSearchParams(value.split("#")[1] || "");
    const keyText = link.get("key") || value;
    const key = decodeKey(keyText);
    if (!key) return error("Check the pairing link or access key.");
    S.key = key;
    S.keyText = keyText;
    S.code = pin || (validPin(link.get("code")) ? link.get("code") : null);
    S.setup = link.get("setup") === "1";
    S.remember = $("remember").checked;
    S.codeRemembered = false;
    $("sheet").close();
    connect();
  } else if (S.accessMode === "unlock") {
    if (!S.connected) return error("Wait until the OSSM is connected again.");
    if (S.control || S.authPending) return;
    S.code = pin;
    S.remember = $("remember").checked;
    S.codeRemembered = false;
    S.authRetries = 0;
    authenticate();
  } else if (S.accessMode === "change") {
    if (pin !== $("repeatPin").value) return error("The PINs do not match.");
    if (!S.control || !S.connected || !S.info.codeChange || ota.busy) return error("Unlock controls first.");
    if (S.pendingPin) return;
    S.pendingPin = {pin, remember: $("remember").checked};
    $("accessSubmit").disabled = true;
    $("accessMessage").textContent = "Saving…";
    send({type:"code",code:pin});
  }
};
function pinReply(m) {
  if (!S.pendingPin) return;
  const {pin, remember} = S.pendingPin;
  S.pendingPin = null;
  if (m.ok) {
    S.code = pin;
    S.remember = remember;
    rememberPin();
  }
  if (!accessOpen() || S.accessMode !== "change") return;
  $("accessSubmit").disabled = false;
  if (m.ok) {
    $("sheet").close();
    setConn("PIN saved", true);
    setTimeout(() => {
      if (S.connected && $("conn").textContent === "PIN saved") setConn("Connected", true);
    }, 2500);
  } else {
    $("accessMessage").textContent = {
      fixed:"The PIN is fixed in this firmware.", moving:"Stop the OSSM before you change the PIN.",
      disconnected:"Connection lost. When you pair again, check which PIN was saved.",
      store_failed:"Saving on the OSSM failed.", invalid:"Use exactly 6 digits."
    }[m.reason] || "The PIN could not be changed.";
  }
}
$("duration").oninput = e => { S.duration = +e.target.value; renderControls(); recompute(); };
$("reset").onclick = () => { S.preview = {...DEFAULTS}; S.duration = DEFAULTS.duration; renderControls(); recompute(); };
for (const cb of document.querySelectorAll("[data-s]")) cb.onchange = () => { S.series[cb.dataset.s] = cb.checked; };

// ---- WebSocket ----
function setConn(text, on) { $("conn").textContent = text; $("conn").className = on ? "status on" : "status off"; }
let reconnect;
function connect() {
  clearTimeout(reconnect);
  if (!S.key) {
    setConn("Not paired", false);
    showAccess("pair");
    return;
  }
  setConn("Connecting…", false);
  const ws = new WebSocket(`ws://${location.host}/ws`);
  ws.binaryType = "arraybuffer";
  S.ws = ws; S.session = null;
  ws.onopen = () => setConn("Connecting…", false);
  ws.onclose = ev => {
    clearTimeout(S.authTimer);
    S.authPending = false;
    $("accessSubmit").disabled = false;
    if (S.pendingPin) pinReply({ok:false,reason:"disconnected"});
    S.connected = false; S.offset = null; S.live = []; S.late = []; S.session = null; S.status = null;
    S.tracking=null; S.device=null; S.lastMotion=null; ota.disconnect();
    setControl(false);
    renderStatus();
    if (ev.code === 4001) {
      forgetAccess();
      renderPlayPause();
      setConn("Not paired", false);
      showAccess("pair", "This access key does not match the OSSM.");
      return;
    }
    setConn("Offline", false);
    reconnect=setTimeout(connect, 1000);
  };
  ws.onmessage = ev => {
    if (typeof ev.data === "string") {
      // Only the handshake is plain text: the machine sends a salt, the page proves it knows the key
      const m = JSON.parse(ev.data);
      if (m.type !== "handshake" || !m.salt) return;
      S.session = startSession(S.key, m);
      ws.send(S.session.reply);
      return;
    }
    const text = S.session && S.session.decrypt(ev.data);
    if (text === null || text === undefined) { ws.close(); return; } // not from the machine
    handle(JSON.parse(text));
  };
}
function handle(m) {
    if (m.type === "hello") {
      S.connected = true; setConn("Connected", true);
      try {
        if (localStorage.getItem("ossm-key") !== S.keyText) localStorage.removeItem("ossm-code");
        localStorage.setItem("ossm-key", S.keyText);
      } catch {}
      S.info = m; $("stFw").textContent = `protocol ${m.protocol}`; renderControls(); recompute(true);
      S.authRetries = 3; authenticate();
    } else if (m.type === "tracking") {
      $("trackingMessage").textContent=m.ok?"":"Not applied. Unlock controls and try again.";
    } else if (m.type === "update") {
      ota.reply(m);
    } else if (m.type === "code") {
      pinReply(m);
    } else if (m.type === "auth") {
      S.authPending = false;
      $("accessSubmit").disabled = false;
      if (m.ok) {
        setControl(true);
        rememberPin();
        if (S.setup && S.info.codeChange) showAccess("change");
        else if (accessOpen()) $("sheet").close();
        S.setup = false;
      } else if (m.reason === "busy" && S.authRetries > 0) {
        // After a reconnect the old connection holds control until the machine notices it is gone (2 s)
        S.authRetries--;
        S.authTimer = setTimeout(authenticate, 1500);
      } else {
        const quiet = S.codeRemembered && m.reason !== "code";
        if (m.reason === "code") { S.remember = false; rememberPin(); }
        S.code = null; S.codeRemembered = false; setControl(false);
        // A remembered code that meets another controlling page just leaves this one watching
        if (!quiet) showAccess("unlock", {code: "Wrong PIN.", busy: "Another app has control.", disabled: "Controls are disabled."}[m.reason] || "Control refused.");
      }
    } else if (m.type === "control" && m.state === "lost") {
      // The machine stopped: take control back so the buttons stay, but do not restart it
      pinReply({ok:false});
      setControl(false);
      S.notice = "Connection interrupted";
      renderControls();
      S.authRetries = 3; authenticate();
    } else if (m.type === "error") {
      pinReply({ok:false});
      console.warn("OSSM:", m.message);
    } else if (m.type === "status") {
      S.status = m; ota.status(); renderPlayPause();
      // Homing measured the rail: its usable range replaces the one from hello
      if (m.maxPosition > m.minPosition && (m.minPosition !== S.info.minPosition || m.maxPosition !== S.info.maxPosition)) {
        S.info.minPosition = m.minPosition; S.info.maxPosition = m.maxPosition;
        renderControls(); recompute(true);
      }
      renderStatus();
    } else if (m.type === "motion") {
      ping();
      const now = performance.now(), dev = m.t / 1000;
      S.offset = S.offset === null ? now - dev : Math.min(S.offset + 0.001, now - dev);
      S.live.push({t: dev, p: m.measured ?? m.position, v: m.velocity, a: m.acceleration, ph: S.tracking?.phase});
      S.late.push(now - S.offset - dev);
      if (S.late.length > LATE_WINDOW) S.late.shift();
      while (S.live.length && S.live[0].t < dev - (LIVE_WINDOW_S + 1) * 1000) S.live.shift();
      S.count++;
      if (m.recovering && S.dragging) cancelDrag();
      S.lastMotion = m;
    } else if (m.type === "state") {
      if (m.tracking?.phase === "hold" && S.tracking?.phase !== "hold") S.holdAt = performance.now();
      S.tracking=trackingState(m.tracking);
      const pct = x => Math.round(x * 100);
      S.device = {
        // Keep showing the last pattern while the engine is idle
        pattern: m.pattern ?? (S.device ? S.device.pattern : 0),
        depth: pct(m.depth), stroke: pct(m.stroke), speed: pct(m.speed), sensation: pct(m.sensation),
        engine: m.engine,
      };
      if ((m.engine === "playing" || m.engine === "paused") && m.pattern === S.selected) S.selected = null;
      if (m.engine !== "manual" && m.engine !== "homing" && !S.dragging) S.target = null;
      // The machine runs again: the note about why it stopped is old news
      if (S.notice && ["homing", "playing", "manual"].includes(m.engine)) { S.notice = null; renderControls(); }
      // While controlling, keep what was just set until the machine confirms it
      if (S.control && Date.now() - S.lastSet < 500) {
        renderPlayPause();
        return;
      }
      if (S.mode === "live") { renderControls(); recompute(); } else renderPlayPause();
    }
}
const MOTOR = {disabled: "Off", enabled: "On", ready: "Ready", moving: "Moving", stopping: "Stopping", paused: "Paused"};
const HOMING = {not_homed: "Not calibrated", homing: "Calibrating…", homed: "Calibrated", failed: "Calibration failed"};
const FAULT = {tracking:"Tracking fault · check the motor and restart", motor_unresponsive: "Motor not responding", motor_power_cycle: "Restart the motor", board_setup: "Board fault"};
function renderStatus() {
  const m = S.status, set = (id, text, cls = "") => { $(id).textContent = text; $(id).className = cls; };
  if (!m) {
    for (const id of ["stMotor", "stHoming", "stFault", "stTorque", "stPos", "stMeasured", "stError", "stAmps", "stRecovery", "stUptime", "stReset", "stHeap", "stClients"]) set(id, "–");
    set("stSecure", S.session ? "securing…" : "–");
    return;
  }
  set("stMotor", MOTOR[m.motor] || m.motor);
  const homing = HOMING[m.homing] || m.homing;
  set("stHoming", m.homing === "homed" && m.homingMs ? `${homing} (${(m.homingMs / 1000).toFixed(1)} s)` : homing,
    m.homing === "homed" ? "good" : m.homing === "failed" ? "warn" : "");
  set("stFault", m.fault ? (FAULT[m.fault] || m.fault) : "None", m.fault ? "warn" : "good");
  set("stTorque", `${Math.round(m.torque * 100)}%`);
  const lm = S.lastMotion;
  set("stMeasured", lm?.measured != null ? ((lm.measured-S.info.minPosition).toFixed(1)+" mm") : "–");
  set("stError", lm?.errorMm != null ? (lm.errorMm.toFixed(1)+" mm") : "–");
  set("stAmps", lm?.currentA != null ? (lm.currentA.toFixed(2)+" A") : "–");
  const phase = S.tracking?.phase && (S.tracking.phase !== "push" || S.tracking.limit != null) ? phaseText() : null;
  set("stRecovery", m.fault==="tracking" ? "Blocked" : phase || (lm?.recovering ? "Active" : "Inactive"));
  set("stPos", lm ? `${(lm.position - S.info.minPosition).toFixed(1)} mm` : "–");
  const duration = s => s >= 3600 ? `${Math.floor(s / 3600)} h ${Math.floor(s / 60) % 60} min` : `${Math.floor(s / 60)} min ${s % 60} s`;
  set("stUptime", duration(m.uptime));
  // Why the machine restarted last time; after a crash also how long it ran and how low memory got
  const r = m.lastReset, crashed = r && ["panic", "watchdog", "brownout", "glitch"].includes(r.reason);
  set("stReset", r ? (r.reason === "power_on" ? "Power on" : r.reason) + (r.uptime != null ? ` after ${duration(r.uptime)}` : "") + (crashed && r.heapMin != null ? ` · ${(r.heapMin / 1024).toFixed(1)} KB free at least` : "") : "–", crashed ? "warn" : "");
  // The message of the panic that caused the last restart; the backtrace decodes with the firmware ELF
  const p = S.info.lastPanic;
  $("lblPanic").hidden = $("stPanic").hidden = !p;
  if (p) { set("stPanic", p.message, "warn"); $("stPanic").title = `Backtrace: ${p.backtrace.join(" ")}`; }
  set("stHeap", m.heapFree != null ? `${(m.heapFree / 1024).toFixed(1)} KB · lowest ${(m.heapMin / 1024).toFixed(1)} KB` : "–", m.heapMin != null && m.heapMin < 16384 ? "warn" : "");
  set("stClients", `${m.clients}${m.control === "other" ? " · another app controls" : ""}`);
  set("stSecure", "🔒 encrypted", "good");
}
setInterval(() => { if (S.status && $("sheet").open && !$("debugPanel").hidden) renderStatus(); }, 250);

// ---- Drawing helpers ----
function fit(c) {
  const r = c.getBoundingClientRect(), d = devicePixelRatio || 1;
  if (c.width !== Math.round(r.width * d) || c.height !== Math.round(r.height * d)) {
    c.width = Math.round(r.width * d); c.height = Math.round(r.height * d);
  }
  const ctx = c.getContext("2d"); ctx.setTransform(d, 0, 0, d, 0, 0); ctx.clearRect(0, 0, r.width, r.height);
  return [ctx, r.width, r.height];
}
function interp(t, ts, key, n) {
  // binary search in typed or object arrays
  let lo = 0, hi = n - 1;
  if (t <= ts(0)) return key(0);
  if (t >= ts(hi)) return key(hi);
  while (hi - lo > 1) { const mid = (lo + hi) >> 1; if (ts(mid) <= t) lo = mid; else hi = mid; }
  const k = (t - ts(lo)) / (ts(hi) - ts(lo) || 1);
  return key(lo) + (key(hi) - key(lo)) * k;
}

/** Chart in the style of the web simulator. pts(i) -> {t (ms), p, v, a} */
function drawChart(canvas, n, pts, t0, t1, labelOffset, cursor) {
  const [ctx, w, h] = fit(canvas);
  const L = 44, R = 10, T = 8, B = 22, pw = w - L - R, ph = h - T - B;
  const X = t => L + (t - t0) / (t1 - t0) * pw;
  ctx.font = "11px system-ui"; ctx.fillStyle = css("--dim"); ctx.strokeStyle = css("--grid"); ctx.lineWidth = 1;
  // Y grid (position)
  const rel = S.units === "rel", top = rel ? 1 : span(), step = rel ? 0.2 : (span() > 120 ? 40 : 20);
  ctx.textAlign = "right"; ctx.textBaseline = "middle";
  for (let y = 0; y <= top + 1e-9; y += step) {
    const py = T + ph - y / top * ph;
    ctx.beginPath(); ctx.moveTo(L, py); ctx.lineTo(L + pw, py); ctx.stroke();
    ctx.fillText(rel ? y.toFixed(1) : y.toFixed(0), L - 6, py);
  }
  // X grid
  const dur = (t1 - t0) / 1000, xs = dur <= 6 ? 1 : dur <= 12 ? 2 : dur <= 30 ? 5 : 10;
  ctx.textAlign = "center"; ctx.textBaseline = "top";
  for (let s = Math.ceil((t0 / 1000 - labelOffset) / xs) * xs; s <= (t1 / 1000 - labelOffset) + 1e-9; s += xs) {
    const px = X((s + labelOffset) * 1000);
    ctx.beginPath(); ctx.moveTo(px, T); ctx.lineTo(px, T + ph); ctx.stroke();
    ctx.fillText(`${Math.round(s)}s`, px, T + ph + 5);
  }
  ctx.save(); ctx.translate(11, T + ph / 2); ctx.rotate(-Math.PI / 2); ctx.textAlign = "center"; ctx.textBaseline = "middle";
  ctx.fillText(rel ? "Position" : "Position (mm)", 0, 0); ctx.restore();
  if (n < 2) return;
  // Series: position on its own axis, velocity/acceleration scaled to their peak
  let peakV = 1e-9, peakA = 1e-9;
  for (let i = 0; i < n; i++) { const q = pts(i); peakV = Math.max(peakV, Math.abs(q.v)); peakA = Math.max(peakA, Math.abs(q.a)); }
  const Y = {
    p: q => T + ph - (q.p - S.info.minPosition) / span() * ph,
    v: q => T + ph / 2 - q.v / peakV * ph / 2,
    a: q => T + ph / 2 - q.a / peakA * ph / 2,
  };
  ctx.save(); ctx.beginPath(); ctx.rect(L, T, pw, ph); ctx.clip();
  for (const [k, color, lw, alpha] of [["a", "--acc", 1, .8], ["v", "--vel", 1, .9], ["p", "--accent", 2, 1]]) {
    if (!S.series[k]) continue;
    ctx.strokeStyle = css(color); ctx.lineWidth = lw; ctx.globalAlpha = alpha; ctx.beginPath();
    for (let i = 0; i < n; i++) { const q = pts(i), x = X(q.t), y = Y[k](q); i ? ctx.lineTo(x, y) : ctx.moveTo(x, y); }
    ctx.stroke();
  }
  ctx.globalAlpha = 1;
  if (cursor !== undefined) {
    ctx.strokeStyle = css("--fg"); ctx.globalAlpha = .35; ctx.setLineDash([4, 4]);
    ctx.beginPath(); ctx.moveTo(X(cursor), T); ctx.lineTo(X(cursor), T + ph); ctx.stroke();
  }
  ctx.restore();
}

// SVG coordinates always match the rail, regardless of phone width.
const machine = $("assembly");
const clamp = x => Math.max(0, Math.min(1, x));
// Keep the motor and grip at their natural proportions. A short phone
// viewport needs a wider SVG coordinate range, not a stretched motor.
const rail = {right:230, length:200, hit:32};
const railX = fraction => rail.right - fraction * rail.length;
function layoutRail(width, height) {
  if (!width || !height) return;
  const mobile = getComputedStyle(machine).getPropertyValue("--wide-rail").trim() === "1";
  const scale = Math.min(width / (mobile ? 410 : 350), height / 108);
  // Cap the 84-unit housing at 134 CSS px on desktop. Extra width extends the rail.
  const viewWidth = mobile ? width / scale : Math.max(350, width / 1.6);
  // 98 SVG units from the resting grip to the far edge of the housing.
  rail.right = viewWidth - (mobile ? 98 + 10 / scale : 120);
  rail.length = rail.right - (mobile ? 22 / scale : 30);
  rail.hit = mobile ? Math.max(32, 22 / scale) : 32;
  machine.setAttribute("viewBox", `0 0 ${viewWidth} 108`);
  for (const id of ["motor", "motorShadow"])
    $(id).setAttribute("transform", `translate(${rail.right - 230} 0)`);
  $("ruler").setAttribute("transform", `translate(${railX(1)} 0) scale(${rail.length / 200} 1) translate(-30 0)`);
  $("shaft").setAttribute("width", viewWidth - 20);
  $("shine").setAttribute("d", `M9 42h${viewWidth - 36}`);
}
new ResizeObserver(([entry]) => {
  cancelDrag();
  layoutRail(entry.contentRect.width, entry.contentRect.height);
}).observe(machine);
function drawMachine(position) {
  const d = settings(), end = railX(d.depth / 100), start = railX(Math.max(0, d.depth - d.stroke) / 100);
  $("zone").setAttribute("x", end);
  $("zone").setAttribute("width", start - end);
  $("limits").setAttribute("d", `M${end} 12v70 M${start} 12v70`);
  $("travel").setAttribute("d", `M${end} 88H${start}`);
  S.tip = railX(clamp((position - S.info.minPosition) / span()));
  $("rod").setAttribute("transform", `translate(${S.tip + 6} 0)`);
}
const canDrag = () => S.mode === "live" && !S.lastMotion?.recovering && S.control && S.device && S.status && !S.status.fault && !ota.busy;
function point(ev) {
  return new DOMPoint(ev.clientX,ev.clientY).matrixTransform(machine.getScreenCTM().inverse());
}
let moveTimer, pointer;
function cancelDrag() {
  clearTimeout(moveTimer);
  moveTimer = pointer = S.target = null;
  S.dragging = false;
}
function move() {
  moveTimer = null;
  if (canDrag() && S.dragging) send({type:"move",position:S.target});
}
machine.onpointerdown = ev => {
  if (!canDrag() || !ev.isPrimary || ev.button !== 0 || S.tip == null) return;
  const p = point(ev);
  if (Math.abs(p.x-S.tip)>rail.hit || Math.abs(p.y-47)>Math.max(44,rail.hit)) return;
  pointer = ev.pointerId;
  machine.setPointerCapture(pointer);
  S.dragging = true;
  S.grabOffset = p.x-S.tip;
  ev.preventDefault();
};
machine.onpointermove = ev => {
  if (!S.dragging || pointer !== ev.pointerId) return;
  S.target = clamp((rail.right-point(ev).x+S.grabOffset)/rail.length);
  if (!moveTimer) moveTimer = setTimeout(move,50);
};
machine.onpointerup = ev => {
  if (pointer !== ev.pointerId) return;
  clearTimeout(moveTimer);
  if (S.target != null) move();
  cancelDrag();
};
machine.onpointercancel = machine.onlostpointercapture = cancelDrag;

// The overview is capped at one point per pixel. Full series are drawn
// only while the graph dialog is open.
function overview(n, pts, start, end, cursor) {
  const [ctx,w,h] = fit($("plot"));
  if (!w || !h || !n || end<=start) return;
  const x = t => (t-start)/(end-start)*(w-12);
  const y = p => h-6-clamp((p-S.info.minPosition)/span())*(h-12);
  const stride = Math.max(1,Math.ceil(n/w));
  // Torque: give way, hold and retry as bands
  for (let i=0;i<n-1;i+=stride) {
    const q=pts(i), color=q.ph && PHASE_COLORS[q.ph];
    if (!color) continue;
    const next=pts(Math.min(n-1,i+stride));
    ctx.fillStyle=color;
    ctx.fillRect(x(q.t),0,x(next.t)-x(q.t)+0.6,h);
  }
  ctx.strokeStyle = css("--purple");
  ctx.lineWidth = 2;
  ctx.lineJoin = "round";
  ctx.beginPath();
  for (let i=0;i<n;i+=stride) {
    const q=pts(i);
    ctx.lineTo(x(q.t),y(q.p));
  }
  const last = pts(n-1);
  ctx.lineTo(x(last.t),y(last.p));
  ctx.stroke();
  ctx.lineTo(x(last.t),h);
  ctx.lineTo(x(pts(0).t),h);
  const gradient = ctx.createLinearGradient(0,0,0,h);
  gradient.addColorStop(0,css("--violet"));
  gradient.addColorStop(1,"transparent");
  ctx.globalAlpha=.4;
  ctx.fillStyle=gradient;
  ctx.fill();
  ctx.globalAlpha=1;
  ctx.fillStyle=css("--purple");
  ctx.beginPath();
  ctx.arc(x(cursor?.t ?? last.t),y(cursor?.p ?? last.p),3.5,0,2*Math.PI);
  ctx.fill();
}
// ---- Main loop ----
// Plays the live samples late enough that nearly all of them have arrived: the 99th
// percentile of the recent lateness plus a margin. The delay grows quickly and shrinks
// slowly; both change the playback speed a little instead of jumping.
function adaptDelay(now, dt) {
  if (now - S.delayT > 250 && S.late.length > 50) {
    S.delayT = now;
    const sorted = [...S.late].sort((a, b) => a - b);
    S.delayTarget = Math.min(DELAY_MAX_MS, Math.max(DELAY_MIN_MS, sorted[Math.floor(sorted.length * 0.99)] + 25));
  }
  if (S.delayTarget === undefined) return;
  const diff = S.delayTarget - S.delay, step = Math.min(dt, 100);
  S.delay += diff > 0 ? Math.min(diff, step * 0.25) : Math.max(diff, -step * 0.03);
}
function frame() {
  requestAnimationFrame(frame);
  const now=performance.now(), dt=now-S.lastFrame;
  if(dt<1000/40) return;
  S.lastFrame=now;
  if(now-S.rateT>=1000) {
    $("stRate").textContent=Math.round(S.count*1000/(now-S.rateT))+" · "+Math.round(S.delay)+" ms";
    S.count=0; S.rateT=now;
  }
  const expanded=$("sheet").open && !$("graphsPanel").hidden;
  const e=S.expected, live=S.mode==="live";
  let pos=S.info.minPosition, cursor;
  const expected=i=>({t:e.t[i],p:e.p[i],v:e.v[i],a:e.a[i]});
  const engine=S.device?.engine;
  const states={playing:"Moving",paused:"Paused",ready:"Ready",homing:"Calibrating…",idle:"Stopped",manual:"Manual"};
  let state;
  if(live) {
    const L=S.live;
    adaptDelay(now,dt);
    const end=S.offset===null ? 0 : now-S.offset-S.delay;
    const start=end-LIVE_WINDOW_S*1000;
    let n=L.length;
    while(n && L[n-1].t>end) n--;
    if(n) pos=interp(end,i=>L[i].t,i=>L[i].p,L.length);
    overview(n,i=>L[i],start,end);
    if(expanded)drawChart($("liveChart"),n,i=>L[i],start,end,end/1000);
    state=!S.connected?"Offline":S.notice || states[engine] || "Waiting…";
  } else {
    state=S.playing?"Preview running":"Preview paused";
    if(e?.n){
      const total=e.t[e.n-1];
      if(S.playing && total) S.playT=(S.playT+dt)%total;
      cursor=S.playT;
      pos=interp(cursor,i=>e.t[i],i=>e.p[i],e.n);
      overview(e.n,expected,0,total,{t:cursor,p:pos});
    } else state=simFailed?"Tap Preview to reload":"Loading preview…";
    if(engine==="playing" || engine==="manual" || engine==="homing") state="OSSM active";
  }
  if(!renderChip(now) && live && S.lastMotion?.recovering) state="Torque · Limited tracking";
  if(S.status?.fault) state=FAULT[S.status.fault] || "Motor fault";
  if($("state").textContent!==state) $("state").textContent=state;
  $("dot").style.background=S.status?.fault?"var(--red)":(live?S.connected:S.playing)?"var(--green)":"var(--quiet)";
  drawMachine(pos);
  if(expanded && e?.n) drawChart($("expChart"),e.n,expected,0,e.t[e.n-1],0,cursor);
}
restoreAccess();
renderControls();
connect();
requestAnimationFrame(frame);
