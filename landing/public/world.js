import { createDispatch } from "./dispatch.js?v=57";
import { createArrival } from "./arrival.js?v=61";
// The Landscape of Agents world: a small city in one three.js scene that fills the page.
//   city.js     the plan: buildings, streets, and traffic; every feature is a building with a screen
//   land.js     the land around the city, which goes on in every direction
//   drones.js   the agents: small flying bots. One of them is the guide; the others patrol the streets
// The screen of the open building shows the product at work. That picture is HTML (screen.js), so its
// text is as sharp as in an editor. It lies under the canvas and shows through a hole in it, which lets
// the guide fly in front of it. sessions.js holds what happens on it.
//
// The guide follows activity along the edge of the screen, speaking in a chat bubble. Only
// one session plays at a time: play() drops the one before it. A tour is a list of stops, and moves on
// when a stop's sessions have finished. Colours mean one thing everywhere: green allowed, white needs a
// person, red denied. Sessions never move the camera, and the camera lifts above the skyline for longer trips.
// Under reduced motion every session shows its end.

import * as THREE from "./vendor/three/three.module.min.js";
import { OrbitControls } from "./vendor/three/addons/controls/OrbitControls.js";
import { RoomEnvironment } from "./vendor/three/addons/environments/RoomEnvironment.js";
import { RoundedBoxGeometry } from "./vendor/three/addons/geometries/RoundedBoxGeometry.js";
import { CHAPTERS, FEATURES, examples, byId, renderPanels, showFeature, explainStep, hasChapters } from "./features.js?v=62";
import { SESSIONS } from "./sessions.js?v=62";
import { preview } from "./walkthroughs.js?v=62";
import { createScreen } from "./screen.js?v=47";
import { createDrones } from "./drones.js?v=49";
import { buildCity, cityMap, BILLBOARD, FRONT_Y, PLAN, PLAZA_Z } from "./city.js?v=62";
import { createLand, height, HORIZON } from "./land.js?v=47";

// The panels are plain HTML, so they are filled even when WebGL is missing
renderPanels();

const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
let STILL = reducedMotion.matches;
const COMPACT = matchMedia("(max-width: 820px)").matches;
const C = { white: 0xffffff, ok: 0x86efac, warn: 0xe5e5e7, bad: 0xf87171 };
const SANS = "Geist, system-ui, sans-serif";
const $ = (selector) => document.querySelector(selector);
const canvas = $("#world"), pinLayer = $("#pins"), screenLayer = $("#screen");

// ------------------------------------------------------------------ renderer, or the flat page
let renderer;
try {
  renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: "high-performance" });
} catch {
  document.body.classList.remove("booting");
  document.body.classList.add("flat");
  console.info("WebGL is unavailable. Using the accessible guide.");
}
if (renderer) {
// Software WebGL needs a smaller framebuffer to keep flight responsive.
const gl=renderer.getContext(), info=gl.getExtension("WEBGL_debug_renderer_info");
const software=info && /swiftshader|llvmpipe|software/i.test(gl.getParameter(info.UNMASKED_RENDERER_WEBGL));
renderer.setPixelRatio(software ? .8 : Math.min(devicePixelRatio || 1, COMPACT ? 1.5 : 1.75));
renderer.toneMapping = THREE.ACESFilmicToneMapping;
renderer.toneMappingExposure = .9;
renderer.setClearColor(0x000000, 0);

const scene = new THREE.Scene();
scene.fog = new THREE.FogExp2(HORIZON, 0.00325);
const pmrem = new THREE.PMREMGenerator(renderer);
scene.environment = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
scene.environmentIntensity = .48;
pmrem.dispose();

const camera = new THREE.PerspectiveCamera(40, 1, 0.4, 1800);
camera.position.set(0, 70, 130);
const controls = new OrbitControls(camera, canvas);
controls.enableDamping = true;
controls.dampingFactor = 0.07;
controls.rotateSpeed = .72;
controls.zoomSpeed = .78;
controls.minDistance = 6;
controls.maxDistance = 300;
controls.screenSpacePanning = false; // panning moves along the ground
controls.maxPolarAngle = Math.PI * 0.5;
controls.target.set(0, 2, -6);

scene.add(new THREE.HemisphereLight(0xc0c0c4, 0x060607, 0.64));
const key = new THREE.DirectionalLight(0xffffff, 1.6);
key.position.set(60, 65, 23);
scene.add(key);
const rim = new THREE.DirectionalLight(0xd8d8dd, 0.6);
rim.position.set(-50, 30, -60);
scene.add(rim);

// ------------------------------------------------------------------ materials and builders
const MAT = {
  shell: new THREE.MeshStandardMaterial({ color: 0x1d1d22, metalness: 0.8, roughness: 0.3 }),
  steel: new THREE.MeshStandardMaterial({ color: 0xa4a4ad, metalness: 0.9, roughness: 0.26 }),
  bright: new THREE.MeshStandardMaterial({ color: 0xd8d8de, metalness: 0.7, roughness: 0.22 }),
  plinth: new THREE.MeshStandardMaterial({ color: 0x2c2d35, metalness: 0.3, roughness: 0.7 }),
};
const glow = (color, opacity = 1) => new THREE.MeshBasicMaterial({ color, transparent: opacity < 1, opacity, depthWrite: opacity >= 1 });
const rbox = (w, h, d, r = 0.12, seg = 3) => new RoundedBoxGeometry(w, h, d, seg, Math.min(r, w / 2, h / 2, d / 2));
const v3 = (x = 0, y = 0, z = 0) => new THREE.Vector3(x, y, z);
function mesh(geometry, material, x = 0, y = 0, z = 0) { const node = new THREE.Mesh(geometry, material); node.position.set(x, y, z); return node; }
const ease = (k) => (k < 0.5 ? 4 * k * k * k : 1 - Math.pow(-2 * k + 2, 3) / 2);
const sine = (k) => -(Math.cos(Math.PI * k) - 1) / 2;

/** A canvas texture with drawing on it, drawn again when the page's fonts have loaded. */
const surfaces = [];
function surface(width, height, draw) {
  const node = document.createElement("canvas");
  node.width = width;
  node.height = height;
  const g = node.getContext("2d"), texture = new THREE.CanvasTexture(node);
  texture.colorSpace = THREE.SRGBColorSpace;
  texture.anisotropy = 8;
  const redraw = () => { g.clearRect(0, 0, width, height); draw(g); texture.needsUpdate = true; };
  redraw();
  surfaces.push(redraw);
  return texture;
}
document.fonts?.ready.then(() => surfaces.forEach((redraw) => redraw()));

// ------------------------------------------------------------------ time: tweens, sessions, and the story
const tweens = new Set();
// Keep speech and screen motion on the same clock, including guided visits.
const demoDurationFactor = () => hasChapters(focusFeature) ? 1 : 1.22;
/** Animate over secs seconds, calling update(k) with k eased from 0 to 1. Resolves at the end.
    A "demo" tween is dropped when another session starts, which ends the older one where it stands. */
function tween(secs, update, curve = ease, tag = "demo") {
  return new Promise((resolve) => {
    if (STILL || secs <= 0) { update(1); resolve(); return; }
    tweens.add({ started:performance.now(), t: 0, secs: tag==="demo" ? secs * demoDurationFactor() : secs, update, curve, resolve, tag });
  });
}
const wait = (secs) => tween(secs, () => {});
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms)); // real time, for tours
const storyLine = $("#caption");
let storyTimer, workflowPaused = false;
const story = { running: false, shown: 0, words: 0 };
/** Let the guide say something. tone: ok, warn, or bad, when it is a result. */
function note(text, tone = "", secs = 13) {
  clearTimeout(storyTimer);
  storyLine.querySelector(".line").textContent = text;
  storyLine.className = `on ${tone}`;
  guide?.light.color.setHex(C[tone] || C.white);
  story.shown = 0;
  story.words = text.split(" ").length;
  bubble.stale = true;
  if (secs && !(hasChapters(focusFeature) && story.running)) storyTimer = setTimeout(hush, secs * 1000);
}
/** Wait as long as the sentence in the bubble still needs. */
const read = () => wait(Math.max(0.3, THREE.MathUtils.clamp(1.4 + story.words * 0.32, 2.65, 6) - story.shown));
function hush() { clearTimeout(storyTimer); storyLine.className = ""; }
let plays = 0;
/** Run one session, ending any other. Resolves when it finishes; never, if another one takes over. */
function play(run, byTour = false) {
  settle();
  const id = ++plays, stop = tourToken;
  story.running = true;
  return Promise.resolve(run()).then(() => {
    if (id !== plays) return new Promise(() => {});
    story.running = false;
    // Something the visitor played during a tour: the tour goes on after it
    if (tour && !byTour) pause(2600).then(() => { if (tour && id === plays && stop === tourToken) step(1); });
  });
}
/** Drop the running session. */
function settle() {
  workflowPaused = false;
  plays++;
  for (const t of tweens) if (t.tag === "demo") tweens.delete(t);
  story.running = false;
  guide?.light.color.setHex(C.white);
}

