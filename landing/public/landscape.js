"use strict";

// An orthographic height field. The terrain and the HTML pins share one camera.
// Only the transparent layer of routes is redrawn while the camera is at rest.
(() => {
  const root = document.querySelector("#landscape");
  const ground = root.querySelector("#terrain").getContext("2d");
  const canvas = root.querySelector("#routes");
  const ink = canvas.getContext("2d");
  if (!ground || !ink) return;

  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const compact = matchMedia("(max-width: 800px)");
  const reset = root.querySelector("#reset");
  const motion = root.querySelector("#motion");
  const panel = root.querySelector("#detail");
  const pins = [...root.querySelectorAll("[data-node]")];
  const white = "232,232,236";
  const nodes = {
    agent: { x: -218, z: 246, h: 98, color: white,
      title: "Claude Code · task", text: "Fix partial refunds. The agent gets guidance about the audited fee when it opens the payments code." },
    crane: { x: -12, z: -48, h: 190, color: white,
      title: "Crane · signed policy", text: "Before the edit runs, Crane checks two rules. Keep the fee rate intact and update the refund logic." },
    blocked: { x: 100, z: 326, h: 70, color: "250,113,113",
      title: "Blocked · fee()", text: "The preserve rule stops a fee increase from 3% to 5%. The agent receives the reason for the denial." },
    allowed: { x: 246, z: 3, h: 115, color: "112,229,158",
      title: "Allowed · refund()", text: "The edit subtracts earlier refunds from the total. Crane verifies the change and checks the fee stayed at 3%." },
  };
  const clamp = (v, min = 0, max = 1) => Math.min(max, Math.max(min, v));
  const ease = t => t * t * (3 - 2 * t);
  const tau = Math.PI * 2;
  const rgba = (color, opacity) => "rgba(" + color + "," + opacity + ")";

  // Generate a stable mountain range, with one summit for each decision point.
  let seed = 721;
  function random() {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 4294967296;
  }
  const noiseTable = Float32Array.from({ length: 256 * 256 }, () => random() * 2 - 1);
  function noise(x, z) {
    const i = Math.floor(x), j = Math.floor(z);
    const u = ease(x - i), v = ease(z - j);
    const a = i & 255, b = (i + 1) & 255, c = (j & 255) * 256, d = ((j + 1) & 255) * 256;
    return (noiseTable[a+c] * (1-u) + noiseTable[b+c] * u) * (1-v)
         + (noiseTable[a+d] * (1-u) + noiseTable[b+d] * u) * v;
  }
  const summits = Object.values(nodes);
  function elevation(x, z) {
    let ridge = 0, nearest = Infinity;
    for (const peak of summits) {
      const dx = x - peak.x, dz = z - peak.z;
      const dist = Math.sqrt(dx * dx + dz * dz * .68);
      nearest = Math.min(nearest, dist);
      ridge = Math.max(ridge, peak.h * Math.exp(-dist / (115 + peak.h * .22)));
    }
    const warp = noise(x / 135, z / 135) * 44;
    let u = (x + warp) / 170, v = (z - warp) / 175;
    let scale = 1, layers = 0;
    for (let k = 0; k < 6; k++) {
      layers += scale * (.34 - Math.abs(noise(u, v)));
      scale *= .41;
      const next = u * 1.7 + v * 1.05;
      v = u * 1.05 - v * 1.7 + 42;
      u = next + 17;
    }
    const relief = 62 * layers + 23 * noise(x / 210 - 24, z / 310);
    return ridge + relief * clamp(nearest / 56);
  }

  const step = 3, columns = 701, rows = 541;
  const heights = new Float32Array(rows * columns);
  const light = new Float32Array(heights.length);
  const x0 = -1200, z0 = 960;
  function buildTerrain() {
    for (let j = 0, k = 0; j < rows; j++) {
      const z = z0 - j * step;
      for (let i = 0; i < columns; i++, k++) {
        const h = elevation(x0 + i * step, z);
        heights[k] = h;
        // Side light picks out the folds, while a little scatter breaks up the grid.
        const slope = i ? (h - heights[k-1]) / step : 0;
        const face = j ? (h - heights[k-columns]) / step : 0;
        const shade = clamp(.45 + slope * .46 + face * .21, .12, 1);
        light[k] = (.46 + .002 * Math.max(0, h)) * shade * (.48 + random() ** 2 * 1.28);
      }
    }
  }
  const stars = Array.from({ length: 630 }, () => [random(), random(), random()]);

  let width, height, ratio, sx, sy, center, cx, cy;
  let surface, data, horizon, fade;
  let yaw = 0, pitch = .37, targetYaw = 0, targetPitch = pitch;
  let cos, sin;
  function project(point) {
    point.left = cx + sx * (point.x * cos - point.z * sin);
    point.top = cy + sy * ((point.x * sin + point.z * cos) * pitch - point.h);
  }

  function resize() {
    const w = root.clientWidth, h = root.clientHeight;
    if (!w || !h) return;
    // Supersample fine stippling on low-DPI displays. Cap the backing store
    // on very large monitors, and reuse it across camera updates.
    const scale = Math.min(clamp(window.devicePixelRatio || 1, 1.5, 2), Math.sqrt(3200000 / (w * h)));
    if (w === width && h === height && scale === ratio) return;
    width = w;
    height = h;
    ratio = scale;
    for (const ctx of [ground, ink]) {
      ctx.canvas.width = Math.round(width * ratio);
      ctx.canvas.height = Math.round(height * ratio);
      ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    }
    const small = compact.matches;
    surface = ground.createImageData(ground.canvas.width, ground.canvas.height);
    data = new Uint32Array(surface.data.buffer);
    horizon = new Int32Array(surface.width);
    fade = new Float32Array(surface.width);
    for (let x = 0; x < surface.width; x++) {
      fade[x] = small ? .74 : ease(clamp((x / surface.width - .405) / .17));
    }
    sx = small ? width / 716 : Math.min(width / 1440, 1.13);
    sy = small ? height / 740 : height / 660;
    // Leave clearance for the agent label beside the headline on small laptops.
    center = small ? width * .48 : width * .5 + 328 * sx + clamp((980 - width) * .14, 0, 23);
    cy = height * (small ? .547 : .597);
    repaint = true;
    requestDraw();
  }

  // Sweep each row front to back. The highest painted pixel at a given x hides
  // samples on the far side of a ridge. Bright dots and thin contour lines share
  // the same depth test. Keeping this buffer separate avoids GPU dependencies.
  function drawGround() {
    const w = ground.canvas.width, h = ground.canvas.height;
    data.fill(0);
    horizon.fill(h);
    const small = compact.matches;
    const px = sx * ratio, py = sy * ratio;
    const dx = cos * px * step, dy = sin * pitch * py * step;
    const dotSize = Math.max(1, Math.round(ratio * (small ? .62 : .86)));

    for (let j = 0; j < rows; j++) {
      const z = z0 - j * step;
      const startX = cx * ratio + (x0 * cos - z * sin) * px;
      const startY = cy * ratio + (x0 * sin + z * cos) * pitch * py;
      const first = Math.max(0, Math.floor(((small ? 0 : w * .34) - startX) / dx));
      const last = Math.min(columns - 1, Math.ceil((w - startX) / dx));
      let k = j * columns + first;
      let prev = startY + first * dy - heights[k] * py;
      for (let i = first + 1; i <= last; i++) {
        k++;
        const x = startX + i * dx;
        const y = startY + i * dy - heights[k] * py;
        const depth = (z * cos + (x0 + i * step) * sin);
        if (depth < -390) { prev = y; continue; }
        const distance = clamp((depth + 390) / 280);
        const fog = distance * clamp((935 - depth) / 430);
        const strength = light[k] * fog * ease(clamp((h - y) / (.26 * h)));
        for (let col = Math.max(0, Math.ceil(x - dx)); col < x && col < w; col++) {
          const row = Math.floor(y + (prev - y) * (x - col) / dx);
          if (row < 0 || row >= horizon[col]) continue;
          const a = strength * fade[col];
          const index = row * w + col;
          const shade = Math.min(255, 7 + a * 24) | 0;
          const alpha = (255 * distance) << 24;
          const fill = alpha | shade * 0x010101;
          for (let p = index + w; p < horizon[col] * w; p += w) data[p] = fill;
          const dot = x - col <= dotSize;
          const value = Math.min(255, 7 + a * (dot ? 344 : 124)) | 0;
          const color = alpha | value * 0x010101;
          data[index] = color;
          if (dot && dotSize > 1 && row + 1 < horizon[col]) data[index + w] = color;
          horizon[col] = row;
        }
        prev = y;
      }
    }
    ground.putImageData(surface, 0, 0);
    // Dissolve the terrain into the page at the edge of the text and controls.
    ground.globalCompositeOperation = "destination-in";
    const fog = ground.createLinearGradient(0, 0, 0, height);
    fog.addColorStop(.75, "#fff");
    fog.addColorStop(1, "#fff0");
    ground.fillStyle = fog;
    ground.fillRect(0, 0, width, height);
    if (!small) {
      const edge = ground.createLinearGradient(width*.36, 0, width*.51, 0);
      edge.addColorStop(0, "#fff0");
      edge.addColorStop(1, "#fff");
      ground.fillStyle = edge;
      ground.fillRect(0, 0, width, height);
    }
    ground.globalCompositeOperation = "source-over";
    for (const [u,v,r] of stars) {
      const x = u * width, y = v * height;
      if (y * ratio >= horizon[Math.floor(x * ratio)] && r < .84) continue;
      const opacity = (.12 + .6 * r ** 3) * (small ? .6 : clamp((u - .3) * 2.6));
      ground.fillStyle = rgba(white, opacity);
      ground.fillRect(x, y, .5 + r, .5 + r);
    }
  }

  function glow(x, y, radius, color, strength) {
    const g = ink.createRadialGradient(x, y, 0, x, y, radius);
    g.addColorStop(0, rgba(color, strength));
    g.addColorStop(.28, rgba(color, strength * .36));
    g.addColorStop(1, rgba(color, 0));
    ink.fillStyle = g;
    ink.fillRect(x - radius, y - radius, radius * 2, radius * 2);
  }
  function circle(x, y, radius, color) {
    ink.fillStyle = color;
    ink.beginPath();
    ink.arc(x, y, radius, 0, tau);
    ink.fill();
  }

  function beacon(node, t) {
    const {left:x, top:y, color} = node;
    const size = compact.matches ? .74 : 1;
    glow(x, y, 50 * size, color, .34);
    for (const r of [11, 20, 24 + t * 19]) {
      ink.beginPath();
      ink.ellipse(x, y, r * size, r * size * pitch, 0, 0, tau);
      ink.strokeStyle = rgba(color, r > 20 ? .48 * (1 - t) : .8);
      ink.lineWidth = r === 11 ? 1.5 : .8;
      ink.stroke();
    }
    glow(x, y, 12 * size, color, 1);
    circle(x,y,4 * size,rgba(color,1));
    circle(x,y,2.5 * size,"white");
  }

  function route(from, to, bendX, bendY, color, t) {
    const x = (from.left + to.left) / 2 + bendX * sx;
    const y = (from.top + to.top) / 2 + bendY * sy;
    ink.beginPath();
    ink.moveTo(from.left, from.top);
    ink.quadraticCurveTo(x, y, to.left, to.top);
    ink.lineWidth = compact.matches ? 1.15 : 1.45;
    ink.strokeStyle = rgba(color, .9);
    ink.shadowColor = rgba(color, .85);
    ink.shadowBlur = 7;
    ink.stroke();
    ink.shadowBlur = 0;
    for (let i = 16; i >= 0; i--) {
      const p = t - i * .006;
      if (p < 0) continue;
      const q = 1 - p;
      const u = q*q*from.left + 2*p*q*x + p*p*to.left;
      const v = q*q*from.top + 2*p*q*y + p*p*to.top;
      if (!i) glow(u, v, 11, color, .85);
      circle(u, v, i ? 1.5 : 2.4, i ? rgba(color, 1-i/16) : "white");
    }
  }

  let clock = 1.05, lastTime = 0, frame, repaint = false;
  let visible = true, paused = reduced.matches;
  function draw(time) {
    frame = null;
    if (document.hidden || !visible) return;
    const dt = Math.min(.075, (time - lastTime) / 1000);
    lastTime = time;
    if (!paused) clock += dt;
    if (repaint) {
      const smoothing = reduced.matches ? 1 : 1 - Math.exp(-dt * 19);
      yaw += (targetYaw - yaw) * smoothing;
      pitch += (targetPitch - pitch) * smoothing;
      repaint = Math.abs(yaw - targetYaw) + Math.abs(pitch - targetPitch) > .001;
      if (!repaint) { yaw = targetYaw; pitch = targetPitch; }
      cos = Math.cos(yaw);
      sin = Math.sin(yaw);
      // Orbit between the front and rear peaks to keep both outer labels in reach.
      cx = center + (compact.matches ? 140 : 90) * sin * sx;
      drawGround();
      for (const pin of pins) {
        const node = nodes[pin.dataset.node];
        project(node);
        pin.style.left = node.left + "px";
        pin.style.top = node.top + "px";
      }
    }

    ink.clearRect(0, 0, width, height);
    const {agent, crane, allowed, blocked} = nodes;
    route(agent, crane, -102, -160, white, clock / 3.7 % 1);
    route(crane, allowed, 26, -166, allowed.color, (clock / 3.7 + .31) % 1);
    route(crane, blocked, -98, 75, blocked.color, (clock / 3.7 + .59) % 1);
    for (const node of summits) beacon(node, (clock / 2.4 + node.x / 700 + 1) % 1);
    if (repaint || !paused) requestDraw();
  }
  function requestDraw() {
    if (!frame && visible && !document.hidden) frame = requestAnimationFrame(draw);
  }

  let selected = null;
  function inspect(pin) {
    if (selected) selected.setAttribute("aria-expanded", "false");
    panel.hidden = !pin;
    selected = pin;
    if (!pin) return;
    const node = nodes[pin.dataset.node];
    panel.classList.toggle("above", pin.dataset.node !== "crane");
    panel.querySelector("strong").textContent = node.title;
    panel.querySelector("p").textContent = node.text;
    pin.setAttribute("aria-expanded", "true");
  }
  for (const pin of pins) pin.addEventListener("click", () => inspect(pin === selected ? null : pin));
  function closeDetails() {
    if (selected && panel.contains(document.activeElement)) selected.focus({preventScroll:true});
    inspect(null);
  }
  panel.querySelector("button").addEventListener("click", closeDetails);
  document.addEventListener("keydown", event => { if (event.key === "Escape") closeDetails(); });
  document.addEventListener("pointerdown", event => {
    if (selected && !panel.contains(event.target) && !selected.contains(event.target)) inspect(null);
  });

  function rotate(y, p) {
    targetYaw = clamp(y, -.3, .3);
    targetPitch = clamp(p, .26, .45);
    repaint = true;
    requestDraw();
  }
  let drag;
  canvas.addEventListener("pointerdown", e => {
    if (!e.isPrimary || e.button !== 0) return;
    canvas.setPointerCapture(e.pointerId);
    drag = { x: e.clientX, y: e.clientY, yaw, pitch };
  });
  canvas.addEventListener("pointermove", e => {
    if (!drag || !canvas.hasPointerCapture(e.pointerId)) return;
    rotate(drag.yaw - (e.clientX - drag.x) / (width * .52), drag.pitch + (e.clientY - drag.y) / height * .53);
  });
  canvas.addEventListener("lostpointercapture", () => { drag = null; });
  canvas.addEventListener("keydown", event => {
    const keys = {ArrowLeft:[.06,0], ArrowRight:[-.06,0], ArrowUp:[0,-.03], ArrowDown:[0,.03]};
    const direction = keys[event.key];
    if (!direction) return;
    event.preventDefault();
    rotate(targetYaw + direction[0], targetPitch + direction[1]);
  });
  reset.addEventListener("click", () => { inspect(null); rotate(0, .37); });
  function setPaused(value) {
    paused = value;
    motion.classList.toggle("paused", paused);
    motion.title = paused ? "Play flow" : "Pause flow";
    motion.setAttribute("aria-label", motion.title);
    requestDraw();
  }
  motion.addEventListener("click", () => setPaused(!paused));
  reduced.addEventListener("change", () => setPaused(reduced.matches));
  document.addEventListener("visibilitychange", requestDraw);
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    requestDraw();
  }).observe(root);
  compact.addEventListener("change", () => rotate(0, .37));
  new ResizeObserver(resize).observe(root);
  buildTerrain();
  root.hidden = false;
  resize();
  setPaused(paused);
})();