// ------------------------------------------------------------------ pins: names in the world
const pins = [];
const projected = new THREE.Vector3();
/** A hover label projected onto a building. */
function pin({ at, label, sub, kind, onClick, shown }) {
  const node = document.createElement("div");
  node.className = `pin pin-${kind} off`;
  node.innerHTML = `<span><b>${label}</b>${sub ? `<small>${sub}</small>` : ""}</span>`;
  node.setAttribute("aria-hidden", "true");
  pinLayer.append(node);
  const entry = { node, at: v3(...at), kind, onClick, label, shown: shown || (() => entry === hovered) };
  pins.push(entry);
  return entry;
}
let hovered = null;
function placePins() {
  const width = canvas.clientWidth, height = canvas.clientHeight;
  for (const entry of pins) {
    projected.copy(entry.at).project(camera);
    const behind = projected.z > 1 || Math.abs(projected.x) > 1.15 || Math.abs(projected.y) > 1.15;
    const hidden = behind || inIntro() || !entry.shown();
    entry.node.classList.toggle("off", hidden);
    if (hidden) continue;
    let x = (projected.x * 0.5 + 0.5) * width;
    let y = (-projected.y * 0.5 + 0.5) * height;
    const half = entry.node.offsetWidth / 2 + 8;
    x = THREE.MathUtils.clamp(x, half, width - half);
    entry.node.style.transform = `translate3d(${x.toFixed(1)}px, ${y.toFixed(1)}px, 0)`;
  }
}

// ------------------------------------------------------------------ the land
const land_ = createLand(scene, { compact: COMPACT });
const city = buildCity(scene, { compact: COMPACT, glow });

// ------------------------------------------------------------------ the screens and signs of the buildings
const W = 11.2, H = 7, SCREEN_Y = 5.35, SCREEN_Z = 0.17;   // a screen: its size, and its centre
const clickables = [];
/** What a screen shows while its building is closed. */
const resting = (name, line) => surface(640, 400, (g) => {
  g.fillStyle = "#101012"; g.fillRect(0, 0, 640, 400);
  g.fillStyle = "#252528"; g.fillRect(0, 0, 640, 34);
  for (let dot = 0; dot < 3; dot++) { g.beginPath(); g.arc(20 + dot * 18, 17, 4.5, 0, 7); g.fillStyle = "#5c5c67"; g.fill(); }
  g.fillStyle = "#f1f1f4"; g.font = `600 62px ${SANS}`; g.fillText(name, 38, 205, 564);
  g.fillStyle = "#c4c4ce"; g.font = `400 29px ${SANS}`; g.fillText(line, 40, 256, 560);
});
/** The lit sign over a screen. */
const sign = (name) => surface(1024, 104, (g) => { g.fillStyle = "white"; g.textAlign = "center"; g.font = `500 45px ${SANS}`; g.fillText(name, 512, 78); });
/** The live screen is HTML under the canvas: this material leaves a hole there to see it through. */
const HOLE = new THREE.ShaderMaterial({ vertexShader: "void main() { gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }", fragmentShader: "void main() { gl_FragColor = vec4(0.0); }" });
/** Mount a building's screen and sign. */
function mount({ id, name, x, z }, line, onClick) {
  const group = new THREE.Group();
  group.position.set(x, FRONT_Y, z);
  city.buildings.get(id).add(group);
  const rest = new THREE.MeshBasicMaterial({ map: resting(name, line) });
  const picture = mesh(new THREE.PlaneGeometry(W, H), rest, 0, SCREEN_Y, SCREEN_Z);
  const frame = mesh(rbox(W + 0.36, H + 0.36, 0.3, 0.14), MAT.shell, 0, SCREEN_Y, 0);
  const letters = mesh(new THREE.PlaneGeometry(11, 1.12), new THREE.MeshBasicMaterial({ map: sign(name), transparent: true, depthWrite: false }), 0, 9.95, -0.12);
  group.add(frame, picture, letters);
  const entry = pin({ at: [x, 12.6, z], label: name, sub: line, kind: "object", onClick });
  entry.shown = () => entry === hovered && group.parent.visible;
  // Let visitors click the whole tower from the aerial map.
  const tower=mesh(new THREE.BoxGeometry(17,33,12),MAT.shell,x,16.5,z-5);
  tower.updateMatrixWorld();
  const deck=mesh(new THREE.BoxGeometry(33,12,10),MAT.shell,x,6,z-6);
  deck.updateMatrixWorld();
  for (const part of [frame, picture,tower,deck]) { part.userData.pin = entry; part.userData.site = id; clickables.push(part); }
  return { id, name, group, picture, rest };
}
const LINES = { reasons: "One request, twice", why: "Three agents, one codebase", products: "CLI, editor, dashboard", trust: "Check it yourself", get: "VS Code, DataSea and Crane" };
const NAMES = { home: "Main menu", features: "Workflows" };
const ORDER = ["home", "reasons", "why", "features", "products", "trust", "get"];
const stations = {}, plinths = {};
for (const place of PLAN) {
  if (place.landmark) { NAMES[place.id] = place.name; stations[place.id] = mount(place, LINES[place.id], () => clickStation(place.id)); }
  else plinths[place.id] = mount(place, byId.get(place.id).line, () => clickFeature(place.id));
}

// Match the directory to the four corners of the tower's display.
const billboard=$("#billboard");
let renderDispatch, stripTime=0;
billboard.querySelector(".tower-links").innerHTML=FEATURES.map(({id,name},i)=>
  `<a href="#${id}"><span aria-hidden="true">0${i+1}</span>${name}<svg class="icon" aria-hidden="true"><use href="#arrow"/></svg></a>`
).join("");
const atPlaza=()=>focusStation==="home" && !inIntro();
function placeBillboard(dt=0){
  const {width,height,y,z}=BILLBOARD;
  const front=camera.position.z-z;
  const show=atPlaza() && front>2 && Math.abs(camera.position.x)<front && front<210 && (!sky || descent>.3);
  billboard.hidden=!show;
  billboard.inert=!!journey || !!sky;
  if(!show) return;
  renderDispatch ??= createDispatch($("#dispatch"));
  if(!STILL) stripTime+=dt;
  renderDispatch(stripTime);
  billboard.style.opacity=sky ? THREE.MathUtils.smoothstep(descent,.64,.82) : 1;
  const corners=CORNERS.map(([dx,dy])=>{
    projected.set(dx*width/2,y+dy*height/2,z).project(camera);
    return [(1+projected.x)*innerWidth/2,(1-projected.y)*innerHeight/2];
  });
  billboard.style.transform=stretch(440,540,corners);
}

// ------------------------------------------------------------------ the agents
const { drone, tick: tickDrones } = createDrones({ glow, mesh, rbox });
const GUIDES = Object.fromEntries(["scout", "bee", "watch", "orbit"].map((kind) => { const agent = drone(kind, 0.62); agent.speed = 3.6; agent.group.visible = false; scene.add(agent.group); return [kind, agent]; }));
const KIND_OF = { rules:"scout", knowledge:"bee", work:"watch", review:"orbit", flows:"bee", network:"bee" };
let guide = GUIDES.scout;
guide.group.visible = true;
/** Choose the agent for a place: the tour's own, or the one of the feature's district. */
function pickGuide(id = focusFeature) {
  const chapter = byId.get(id)?.chapter || focusDistrict;
  const next = GUIDES[KIND_OF[id] || KIND_OF[chapter] || "scout"];
  if (next === guide) return;
  next.group.position.copy(guide.group.position);
  guide.group.visible = false;
  guide = next;
  guide.group.visible = true;
}
// Couriers orbit only the outlying sites.
const patrols=[];
function addPatrol(at,index){
  const agent=drone(["watch","bee","orbit"][index],2.45);
  Object.assign(agent,{at,index,patrol:true,speed:3});
  agent.group.rotation.x=-.14;
  agent.group.visible=false;
  patrols.push(agent);
  scene.add(agent.group);
}
for(const at of PLAN) for(let i=0;i<3;i++) addPatrol(at,i);

function patrol(time) {
  for(const d of patrols) {
    const {at,index:i}=d;
    const near = Math.hypot(at.x-controls.target.x,at.z-controls.target.z)<118;
    const show = near && (!current || journey) && city.buildings.get(at.id).visible;
    if (show) {
      const t=time*.17+i*2.1;
      d.target.set(at.x+Math.cos(t)*(24+i*3),13+i*3+Math.sin(t*2)*1.8,at.z-5+Math.sin(t)*(18+i*3));
      if(!d.group.visible) d.group.position.copy(d.target);
    }
    d.group.visible=!!show;
  }
}
// The trails sample world positions on the same clock as the patrols.
// A short history keeps the ribbon on the street when a drone turns.
const trails=patrols.map(agent=>{
  const shape=new THREE.BufferGeometry();
  const path=Array.from({length:24},()=>agent.target.clone());
  const vertices=new THREE.BufferAttribute(new Float32Array(path.length*3),3);
  const colors=new THREE.BufferAttribute(new Float32Array(path.length*3),3);
  path.forEach((_,i)=>{
    const t=(1-i/path.length)**2;
    colors.setXYZ(i,.48*t,t,.7*t);
  });
  shape.setAttribute("position",vertices);
  shape.setAttribute("color",colors);
  const line=new THREE.Line(shape,new THREE.LineBasicMaterial({vertexColors:true,transparent:true,blending:THREE.AdditiveBlending,depthWrite:false}));
  line.frustumCulled=false;
  scene.add(line);
  const target=mesh(new THREE.SphereGeometry(2.35,8,6),MAT.shell);
  target.visible=false;
  target.userData.pin={onClick:()=>{stopTour();location.hash=agent.at.id;}};
  clickables.push(target);
  return {agent,path,vertices,line,target};
});
let sampleTime=0;
function tracePatrols(dt) {
  sampleTime+=dt;
  for(const {agent,path,vertices,line,target} of trails) {
    if (!target.visible && agent.group.visible) path.forEach(p=>p.copy(agent.group.position));
    target.position.copy(agent.group.position);
    target.visible=agent.group.visible;
    target.updateMatrixWorld();
    line.visible=agent.group.visible;
    if(!line.visible || sampleTime<.06) continue;
    path.unshift(path.pop().copy(agent.group.position));
    path.forEach((p,i)=>vertices.setXYZ(i,p.x,p.y,p.z));
    vertices.needsUpdate=true;
  }
  if(sampleTime>=.06) sampleTime=0;
}

// ------------------------------------------------------------------ the live screen
// Its picture is HTML. Each frame the four corners of the open building's screen are found on the page,
// and the element is stretched onto them, under the canvas.
let current = null;         // the open building, or null on the overviews
const SIZE = COMPACT ? [560, 350] : [1000, 625];
const screen_ = createScreen(screenLayer, { wait, compact: COMPACT, tween, look: (x, y) => { focus = [x, y]; } });
let focus = null;           // where the guide should be, in the screen's pixels
Object.assign(screen_, { read, wait, say(text, tone) { note(text, tone); if (tone) screen_.result(); } });
Object.assign(screenLayer.style, { width: `${SIZE[0]}px`, height: `${SIZE[1]}px` });
const CORNERS = [[-1, 1], [1, 1], [1, -1], [-1, -1]];
let live = null;            // the building whose screen has the hole
function placeScreen() {
  if (live !== current) { if (live) live.picture.material = live.rest; live = current; }
  let shown = Boolean(current?.group.parent.visible);
  if (shown) {
    // From the side or from behind, the monitor's own picture is enough
    const group = current.group, eye = projected.copy(camera.position).sub(group.position);
    shown = eye.z > 2 && Math.abs(eye.x) < eye.z * 1.6;
  }
  if (shown) {
    const points = CORNERS.map(([x, y]) => {
      projected.set((x * W) / 2, SCREEN_Y + (y * H) / 2, SCREEN_Z + 0.01).add(current.group.position).project(camera);
      if (projected.z > 1) shown = false;
      return [(projected.x * 0.5 + 0.5) * innerWidth, (-projected.y * 0.5 + 0.5) * innerHeight];
    });
    if (shown) screenLayer.style.transform = stretch(...SIZE, points);
  }
  screenLayer.classList.toggle("off", !shown);
  if (current) current.picture.material = shown ? HOLE : current.rest;
}
/** The CSS matrix that lays a w × h box onto four points (top left, top right, bottom right, bottom left). */
function stretch(w, h, [[x0, y0], [x1, y1], [x2, y2], [x3, y3]]) {
  const ax = x1 - x2, bx = x3 - x2, cx = x0 - x1 + x2 - x3, ay = y1 - y2, by = y3 - y2, cy = y0 - y1 + y2 - y3;
  const det = ax * by - bx * ay, g = (cx * by - bx * cy) / det, k = (ax * cy - cx * ay) / det;
  const m = [(x1 - x0 + g * x1) / w, (y1 - y0 + g * y1) / w, 0, g / w, (x3 - x0 + k * x3) / h, (y3 - y0 + k * y3) / h, 0, k / h, 0, 0, 1, 0, x0, y0, 0, 1];
  return `matrix3d(${m.map((value) => value.toFixed(8)).join(",")})`;
}
/** Put a session's first picture on the open monitor. */
function show(key, index = 0) {
  if(hasChapters(key) || key==="why" || focusStation==="get") hush();
  focus = null;
  return SESSIONS[key].open(screen_, index);
}
/** Play one of a session's stories, from its first picture. */
const tell = (key, index, byTour) => play(() => {
  const start = show(key,index);
  return start ? start() : SESSIONS[key].tries[index](screen_);
}, byTour);

// ------------------------------------------------------------------ the guide and its chat bubble
const spot = new THREE.Vector3(), ray = new THREE.Vector3();
let guideOffset = 0;
const askGuide = $("#ask-guide"), questions = $("#questions");
const replies = [
  ...FEATURES.map(f=>[f.name,f.id]),
  ["Can I use this solo?", "Yes. Install Crane in your own repository."],
];
for (const [label, answer] of replies) {
  const button = document.createElement("button");
  button.textContent = label;
  button.addEventListener("click", () => {
    closeQuestions();
    stopTour();
    if (answer === "features" || answer === "why" || byId.has(answer)) {
      if (location.hash === "#" + answer) route_();
      else location.hash = answer;
    } else {
      settle();
      note(answer);
      askGuide.focus({ preventScroll: true });
    }
  });
  questions.append(button);
}
function closeQuestions() {
  questions.hidden = true;
  askGuide.setAttribute("aria-expanded", "false");
}
askGuide.addEventListener("click", () => {
  if (!questions.hidden) return closeQuestions();
  questions.hidden = false;
  askGuide.setAttribute("aria-expanded","true");
  questions.firstElementChild.focus({preventScroll:true});
});
document.addEventListener("pointerdown", event => {
  if (!event.target.closest("#questions,#ask-guide")) closeQuestions();
});

// Track the action on a short rail along the lower edge. Projecting the
// rail through the lens keeps the guide there even while the camera flies.
function placeGuide(dt) {
  const wide = panelWide();
  const top = panelOf(focusStation).getBoundingClientRect().top;
  let x, y;
  const hover = STILL ? 0 : Math.sin(time*1.68) + .24*Math.sin(time*2.9);
  const drift = STILL ? 0 : Math.sin(time*.98);
  if (inIntro()) {
    // Ride the edge of the briefing card through the flight and the stop.
    const card = flyoverCard.getBoundingClientRect();
    const room = card.top - 78;
    const above = room > 90 || !wide;
    const left = above ? card.left + 80 + 22*drift : card.right + 60 + 9*drift;
    const height = above ? Math.max(100,card.top - 49) : 124;
    x = 2*left/innerWidth-1;
    y = 1-2*(height + hover*8)/innerHeight;
  } else if (current) {
    const next = focus ? clamp(focus[0]/SIZE[0],0,1) : .25;
    guideOffset += (next-guideOffset)*(STILL ? 1 : 1-Math.exp(-dt*1.45));
    const panel=panelOf(focusStation).getBoundingClientRect();
    const offset=leftPanel() ? panel.right+8 : 0;
    const room = wide && !offset ? panel.left : innerWidth-offset;
    const rail = wide ? clamp(room-450,80,380) : 36;
    const left = offset + (wide?66:38) + guideOffset*rail + drift*(wide?18:7);
    x = 2 * left / innerWidth - 1;
    const bottom = wide ? innerHeight - (tour ? (innerHeight <= 480 ? 94 : 125) : 53) : top - 45;
    y = 1 - 2 * (bottom + hover*(wide?9:6)) / innerHeight;
  } else {
    x = wide ? (focusStation === "home" ? -.78 : -.72) : -.65;
    y = wide ? (focusStation==="home" ? clamp(1-(top+72)/innerHeight,.13,.4) : .16)
             : clamp(1-2*(top-(innerHeight <= 710 ? 42 : 78))/innerHeight,-.65,.4);
  }
  spot.set(x,y,.5).unproject(camera);
  guide.target.copy(camera.position).addScaledVector(ray.copy(spot).sub(camera.position).normalize(),current || inIntro() ? 3 : 12);
  guide.group.position.copy(guide.target);
  guide.group.quaternion.copy(camera.quaternion);
  const distance = ray.copy(guide.group.position).sub(camera.position).dot(camera.getWorldDirection(spot));
  const large = wide && innerHeight > 480;
  const px = inIntro() ? (large ? 57 : 43) : current ? (large ? 48 : 32) : (large ? 68 : 52);
  if (!STILL && (current || inIntro())) {
    guide.group.rotateZ(.06*drift);
    guide.group.rotateY((guideOffset-.5)*.45+.08*hover);
  }
  guide.group.scale.setScalar(Math.max(.1, px * distance * 2 * Math.tan(camera.fov*Math.PI/360) / innerHeight));
}
const bubble = { stale:true, side:null, shift:0, age:0, avoid:[] };
const overlap = (a, b) => Math.max(0,Math.min(a.right,b.right)-Math.max(a.left,b.left))*Math.max(0,Math.min(a.bottom,b.bottom)-Math.max(a.top,b.top));
const clamp = THREE.MathUtils.clamp;
function placeBubble(dt) {
  guide.body.getWorldPosition(projected).project(camera);
  const x = (projected.x+1)*innerWidth*.5, y = (1-projected.y)*innerHeight*.5;
  const mobile = !panelWide();
  const top = mobile ? (tour ? 129 : 69) : 80;
  const sheet = panelOf(focusStation).getBoundingClientRect();
  const right = mobile || leftPanel() || focusStation==="home" ? innerWidth-9 : sheet.left-8;
  const bottom = mobile ? sheet.top-8 : innerHeight-(tour?76:10);
  const hidden = projected.z > 1 || x<5 || x>right || y<top || y>bottom;
  askGuide.hidden=hidden;
  storyLine.hidden=hidden || !questions.hidden;
  if (hidden) { closeQuestions(); return; }
  const small = mobile || innerHeight <= 480;
  const size = current ? (small?36:52) : (small?63:85);
  askGuide.style.width = askGuide.style.height = size+"px";
  askGuide.style.transform = "translate3d("+(x-size/2)+"px,"+(y-size/2)+"px,0)";
  if (!questions.hidden) {
    questions.style.transform = "translate3d("+clamp(x+size/2,8,right-questions.offsetWidth)+"px,"+clamp(y-55,top,Math.max(top,bottom-questions.offsetHeight))+"px,0)";
    return;
  }
  if(!storyLine.classList.contains("on")) return;
  const w=storyLine.offsetWidth, h=storyLine.offsetHeight;
  const sideGap=size*.65+8, gap=size*.49+7;
  if (current) {
    storyLine.dataset.tail = "right";
    const left = Math.min(x+sideGap, right-w);
    const upper = clamp(y-h/2,top,Math.max(top,bottom-h));
    storyLine.style.setProperty("--tail-y", clamp(y-upper,10,h-10)+"px");
    storyLine.style.transform = `translate3d(${left}px,${upper}px,0)`;
    return;
  }
  bubble.age-=dt;
  if(bubble.stale || bubble.age<=0) {
    bubble.avoid=[];
    if(!mobile && focusStation==="home") bubble.avoid.push(sheet);
    bubble.age=.14;
  }
  // Re-evaluate sides against the home panel and anchor to the face on this
  // frame. Hysteresis keeps the bubble from switching sides as the eyes bob.
  const candidates = [
    ["right", x+sideGap, y-h/2, 0], ["left", x-sideGap-w, y-h/2, 0],
  ];
  // Slide the bubble sideways to clear a nearby node while keeping its tail on the guide.
  for (const shift of [0, -.2*w, .2*w, -.38*w, .38*w]) {
    candidates.push(["above", x-w/2+shift, y-gap-h, shift], ["below", x-w/2+shift, y+gap, shift]);
  }
  let best;
  for (const [side,tx,ty,shift] of candidates) {
    const left=clamp(tx,9,Math.max(9,right-w)), upper=clamp(ty,top,Math.max(top,bottom-h));
    const rect={left,top:upper,right:left+w,bottom:upper+h};
    const overFace=overlap(rect,{left:x-sideGap,right:x+sideGap,top:y-gap,bottom:y+gap});
    let cost = overFace*40 + Math.hypot(left-tx,upper-ty)*2 + Math.abs(shift)*1.5;
    if (side!==bubble.side && !bubble.stale) cost+=380;
    for(const text of bubble.avoid) cost+=overlap(rect,text);
    if(!best || cost<best.cost) best={cost,side,left,upper,shift};
  }
  if (!bubble.stale && best.side===bubble.side) {
    const delta=(bubble.shift-best.shift)*Math.exp(-dt*22);
    best.left=clamp(best.left+delta,9,Math.max(9,right-w));
    best.shift+=delta;
  }
  bubble.shift=best.shift;
  bubble.side=storyLine.dataset.tail=best.side;
  bubble.stale=false;
  storyLine.style.setProperty("--tail-x",clamp(x-best.left,13,w-13)+"px");
  storyLine.style.setProperty("--tail-y",clamp(y-best.upper,11,h-11)+"px");
  storyLine.style.transform="translate3d("+best.left.toFixed(1)+"px,"+best.upper.toFixed(1)+"px,0)";
}

// ------------------------------------------------------------------ the camera
let focusStation = "home";
let focusFeature = null; // the feature whose page is open
let focusDistrict = null; // the district in view, on the Features panel
let flight = 0;
const panelOf = (station) => document.getElementById(station);
const panelWide = () => innerWidth > 820 || (innerWidth >= 640 && innerHeight <= 480);
const leftPanel = () => hasChapters(focusFeature) && panelWide();
/** The part of the page the world is visible in, in normalised device coordinates. */
function visibleRegion(station) {
  const header = 1 - (2 * 74) / innerHeight;
  const panel = panelOf(station), box = panel && !panel.hidden ? panel.getBoundingClientRect() : null;
  if (panelWide()) {
    if (station === "home") {
      const inset = clamp((1350 - innerWidth) * .6, 0, 260);
      return { x0: -1 + 2 * inset / innerWidth, x1: 1, y0: -header, y1: header };
    }
    const inset = 2*((box?.width || 326)+22)/innerWidth;
    const reserve = tour ? (innerHeight <= 480 ? 126 : 157) : 90;
    return { x0: leftPanel() ? -1+inset : -1, x1: leftPanel() ? 1 : 1-inset, y0: !current ? -0.92 : (2 * reserve) / innerHeight - 1, y1: header };
  }
  // On phones the panel is a sheet at the bottom (its height, not its top: the sheet slides in)
  const top = box && box.height ? innerHeight - 8 - box.height : innerHeight * 0.5;
  const above = current ? 82 : station === "home" && innerHeight <= 710 ? 48 : 0;
  return { x0: -1, x1: 1, y0: 1 - (2 * (top - 8 - above)) / innerHeight, y1: tour ? header - (2 * 56) / innerHeight : header };
}
const lens = [0, 0];
/** Move the picture on the page: shift is where the target appears, in device coordinates. */
function setLens(x, y) {
  lens[0] = x; lens[1] = y;
  camera.setViewOffset(innerWidth, innerHeight, (-x * innerWidth) / 2, (y * innerHeight) / 2, innerWidth, innerHeight);
}
/** A camera position, target, and lens shift that fit a box (half its width, half its height) into the
    visible region, seen from dir. The lens shifts instead of the camera, so the subject stays the
    pivot of a drag and keeps its shape beside the panel. */
function boxView(center, across, up, dir, station) {
  const region = visibleRegion(station), tan = Math.tan(THREE.MathUtils.degToRad(camera.fov) / 2);
  const distance = Math.max(across / ((tan * camera.aspect * (region.x1 - region.x0)) / 2), up / ((tan * (region.y1 - region.y0)) / 2));
  const target = v3(...center);
  return { position: target.clone().addScaledVector(dir, distance + 0.8), target, shift: [(region.x0 + region.x1) / 2, (region.y0 + region.y1) / 2] };
}
const LEVEL = v3(0, 0, 1), HIGH = v3(0, 0.8, 1).normalize(); // a screen is seen straight on, so its text stays square
/** The view of one building: its screen and its sign; on a phone, the screen alone. */
function stationView({ group: { position: { x, y, z } } }, panel) {
  return panelWide() && innerHeight > 480 ? boxView([x, y + 5.85, z], 6.5, 4.75, LEVEL, panel) : boxView([x, y + SCREEN_Y, z], W / 2 + 0.1, H / 2 + 0.15, LEVEL, panel);
}
function plazaView(){
  const {width,height,y,z}=BILLBOARD;
  const tangent=Math.tan(THREE.MathUtils.degToRad(camera.fov)/2);
  const distance=Math.max(height/(1.42*tangent),width/(1.74*tangent*camera.aspect));
  return {target:v3(0,y,z),position:v3(0,y-5,z+distance),shift:[0,-Math.min(.14,70/innerHeight)]};
}
function viewNow() {
  if (focusFeature) return stationView(plinths[focusFeature], "features");
  if (stations[focusStation]) return stationView(stations[focusStation], focusStation);
  if(focusStation==="features") return boxView([0,18,PLAZA_Z],36,31,HIGH,"features");
  return plazaView();
}
// In a long flight the camera pulls out of the current street, banks over
// the terrain, then settles at the destination before a demo starts.
let journey = null;
function closestSite(point) {
  let best = null, radius = 112;
  for (const place of PLAN) {
    const distance = Math.hypot(place.x-point.x, place.z-5-point.z);
    if (distance < radius) { best = place; radius = distance; }
  }
  return best;
}
function frameLandmarks() {
  const at = closestSite(controls.target);
  // Only the departure and arrival sites can appear on a long direct flight.
  const active = (!journey || journey.from === at || journey.to === at) ? at : null;
  for (const place of PLAN) city.buildings.get(place.id).visible = place === active;
}

async function flyTo({position,target,shift},secs,aerial=false) {
  const id=++flight;
  journey=null;
  if (STILL || secs===0) {
    controls.target.copy(target);
    camera.position.copy(position);
    setLens(...shift);
    return true;
  }
  const [sx,sy]=lens, t0=controls.target.clone(), p0=camera.position.clone();
  const dx=target.x-t0.x, dz=target.z-t0.z, span=Math.hypot(dx,dz);
  const travel=span>130;
  if (travel) {
    journey={from:closestSite(t0),to:closestSite(target)};
    held.clear();
  }
  const duration=travel ? clamp(3.6+span/335,4.3,6) : secs ?? clamp(p0.distanceTo(position)/21,.6,2.7);
  const smooth=THREE.MathUtils.smoothstep;
  const mix=THREE.MathUtils.lerp;
  const start=p0.clone().sub(t0), finish=position.clone().sub(target);
  const cruise=v3(-dx*.036,63,28-dz*.022);
  await tween(duration,k=>{
    if (flight!==id) return;
    // Ease out of a screen before leaving, and finish horizontal movement
    // before descending to the next monitor.
    let u = k;
    if (travel && start.y < 25) u *= smooth(k,.1,.38);
    if (travel && finish.y < 25) u += (1-u)*smooth(k,.68,.91);
    controls.target.lerpVectors(t0,target,u);
    if (travel) {
      const arch=Math.sin(Math.PI*u);
      const leave=smooth(k,0,.32), arrive=smooth(k,.68,1);
      // A sideways arc gives the road and the hills different apparent speeds.
      controls.target.x-=dz/span*arch*32;
      controls.target.z+=dx/span*arch*32;
      controls.target.y=mix(mix(t0.y,21,leave),target.y,arrive);
      camera.position.copy(start).lerp(cruise,leave).lerp(finish,arrive).add(controls.target);
    } else {
      camera.position.lerpVectors(p0,position,k);
      if (!aerial) camera.position.y+=Math.sin(Math.PI*k)*Math.min(span*.35,23);
    }
    setLens(mix(sx,shift[0],k),mix(sy,shift[1],k));
  },k=>k*k*(3-2*k),"camera");
  if (id===flight) journey=null;
  return id===flight;
}

// ------------------------------------------------------------------ places: panels, stations, and what they play
/** Open a building: its screen goes live, and the guide goes there. */
function open(station, key) {
  current = station;
  document.body.classList.toggle("monitor-open", !!station);
  pickGuide();
  if (station) show(key);
}
/** Show one place: its panel, the nav state, and the camera. quiet: nothing plays on arrival. */
function go(station, { enter=false, quiet = false, district = null, deferFlight = false } = {}) {
  if (!panelOf(station)?.classList.contains("station")) return;
  if(sky && !enter) leaveSky();
  const moved = station !== focusStation || Boolean(focusFeature) || district !== focusDistrict;
  closeQuestions();
  hovered=null;
  if (moved || !quiet) { settle(); hush(); }
  focusStation = station;
  focusDistrict = district;
  if (focusFeature || station === "features") { focusFeature = null; showFeature(null); }
  document.body.classList.remove("on-feature");
  $("#magnifier").close();
  document.body.classList.remove("on-zones");
  for (const id of ORDER) { const panel = panelOf(id); panel.hidden = id !== station; panel.classList.toggle("on", id === station); }
  for (const link of document.querySelectorAll("#links a[href^='#']")) link.toggleAttribute("aria-current", link.hash === "#" + station);
  document.body.dataset.station = station;
  for (const section of document.querySelectorAll("#feature-list section")) section.classList.toggle("on", section.dataset.chapter === district);
  if (![station, district, "commands", "feedback"].includes(location.hash.slice(1))) history.replaceState(null, "", station === "home" ? location.pathname : "#" + station);
  if (moved || station === "get") panelOf(station).scrollTop=0;
  if (district) {
    const chosen = $("#feature-list section.on");
    panelOf(station).scrollTop=chosen.offsetTop-20;
  }
  if (!moved && quiet && !deferFlight) return;
  const id = plays;
  if (station === "why") {
    setPlayback("▶ Play");
    $("#magnifier [data-chapter-name]").textContent = "Shared workspace";
  }
  if (station === "get" && moved) {
    for (const item of document.querySelectorAll("#get [data-preview][open]")) item.open = false;
  }
  if (stations[station]) open(stations[station], { products: "cli", trust: "sign" }[station] || station); else open(null);
  if (deferFlight) return;
  const aerial = !current && camera.position.y>35 && !district && moved && flight>0;
  return flyTo(viewNow(),aerial ? 2.65 : (flight===0 ? 0 : undefined),aerial).then(() => {
    if (quiet || id !== plays) return;
    if (station === "features") note("Select a workflow to see it in action.", "", 0);
    else if (station === "why") playTeam();
    else if (station === "reasons") playStory(station, 0);
    else if (station === "get") playInstall();
    else if (station === "products" || station === "trust") { const open = panelOf(station).querySelector("details[data-focus][open]"); if (open) playChoice(open.dataset.focus); else panelOf(station).querySelector("details[data-focus]").open = true; }
  });
}
/** Play a story of a front-row station. */
function playStory(station, index, byTour = false) {
  for (const button of document.querySelectorAll("[data-story]")) button.setAttribute("aria-pressed", String(Number(button.dataset.story) === index));
  return tell(station, index, byTour);
}
/** Play the session behind one of a panel's choices. */
const playChoice = (key, byTour = false) => tell(key, 0, byTour);
/** Open a feature: its page in the panel, the camera at its station, and (unless quiet) its first story. */
function openFeature(id, { quiet = false, exampleStep = 0 } = {}) {
  go("features", { quiet: true, deferFlight: true });
  settle();
  hush();
  focusFeature = id;
  showFeature(id);
  setPlayback("▶ Play");
  document.body.classList.add("on-feature");
  document.body.classList.toggle("on-zones",hasChapters(id));
  panelOf("features").scrollTop = 0;
  if (location.hash.slice(1) !== id) history.replaceState(null, "", "#" + id);
  open(plinths[id], id);
  const run = plays;
  return flyTo(viewNow(),flight===0 ? 0 : undefined).then(() => { if (run !== plays) return new Promise(() => {}); return quiet ? undefined : playTry(id, exampleStep); });
}
function setPlayback(label){
  for(const button of document.querySelectorAll("[data-playback], [data-team-play]")) button.textContent=label;
}
let lastTry = 0;
/** Play one of a feature's stories. */
function selectStep(index) {
  lastTry = index;
  if(focusFeature) $("#magnifier [data-chapter-name]").textContent=byId.get(focusFeature).tries[index];
  if(hasChapters(focusFeature)) explainStep(focusFeature,index);
}
function playTry(id, index, byTour = false) {
  if (!hasChapters(id) || byTour || tour || STILL) {
    selectStep(index);
    return tell(id,index,byTour);
  }
  // A direct visit plays the whole workflow. A chapter click seeks
  // within it. Guided city visits already advance on the tour clock.
  return play(async()=>{
    const run=plays;
    setPlayback("Ⅱ Pause");
    for(let i=index;i<byId.get(id).tries.length;i++){
      selectStep(i);
      const start=show(id,i);
      await start();
      if(run!==plays || STILL) break;
    }
    if(run===plays) setPlayback("↻ Replay");
  });
}
/** Clicking a feature's screen opens it; clicking it again plays its next story. */
function clickFeature(id) {
  if (focusFeature === id) playTry(id, (lastTry + 1) % byId.get(id).tries.length); else openFeature(id);
}
/** The same for the other destinations. */
function clickStation(id) {
  if (focusStation !== id) { location.hash = id; return; }
  if (id === "why") playTeam();
  else if (id === "reasons") playStory(id, $('[data-story="0"]').getAttribute("aria-pressed") === "true" ? 1 : 0);
  else if (id === "get") playInstall();
  else { const choices = [...panelOf(id).querySelectorAll("details[data-focus]")]; choices[(choices.findIndex((choice) => choice.open) + 1) % choices.length].open = true; }
}
// The map: the same city from above
const mapNode = $("#city-map");
mapNode.innerHTML = cityMap();
mapNode.hidden = false;
const here = mapNode.querySelector(".here");
mapNode.addEventListener("click", (event) => {
  const goal = event.target.closest("[data-go]");
  if (goal) { stopTour(); location.hash = goal.dataset.go; }
});
function placeMap() {
  const at = controls.target, id = focusFeature || focusStation;
  here.setAttribute("cx", clamp(at.x, -770,770).toFixed(1));
  here.setAttribute("cy", clamp(at.z, -400,750).toFixed(1));
  if (mapNode.dataset.at === id) return;
  mapNode.dataset.at = id;
  for (const node of mapNode.querySelectorAll("[data-go]")) node.classList.toggle("on", node.dataset.go === id);
}

// Navigation and interactive screen controls
function openDetails(id) { const node = document.getElementById(id); if (node && !node.open) node.open = true; node?.scrollIntoView({ block: "nearest" }); }
function playTeam() {
  setPlayback("Ⅱ Pause");
  return tell("why", 0).then(() => setPlayback("↻ Replay"));
}
function playInstall() {
  const choice = $("#get [data-preview][open]");
  return tell(choice?.dataset.preview || "get", 0);
}
for (const option of document.querySelectorAll("#get [data-preview]")) {
  option.addEventListener("toggle", () => {
    if (focusStation !== "get" || (!option.open && $("#get [data-preview][open]"))) return;
    if (!option.open && (journey || $("#screen [data-key=install]"))) return;
    playInstall();
    if (!panelWide() && !journey) flyTo(viewNow(), .45);
  });
}
$("#get").addEventListener("workspace-change", () => {
  if (focusStation === "get") playInstall();
});

document.addEventListener("click", (event) => {
  if (event.target.closest('#links a')?.hash === location.hash && arrival.hidden) {
    event.preventDefault();
    stopTour();
    route_();
    return;
  }
  if(event.target.closest('a[href="#home"]') && !arrival.hidden){
    event.preventDefault();
    $("#enter").click();
    return;
  }
  if(event.target.closest("[data-exit]")) { exitLandscape(); return; }
  const tryButton = event.target.closest("[data-try]"), storyButton = event.target.closest("[data-story]"), tourLink = event.target.closest("[data-tour]");
  const pane=event.target.closest("[data-pane]");
  if(pane){
    $("#magnifier svg").setAttribute("viewBox",pane.dataset.pane==="0"?"0 0 610 750":"610 0 590 750");
    for(const tab of document.querySelectorAll("[data-pane]")) tab.setAttribute("aria-pressed",String(pane===tab));
  }
  if(event.target.closest("[data-enlarge],[data-team-enlarge]")) $("#magnifier").showModal();
  if(event.target.closest("[data-dismiss]")) $("#magnifier").close();
  if (event.target.closest("[data-playback],[data-team-play]") && (hasChapters(focusFeature) || focusStation === "why")) {
    if(STILL || !story.running) {
      if (STILL) motion(false);
      if (focusStation === "why") playTeam();
      else playTry(focusFeature,0);
    }
    else {
      workflowPaused=!workflowPaused;
      setPlayback(workflowPaused?"▶ Resume":"Ⅱ Pause");
    }
  }
  if (tryButton && focusFeature) {
    const index=Number(tryButton.dataset.try);
    if(tour?.id===focusFeature) step(index-tour.index);
    else playTry(focusFeature,index);
  }
  if (storyButton) playStory("reasons", Number(storyButton.dataset.story));
  if (tourLink) startTour(tourLink.dataset.tour);
  if (event.target.closest("a[href^='#']")) stopTour();
});
for (const details of document.querySelectorAll("details[data-focus]")) details.addEventListener("toggle", () => {
  if (details.open && details.closest(".station").id === focusStation) playChoice(details.dataset.focus);
});

// Previous, next, and back to the overview on every panel
for (const id of ORDER.slice(1)) {
  const index = ORDER.indexOf(id);
  const bar = document.createElement("div");
  bar.className = "station-nav";
  const previous = ORDER[index - 1], next = ORDER[index + 1];
  bar.innerHTML = `<a href="#${previous}" class="btn-ghost" aria-label="Previous: ${NAMES[previous]}">←</a><a href="#${next || "home"}" class="btn-ghost">${NAMES[next || "home"]} →</a>`;
  if (id !== "why" && id !== "get") (id === "features" ? $("#feature-index") : panelOf(id)).append(bar);
  const close = document.createElement("a");
  close.href = "#home"; close.className = "icon-btn station-close"; close.setAttribute("aria-label", "Back to main menu");
  close.innerHTML = '<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M6 18 18 6"/></svg>';
  if(id==="features") panelOf(id).prepend(close);
  else panelOf(id).prepend($("#flyover-card .travel").cloneNode(true));
}

// Start at altitude on the root URL. Shared links still open the requested stop.
const arrival=$("#arrival"), sheet=$("#start-sheet");
let sky=null, clouds=null, descent=0;
const cloudScene=()=>clouds ??= createArrival(scene,drone);
function leaveSky(){
  sky?.hide();
  sky=null;
  arrival.hidden=true;
  sheet.close();
  document.body.classList.remove("in-clouds","descending");
}
$("#start-options").addEventListener("click",()=>{
  for(const item of sheet.querySelectorAll("[data-product]")){
    const product=item.dataset.product;
    const target=product==="cli" ? $("#download-button") : $(`[data-preview="${product}"] a[href^="https"]`);
    if (product==="cli") {
      const available=target.hasAttribute("href");
      item.setAttribute("aria-disabled",String(!available));
      item.querySelector("span").textContent=available ? "Download package" : $("#download-label").textContent;
      if (!available) {
        item.removeAttribute("href");
        continue;
      }
    }
    item.href=target.href;
  }
  sheet.showModal();
});
sheet.addEventListener("click",event=>{
  const r=sheet.getBoundingClientRect();
  if(event.target.closest("a") || event.clientX<r.left || event.clientX>r.right || event.clientY<r.top || event.clientY>r.bottom) sheet.close();
});
$("#enter").addEventListener("click",()=>{
  arrival.hidden=true;
  document.body.classList.replace("in-clouds","descending");
  go("home",{enter:true,quiet:true,deferFlight:true});
  cloudFlight(false);
});

// Reverse the descent from the current viewpoint, including mid-workflow.
function exitLandscape(){
  stopTour(false);
  settle();
  hush();
  closeQuestions();
  toggleMenu(false);
  held.clear();
  $("#magnifier").close();
  sky=cloudScene();
  descent=1;
  document.body.classList.add("descending");
  cloudFlight(true);
}
async function cloudFlight(outbound){
  const id=++flight;
  const start={position:camera.position.clone(),target:controls.target.clone(),shift:[...lens]};
  journey={from:closestSite(start.target),to:null};
  await tween(outbound ? 4.3 : 10,t=>{
    if(id!==flight) return;
    descent=outbound?1-t:t;
    const ground=outbound?start:plazaView(), altitude=1-descent;
    camera.position.copy(ground.position).add(v3(24*altitude,201*altitude**1.65,119*altitude));
    controls.target.copy(ground.target).add(v3(0,26*altitude,0));
    const framing=THREE.MathUtils.smoothstep(descent,.65,1);
    setLens(ground.shift[0]*framing,ground.shift[1]*framing);
  },t=>t*t*(3-2*t),"cloud-flight");
  if(id!==flight) return;
  journey=null;
  if(outbound){
    go("home",{enter:true,quiet:true,deferFlight:true});
    history.replaceState(null,"",location.pathname+location.search);
    document.body.classList.replace("descending","in-clouds");
    arrival.hidden=false;
    arrival.scrollTop=0;
    billboard.hidden=true;
    $("#enter").focus({preventScroll:true});
  }else{
    leaveSky();
    placeBillboard();
    billboard.querySelector("a").focus({preventScroll:true});
  }
}

function route_() {
  const hash = location.hash.slice(1);
  if (hash === "new") { go("reasons"); return; }
  if (hash === "commands" || hash === "feedback") { go("get"); openDetails(hash); return; }
  if (byId.has(hash)) { openFeature(hash); return; }
  if (CHAPTERS.some(({ id }) => id === hash)) { go("features", { district: hash }); return; }
  go(ORDER.includes(hash) ? hash : "home");
}
addEventListener("hashchange", () => { stopTour(); route_(); });

// ------------------------------------------------------------------ walkthroughs
const breath = () => pause(STILL ? 6500 : 1500);
const stopFeature = (feature) => ({ name: feature.name, async play(token) {
  await openFeature(feature.id, { quiet: true });
  for (let index = 0; index < feature.tries.length; index++) { if (token!==tourToken) return; await playTry(feature.id, index, true); await breath(); }
} });
const flyoverCard=$("#flyover-card");
const halo=mesh(new THREE.TorusGeometry(1,.008,8,80),glow(0xb9ebca,.8));
halo.rotation.x=-Math.PI/2;
halo.visible=false;
scene.add(halo);
const inIntro=()=>tour?.id==="intro";
let hoverView=null;
const READING_MS = 8200;
function scenicView(place, angle) {
  const target = v3(place.x, 18, place.z - 5);
  const wide = panelWide();
  // Frame the whole instrument in the space beside or above the card.
  const space = wide ? innerWidth - flyoverCard.offsetWidth - 28 : innerWidth;
  const height = innerHeight - 88 - (wide ? 0 : flyoverCard.offsetHeight + 18);
  const tan = Math.tan(camera.fov * Math.PI / 360);
  const distance = Math.max(65, 23 * innerHeight / (space * tan), 21 * innerHeight / (Math.max(130, height) * tan));
  const position = v3(Math.sin(angle), .78, Math.cos(angle)).normalize().multiplyScalar(distance).add(target);
  return {target, position, shift: [1 - space / innerWidth, 1 - (164 + height) / innerHeight]};
}
function clearSpotlight() {
  halo.visible = false;
  hoverView = null;
}
function glide(dt) {
  if (!hoverView || hoverView.flight !== flight) return;
  if (!STILL) hoverView.elapsed += dt;
  const {place, angle, elapsed} = hoverView;
  if (hoverView.sample) {
    const t = STILL ? 1 : Math.min(1,elapsed/1.65);
    hoverView.sample(t);
    if (t === 1) {
      flyoverCard.classList.add("arrived");
      hoverView.sample = null;
    }
  }
  const view = scenicView(place, angle + .32 * sine(Math.min(1, elapsed * 1000 / READING_MS)));
  camera.position.copy(view.position);
  if (view.shift[0] !== lens[0] || view.shift[1] !== lens[1]) setLens(...view.shift);
  halo.material.opacity = .72 + .14 * Math.sin(elapsed * 1.8);
}
function glimpse(place) {
  const {id, name} = place;
  const angle = place.x < 0 ? .14 : -.46;
  const example = examples[id];
  return { name, id, async play(token) {
    clearSpotlight();
    pickGuide(id);
    guide.light.color.setHex(C.white);
    flyoverCard.classList.remove("arrived");
    $("#watch-example").textContent = id==="zones" ? "Watch trust levels in VS Code →" : "Watch this example →";
    $("#flyover-title").textContent = name;
    $("#flyover-details .lede").textContent = byId.get(id).line;
    $("#flyover-details .example-request").textContent = example.request;
    const sample = preview($("#flyover-details .example-graphic"),id);
    $("#flyover-details .outcome").textContent = example.result;
    flyoverCard.dataset.tone = example.tone;
    flyoverCard.scrollTop = 0;
    await flyTo(scenicView(place,angle), undefined, true);
    if (tourToken !== token) return;
    hoverView = {place,angle,elapsed:0,flight,sample};
    halo.position.set(place.x,11.7,place.z-5);
    halo.scale.set(10,8,10);
    guide.light.color.setHex(C[example.tone]);
    halo.material.color.setHex(C[example.tone]);
    halo.visible = true;
    await pause(READING_MS);
  }};
}
// Fly between adjacent junctions in road order.
const circuit = PLAN.filter(place => place.district);
const INTRO = {name:"Meet Landscape",line:"Fly over all eight workflows.",stops:circuit.map(glimpse)};
$("#watch-example").addEventListener("click", () => {
  const {id} = tour.stops[tour.index];
  stopTour(false);
  openFeature(id, {exampleStep: examples[id].step});
});
const tourTile=([id,item])=>`<button type="button" data-tour="${id}"><b>${item.name}</b><span>${item.line}</span></button>`;
const workflows=Object.fromEntries(FEATURES.map(feature=>[feature.id,{
  name:feature.name,line:feature.line,
  stops:feature.tries.map((label,index)=>({
    name:feature.name,
    async play(token){
      if(focusFeature!==feature.id) await openFeature(feature.id,{quiet:true});
      if(token===tourToken) await playTry(feature.id,index,true);
    }
  }))
}]));
const TOURS = {
  intro:INTRO,
  all:{name:"All workflows",line:"Watch all eight workflows in detail.",stops:FEATURES.map(stopFeature)},
  ...workflows,
  ...Object.fromEntries(CHAPTERS.map(chapter=>[chapter.id,{
    name:chapter.name,line:chapter.line,stops:FEATURES.filter(f=>f.chapter===chapter.id).map(stopFeature)
  }])),
};
let tour = null;
let tourToken = 0; // changed with every stop so older callbacks cannot advance a new trip
const tourButton = $("#tour"), tourMenu = $("#tour-menu"), tourBar = $("#tour-bar");
$("#reason-tours").innerHTML = CHAPTERS.map(({id}) => tourTile([id, TOURS[id]])).join("");
tourMenu.innerHTML = `<h2>Walkthroughs</h2><div class="tours">${["intro","all",...Object.keys(workflows)].map(id => tourTile([id, TOURS[id]])).join("")}</div>`;
function toggleMenu(open = tourMenu.hidden) { tourMenu.hidden = !open; tourButton.setAttribute("aria-expanded", String(open)); }
function startTour(id) {
  stopTour();
  closeQuestions();
  if (id==="intro") {
    go("home",{quiet:true,deferFlight:true});
    settle();
    hush();
    document.body.classList.add("flyover");
    flyoverCard.hidden = false;
    flyoverCard.append(tourBar);
    controls.enabled=false;
    held.clear();
  }
  tour = { ...TOURS[id], id, index: -1 };
  toggleMenu(false);
  tourBar.hidden = false;
  document.body.classList.add("touring");
  if (focusFeature && focusFeature === id) flyTo(viewNow(), .6);
  step(1);
}
async function step(by) {
  if (!tour) return;
  closeQuestions();
  const index = tour.index + by;
  if (index >= tour.stops.length && inIntro()) {
    stopTour();
    return;
  }
  if (index >= tour.stops.length) { const { name } = tour; stopTour(); note(`That was “${name}”. Where next?`, "ok"); return; }
  tour.index = Math.max(0, index);
  const token = ++tourToken, stop = tour.stops[tour.index];
  $("#tour-name").textContent = stop.name;
  $("#tour-count").textContent = `${tour.index + 1} of ${tour.stops.length}`;
  $("#tour-fill").style.width = `${((tour.index + 1) / tour.stops.length) * 100}%`;
  $("#tour-back").disabled = tour.index === 0;
  $("#tour-next").textContent = tour.index === tour.stops.length - 1 ? "Finish" : "Next";
  await stop.play(token);
  if (token!==tourToken) return;
  if (!inIntro()) await pause(STILL ? 6000 : 2100);
  if (tour && token === tourToken) step(1);
}
function stopTour(returnHome = true) {
  if (!tour) return;
  const wasIntro=inIntro();
  tour = null;
  tourToken++;
  flight++;
  journey=null;
  settle();
  hush();
  tourBar.hidden = true;
  document.body.classList.remove("touring");
  if (!wasIntro && focusFeature && returnHome) flyTo(viewNow(), .6);
  if (wasIntro) {
    clearSpotlight();
    flyoverCard.hidden = true;
    $(".story").append(tourBar);
    controls.enabled=true;
    document.body.classList.remove("flyover");
    if (returnHome && (!location.hash || location.hash==="#home")) go("home");
  }
}
tourButton.addEventListener("click", () => toggleMenu());
$("#tour-back").addEventListener("click", () => step(-1));
$("#tour-next").addEventListener("click", () => step(1));
$("#tour-close").addEventListener("click", () => { stopTour(); });
document.addEventListener("pointerdown", (event) => { if (!tourMenu.hidden && !event.target.closest("#tour-menu, #tour")) toggleMenu(false); });
tourMenu.addEventListener("click", (event) => { if (event.target.closest("a")) toggleMenu(false); });

const raycaster = new THREE.Raycaster();
const pointer = new THREE.Vector2();
let down = null;
function hit(event) {
  if (sky || atPlaza() || inIntro() || journey) return null;
  const box = canvas.getBoundingClientRect();
  pointer.set(((event.clientX - box.left) / box.width) * 2 - 1, -((event.clientY - box.top) / box.height) * 2 + 1);
  raycaster.setFromCamera(pointer, camera);
  const found = raycaster.intersectObjects(clickables, false).find(({object})=>{
    if (object.userData.site && !city.buildings.get(object.userData.site).visible) return false;
    for (let node=object;node;node=node.parent) if (!node.visible) return false;
    return true;
  });
  return found?.object.userData.pin;
}
canvas.addEventListener("pointermove", (event) => {
  if (event.pointerType !== "mouse") return;
  const entry = hit(event);
  hovered = entry && entry.kind === "object" ? entry : null;
  canvas.style.cursor = entry ? "pointer" : "";
});
canvas.addEventListener("pointerleave", () => { hovered = null; canvas.style.cursor = ""; });
canvas.addEventListener("pointerdown", (event) => { down = { x: event.clientX, y: event.clientY }; });
canvas.addEventListener("pointerup", (event) => {
  if (!down || Math.hypot(event.clientX - down.x, event.clientY - down.y) > 6) return;
  const entry = hit(event);
  if (entry && entry.onClick) { stopTour(); entry.onClick(); }
});
controls.addEventListener("start", () => { flight++; journey=null; });
const STEPS = { w:[0,1], s:[0,-1], a:[-1,0], d:[1,0], arrowup:[0,1], arrowdown:[0,-1], arrowleft:[-1,0], arrowright:[1,0] };
const held = new Set();
addEventListener("keydown", (event) => {
  if ($("#magnifier").open || sheet.open) return;
  if(sky && event.key!=="Escape") return;
  if (event.key === "Escape") {
    if(sky && tourMenu.hidden) return;
    if (!questions.hidden) { closeQuestions(); askGuide.focus(); return; }
    if (!tourMenu.hidden) { toggleMenu(false); tourButton.focus(); } else if (tour) stopTour(); else if (focusFeature) location.hash = "home"; else if (focusStation !== "home" && !event.target.closest("input, textarea, select")) location.hash = "";
    return;
  }
  const name = event.key.toLowerCase();
  if (atPlaza() || inIntro() || journey || !STEPS[name] || event.ctrlKey || event.metaKey || event.altKey || event.target.closest?.("input, textarea, select")) return;
  if (name.startsWith("arrow") && event.target !== document.body) return;
  event.preventDefault();
  held.add(name);
});
addEventListener("keyup", (event) => held.delete(event.key.toLowerCase()));
addEventListener("blur", () => held.clear());
const ahead = new THREE.Vector3(), aside = new THREE.Vector3(), stride = new THREE.Vector3();
function walk(dt) {
  if (held.size) {
    journey=null;
    flight++;
    camera.getWorldDirection(ahead).setY(0).normalize();
    aside.set(-ahead.z, 0, ahead.x);
    stride.set(0, 0, 0);
    for (const name of held) stride.addScaledVector(aside, STEPS[name][0]).addScaledVector(ahead, STEPS[name][1]);
    stride.normalize().multiplyScalar(dt * Math.max(14, camera.position.distanceTo(controls.target) * 0.8));
    camera.position.add(stride); controls.target.add(stride);
  }
  if (journey) return;
  const floor = height(controls.target.x, controls.target.z);
  if (floor > 0 && controls.target.y < floor + 2) { const up = floor + 2 - controls.target.y; controls.target.y += up; camera.position.y += up; }
}

// ------------------------------------------------------------------ size and the frame loop
function resize() {
  const width = innerWidth, height = innerHeight;
  renderer.setSize(width, height, false);
  camera.aspect = width / height;
  camera.fov = width < 600 ? 54 : 42;
  setLens(...lens); // also updates the projection
}
let resizeTimer;
addEventListener("resize", () => { resize(); clearTimeout(resizeTimer); resizeTimer = setTimeout(() => { if (!sky && !inIntro()) flyTo(viewNow(), 0.8); }, 250); });
resize();

// In still mode navigation stays available and each demo shows its outcome.
const motionButton = $("#motion");
function motion(still) {
  STILL = still;
  motionButton.title=still?"Turn motion on":"Turn motion off";
  motionButton.setAttribute("aria-label",motionButton.title);
  motionButton.querySelector("path").setAttribute("d",still?"M6 5v14l12-7Z":"M8 5v14m8-14v14");
  if (still) {
    workflowPaused=false;
    for (const t of tweens) { t.update(1); t.resolve(); }
    tweens.clear();
  }
}
motion(STILL);
motionButton.addEventListener("click",()=>{
  motion(!STILL);
  if(!STILL && current && !tour && !sky) route_();
});
reducedMotion.addEventListener("change",e=>motion(e.matches));

const clock = new THREE.Clock();
let time = 0;
function frame() {
  const dt = Math.min(clock.getDelta(), 0.12);
  if (!STILL) time += dt;
  for (const t of tweens) {
    if ((!questions.hidden || workflowPaused) && t.tag==="demo") continue;
    t.t = t.tag==="cloud-flight" ? (performance.now()-t.started)/1000 : t.t+dt;
    const k = Math.min(1, t.t / t.secs);
    t.update(t.curve(k));
    if (k >= 1) { tweens.delete(t); t.resolve(); }
  }
  if(sky){
    sky.update(time,descent);
    if(!arrival.hidden){
      controls.enabled=false;
      tickDrones(dt,time,STILL);
      renderer.clear();
      sky.render(renderer);
      requestAnimationFrame(frame);
      return;
    }
  }
  if(questions.hidden && !workflowPaused) story.shown += dt / demoDurationFactor();
  walk(dt);
  controls.maxPolarAngle = Math.PI*.57;
  glide(dt);
  controls.enabled = !journey && !inIntro() && !atPlaza();
  controls.dampingFactor=1-Math.exp(-dt*5.6);
  controls.update();
  camera.position.y = Math.max(camera.position.y, height(camera.position.x, camera.position.z) + 1.4);
  land_.update(controls.target, camera.position, time, !current || !!journey);
  frameLandmarks();
  patrol(time);
  city.tick(STILL ? 0 : dt, hoverView);
  camera.updateMatrixWorld();
  placeBillboard(dt);
  guide.group.visible=!sky && !atPlaza();
  if(guide.group.visible) placeGuide(dt);
  tickDrones(dt, time, STILL);
  tracePatrols(dt);
  placeScreen();
  renderer.render(scene, camera);
  if(sky) sky.render(renderer);
  placePins();
  if (guide.group.visible && !inIntro() && !journey) placeBubble(dt);
  else askGuide.hidden = storyLine.hidden = true;
  placeMap();
  requestAnimationFrame(frame);
}

// A fresh visit to a shared feature URL goes straight to the demo.
const reload=performance.getEntriesByType("navigation")[0]?.type==="reload";
if(location.hash && location.hash!=="#home" && !reload){
  route_();
  flyTo(viewNow(),0);
}else{
  if(location.hash) history.replaceState(null,"",location.pathname+location.search);
  sky=cloudScene();
  arrival.hidden=false;
  document.body.classList.add("in-clouds");
}
document.body.classList.remove("booting", "flat"); // a slow start may already have shown the plain page
frame();
// For the browser checks in development
window.__world = { scene, renderer, plinths, stations, go, openFeature, playTry, playStory, playChoice, startTour, step, clickFeature, clickStation, pins, camera, controls, get station() { return focusStation; }, get feature() { return focusFeature; }, get tour() { return tour; }, get guide() { return guide; }, get running() { return story.running; } };
}
