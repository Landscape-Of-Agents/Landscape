"use strict";
// Landscape of Agents: the "New in 0.6" section. Five scenes (anchors, change impact, flow
// contracts, session protection, agent network), each told through ticket MER-184. Every scene is
// a list of steps rendered declaratively: show(k) draws the state after step k, so a click can jump
// to any step and reduced motion shows the end state. Each scene has its own clock, which stands
// still while the scene is off screen, the tab is hidden, or the viewer pressed Pause.

(() => {
  const STILL = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const scenes = [];

  /** Create an element with a class and inner HTML. */
  const html = (tag, className, inner) => { const node = document.createElement(tag); if (className) node.className = className; node.innerHTML = inner; return node; };
  /** Toggle each class in the map on an element. */
  const set = (node, classes) => { for (const [name, on] of Object.entries(classes)) node.classList.toggle(name, !!on); };

  /**
   * Run one scene.
   * Input: the row element, each step's duration in ms, and show(k, ctx), which draws the state
   * after step k (-1 is the empty stage). ctx.at(ms, fn) runs fn ms into the step when animating
   * and at once otherwise; ctx.tween(ms, fn) calls fn with progress 0..1; ctx.animate says which.
   * Output: none; the scene registers itself with the shared frame loop.
   */
  function scene(root, durations, show) {
    if (!root) return;
    const buttons = [...root.querySelectorAll(".fx-steps button")];
    const stage = root.querySelector(".fx-stage");
    const toggle = root.querySelector(".fx-play");
    let visible = false, paused = false, started = false, clock = 0, prev = 0, generation = 0, timers = [], tweens = [];
    const ctx = {
      animate: false,
      at(ms, fn) { if (ctx.animate) timers.push({ due: clock + ms, fn, generation }); else fn(); },
      tween(ms, fn) { if (!ctx.animate) { fn(1); return; } tweens.push({ start: clock, ms, fn, generation }); fn(0); },
    };

    /** Mark steps before k done, k current, and the rest upcoming. */
    const mark = (k) => buttons.forEach((button, index) => {
      button.parentElement.className = index < k ? "done" : index === k ? "on" : "";
      button.style.setProperty("--p", index < k ? 1 : 0);
      if (index === k) button.setAttribute("aria-current", "step"); else button.removeAttribute("aria-current");
    });

    /** Draw step k, then schedule the next one while playing. */
    function go(k, animate) {
      generation++;
      timers = [];
      tweens = [];
      ctx.animate = animate && !STILL && !paused;
      mark(k);
      if (ctx.animate) { stage.classList.remove("sweep"); void stage.offsetWidth; stage.classList.add("sweep"); }
      show(k, ctx);
      if (k < 0 || !ctx.animate) return;
      const ms = durations[k], button = buttons[k];
      ctx.tween(ms, (t) => button.style.setProperty("--p", t));
      ctx.at(ms, () => {
        if (k + 1 < durations.length) { go(k + 1, true); return; }
        ctx.at(2800, () => { go(-1, true); ctx.at(900, () => go(0, true)); });
      });
    }

    buttons.forEach((button, index) => button.addEventListener("click", () => go(index, true)));
    if (STILL) toggle.hidden = true;
    toggle.addEventListener("click", () => {
      paused = !paused;
      toggle.setAttribute("aria-pressed", String(paused));
      toggle.textContent = paused ? "Play" : "Pause";
      root.classList.toggle("paused", paused);
      // Resuming continues from the start of the current step
      if (!paused) { const current = buttons.findIndex((b) => b.parentElement.classList.contains("on")); go(current < 0 ? 0 : current, true); }
    });

    new IntersectionObserver((entries) => {
      visible = entries.some((entry) => entry.isIntersecting);
      if (visible && !started) { started = true; go(STILL ? durations.length - 1 : 0, true); }
    }, { threshold: 0.3 }).observe(stage);
    show(-1, ctx);

    scenes.push((now) => {
      const elapsed = prev ? now - prev : 0;
      prev = now;
      if (!visible || paused || document.hidden || !started) return;
      clock += Math.min(elapsed, 100);
      const current = generation;
      for (const tween of tweens.slice()) {
        if (tween.generation !== current) continue;
        const t = Math.min(1, (clock - tween.start) / tween.ms);
        tween.fn(t);
        if (t >= 1) tweens.splice(tweens.indexOf(tween), 1);
      }
      const due = timers.filter((timer) => timer.due <= clock);
      timers = timers.filter((timer) => timer.due > clock);
      for (const timer of due) if (timer.generation === generation) timer.fn();
    });
  }

  /** Move a dot along an SVG path over ms (backwards when reverse), then hide it. */
  function travel(ctx, dot, path, ms, options = {}) {
    dot.setAttribute("class", "fx-dot" + (options.tone ? " " + options.tone : ""));
    const park = () => { dot.setAttribute("cx", -20); dot.setAttribute("cy", -20); };
    if (!ctx.animate) { park(); return; }
    const length = path.getTotalLength();
    ctx.tween(ms, (t) => {
      const eased = t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2;
      const point = path.getPointAtLength((options.reverse ? 1 - eased : eased) * length);
      dot.setAttribute("cx", point.x);
      dot.setAttribute("cy", point.y);
      if (t >= 1) park();
    });
  }

  /**
   * Fill a decision log for step k: every earlier step's lines at once, the current step's lines
   * at their moments. Keeps the last five lines and fades the older ones.
   */
  function feed(list, steps, k, ctx) {
    list.replaceChildren();
    const add = (entry, fresh) => {
      for (const old of list.children) old.classList.add("old");
      const item = html("li", entry.kind || "", "<i>" + (entry.mark || "·") + "</i><span>" + entry.text + "</span>");
      if (!fresh) item.style.animation = "none";
      list.append(item);
      while (list.children.length > 5) list.firstElementChild.remove();
    };
    for (const entry of steps.slice(0, Math.max(0, k)).flat()) add(entry, false);
    if (k >= 0) for (const entry of steps[k]) ctx.at(entry.at || 0, () => add(entry, ctx.animate));
  }

  // ------------------------------------------------------------------ semantic anchors
  {
    const root = document.getElementById("fx-anchor");
    if (root) {
      const q = (name) => root.querySelector('[data-a="' + name + '"]');
      const bind = q("bind"), review = q("review"), reads = q("reads"), line = q("line"), note = q("note"), ctxLine = q("ctx"), cmd = q("cmd");
      const method = root.querySelector(".an-method"), card = root.querySelector(".an-card"), agent = root.querySelector(".an-agent");
      const field = root.querySelector(".an-field"), context = root.querySelector(".an-ctx");
      const inserts = [...root.querySelectorAll(".an-ins")], numbers = [...root.querySelectorAll(".an-code i[data-n]")];
      const flash = (node) => { node.classList.add("flash"); setTimeout(() => node.classList.remove("flash"), 1200); };

      scene(root, [3600, 3600, 3800, 4200], (k, c) => {
        // The state before any anchor exists
        set(method, { on: k >= 0 && k < 3, stale: k >= 3 });
        set(card, { on: k >= 0, stale: k >= 3, send: false });
        set(agent, { on: k === 1 });
        set(field, { changed: k >= 3 });
        set(context, { on: k >= 1 });
        inserts.forEach((node) => set(node, { on: k >= 2 }));
        numbers.forEach((node) => (node.textContent = Number(node.dataset.n) + (k >= 2 ? 2 : 0)));
        line.textContent = k >= 2 ? "5" : "3";
        reads.textContent = k >= 3 ? "updatedAt" : "createdAt";
        bind.textContent = k < 0 ? "unbound" : k >= 2 ? "RELOCATED" : "RESOLVED";
        bind.className = "sh-tag" + (k >= 2 ? " warn" : k >= 0 ? " ok" : "");
        review.textContent = k < 0 ? "no anchor" : k >= 3 ? "STALE" : "CURRENT";
        review.className = "sh-tag" + (k >= 3 ? " warn" : k >= 0 ? " ok" : "");
        note.textContent = "";
        note.className = "an-note";
        ctxLine.textContent = k >= 1 ? "a-1 v1 · “Use createdAt for the SLA clock…” · 212 of 300 tokens · once per session" : "nothing injected yet";
        cmd.textContent = "$ crane anchor add --at EscalationService.ts:3 --meaning “Use createdAt…”";

        if (k === 0) c.at(1700, () => (cmd.textContent = "$ crane anchor review a-1 approve · signed ✓"));
        if (k === 1) {
          cmd.textContent = "claude · Read EscalationService.ts";
          c.at(900, () => { card.classList.add("send"); cmd.textContent = "hook · the card reaches the agent before the read runs"; });
        }
        if (k >= 2) {
          cmd.textContent = "$ prettier --write src/ · two lines added above the method";
          note.textContent = "moved 3 → 5 · same entity · review still CURRENT (carry rule: line_shift)";
          note.className = "an-note ok";
          if (k === 2 && c.animate) flash(line);
        }
        if (k >= 3) {
          cmd.textContent = "edit · ticket.createdAt → ticket.updatedAt · the card now says STALE to every agent";
          note.textContent = "STALE · what it reads changed · Merchant Support must review again";
          note.className = "an-note warn";
          if (c.animate) flash(reads);
        }
      });
    }
  }

  // ------------------------------------------------------------------ change impact
  {
    const root = document.getElementById("fx-impact");
    if (root) {
      const node = (name) => root.querySelector('[data-n="' + name + '"]');
      const edge = (name) => root.querySelector('[data-e="' + name + '"]');
      const label = (name) => root.querySelector('[data-l="' + name + '"]');
      const lines = [...root.querySelectorAll(".im-lines li")], dots = [...root.querySelectorAll(".fx-dot")], cov = root.querySelector('[data-i="cov"]');
      // Which step first reaches each node
      const REACH = { core: 0, ctrl: 1, worker: 1, field: 2, touch: 3 };

      scene(root, [3000, 3200, 3000, 3400, 3600], (k, c) => {
        for (const [name, step] of Object.entries(REACH)) {
          const reached = k >= step;
          set(node(name), { dim: k >= 0 && !reached, on: reached && name !== "touch" && (step === k || name === "core"), seen: reached && step < k && name !== "core" && name !== "touch", warn: name === "touch" && reached, pulse: name === "core" && k === 0 });
        }
        set(edge("up1"), { on: k >= 1 });
        set(edge("up2"), { on: k >= 1 });
        set(edge("down"), { on: k >= 2 });
        set(edge("risk"), { warn: k >= 3 });
        set(label("down"), { on: k >= 2 });
        set(label("risk"), { on: k >= 3 });
        lines.forEach((item, index) => set(item, { on: index <= k, now: index === k }));
        cov.textContent = k < 0 ? "reading the diff…" : k >= 4 ? "coverage complete · 2 hops" : "1 file changed · walking";
        cov.className = "sh-tag ml-auto" + (k >= 4 ? " ok" : k >= 0 ? " live" : "");
        dots.forEach((dot) => travel({ animate: false }, dot, null, 0));

        if (k === 1) { travel(c, dots[0], edge("up1"), 1300, { reverse: true }); travel(c, dots[1], edge("up2"), 1300, { reverse: true }); }
        if (k === 2) travel(c, dots[0], edge("down"), 1200);
        if (k === 3) travel(c, dots[0], edge("risk"), 1100, { tone: "bad" });
      });
    }
  }

  // ------------------------------------------------------------------ flow contracts
  {
    const root = document.getElementById("fx-contract");
    if (root) {
      const node = (name) => root.querySelector('[data-n="' + name + '"]');
      const edge = (name) => root.querySelector('[data-e="' + name + '"]');
      const track = (name) => root.querySelector('[data-t="' + name + '"]');
      const rule = root.querySelector(".ct-rule"), tag = root.querySelector('[data-c="tag"]'), foot = root.querySelector('[data-c="foot"]');
      const witness = root.querySelector(".ct-witness"), dot = root.querySelector(".fx-dot"), branch = root.querySelector('[data-l="branch"]');
      [...witness.children].forEach((item, index) => item.style.setProperty("--i", index));
      const say = (text, tone) => { foot.textContent = text; foot.parentElement.className = "sh-foot" + (tone ? " " + tone : ""); };

      scene(root, [3200, 3400, 3000, 3800, 4200], (k, c) => {
        set(rule, { on: k >= 0 });
        tag.textContent = k < 0 ? "draft" : k >= 4 ? "VIOLATION · exit 3" : "v1 signed";
        tag.className = "sh-tag ml-auto" + (k >= 4 ? " bad" : k >= 0 ? " ok" : "");
        set(node("gate"), { on: k === 0, ok: k >= 1 });
        set(node("op"), { ok: k >= 1 && k < 3, bad: k >= 3 });
        set(edge("main"), { ok: k >= 1 });
        for (const name of ["r2", "h2"]) set(node(name), { hide: k < 2, on: k === 2 });
        set(edge("fast"), { hide: k < 2, draw: k === 2 && c.animate, bad: k >= 3 });
        set(branch, { on: k >= 2 });
        set(witness, { on: k >= 3 });
        say(k < 0 ? "$ crane flow contract add --file escalation.contract" : "$ crane flow contract approve EscalationEligibility --confirm cv_cb39…");
        travel({ animate: false }, dot, null, 0);

        if (k === 1) {
          set(node("gate"), { ok: !c.animate });
          set(node("op"), { ok: !c.animate });
          say("main · a request travels the Flow");
          travel(c, dot, track("main"), 2400, { tone: "ok" });
          c.at(1750, () => node("gate").classList.add("ok"));
          c.at(2400, () => { node("op").classList.add("ok"); say("every route to unlockLevel passes slaElapsed first · COMPLIANT", "ok"); });
        }
        if (k >= 2) say("branch fast-track · + POST /fast-track → fastTrackEscalation");
        if (k === 3) {
          set(node("op"), { bad: !c.animate, ok: false });
          set(witness, { on: !c.animate });
          say("checking every path from the new route…");
          travel(c, dot, track("fast"), 2200, { tone: "bad" });
          c.at(2200, () => { node("op").classList.add("bad"); witness.classList.add("on"); say("witness: the shortest path that reaches unlockLevel with no slaElapsed", "bad"); });
        }
        if (k >= 4) say("[denied] ESC-02 blocking · merge stopped · fix: call slaElapsed(ticketId) on this route", "bad");
      });
    }
  }

  // ------------------------------------------------------------------ session protection
  {
    const root = document.getElementById("fx-session");
    if (root) {
      const layers = [...root.querySelectorAll(".ss-layers li")];
      const lease = root.querySelector(".ss-lease"), ttl = root.querySelector('[data-s="ttl"]'), fence = root.querySelector(".ss-fence");
      const card = root.querySelector('[data-f="card"]'), svc = root.querySelector('[data-f="svc"]'), worker = root.querySelector(".ss-worker"), log = root.querySelector(".ss-log");
      // The layers each step exercises, and the time left on the lease after it
      const LAYERS = [[0], [1], [1], [2, 3], [4, 5]];
      const TTL = ["30:00", "29:41", "28:57", "27:12", "closed"];
      const LOG = [
        [{ mark: "$", text: "crane session start --agent claude --task MER-184 --scope 'src/tickets/**'" }, { at: 1000, kind: "ok", mark: "✓", text: "<b>admitted</b> · lease signed · generation 1" }],
        [{ mark: "→", text: "claude · Edit src/escalation/EscalationService.ts" }, { at: 1000, kind: "bad", mark: "✕", text: "<b>DENY</b> · OUT_OF_TASK_SCOPE · it never ran" }],
        [{ mark: "→", text: "claude · Edit src/tickets/TicketCard.ts" }, { at: 1000, kind: "ask", mark: "?", text: "<b>REQUIRE_APPROVAL</b> · op_986e… waits for an owner" }, { at: 2500, kind: "ok", mark: "✓", text: "owner approved op_986e… · this exact call, once" }, { at: 3400, kind: "ok", mark: "✓", text: "<b>ALLOW</b> · TicketCard.ts modified" }],
        [{ mark: "$", text: "crane session run ses_7f3 -- sh -c 'sed -i … EscalationService.ts'" }, { at: 1500, kind: "bad", mark: "✕", text: "<b>QUARANTINED</b> q_77e2 · out of scope · never applied" }],
        [{ mark: "$", text: "crane verify --base main --head HEAD --require-evidence" }, { at: 1000, kind: "ok", mark: "✓", text: "protected_selections · task_scope · session_evidence PASS" }, { at: 2000, kind: "ok", mark: "✓", text: "<b>COMPLIANT</b> · policy read from main, evidence chain intact" }],
      ];

      scene(root, [3200, 3200, 4600, 3800, 4000], (k, c) => {
        const done = new Set(LAYERS.slice(0, Math.max(0, k)).flat()), now = new Set(k >= 0 ? LAYERS[k] : []);
        layers.forEach((item, index) => (item.className = now.has(index) ? "on" : done.has(index) ? "done" : ""));
        set(lease, { on: k >= 0 });
        set(fence, { on: k >= 0 });
        ttl.textContent = TTL[Math.max(0, k)];
        set(svc, { bad: false });
        set(card, { ask: false, ok: k >= 3 });
        set(worker, { on: k === 3, bad: false });
        feed(log, LOG, k, c);

        if (k === 1) c.at(1000, () => svc.classList.add("bad"));
        if (k === 2) { c.at(1000, () => card.classList.add("ask")); c.at(3400, () => set(card, { ask: false, ok: true })); }
        if (k === 3) c.at(1500, () => { worker.classList.add("bad"); svc.classList.add("bad"); });
      });
    }
  }

  // ------------------------------------------------------------------ agent network
  {
    const root = document.getElementById("fx-network");
    if (root) {
      const node = (name) => root.querySelector('[data-n="' + name + '"]');
      const edge = (name) => root.querySelector('[data-e="' + name + '"]');
      const label = (name) => root.querySelector('[data-l="' + name + '"]');
      const meter = (name) => root.querySelector('[data-w="' + name + '"]');
      const join = root.querySelector(".nw-join"), dot = root.querySelector(".fx-dot"), log = root.querySelector(".nw-log"), tag = meter("tag");
      const EDGES = ["inspect", "revise", "test", "report"];
      const LOG = [
        [{ mark: "$", text: "crane network approve --confirm net-5d39… · 3 nodes, 4 edges, 1 join" }],
        [{ mark: "→", text: "editor → reviewer · inspection.request · patch-1" }, { at: 1600, kind: "ok", mark: "✓", text: "reviewer accepted m-1 · lease 1" }],
        [{ kind: "ask", mark: "↩", text: "reviewer → editor · <b>changes_requested</b> · show the SLA deadline" }, { at: 2000, mark: "→", text: "editor → reviewer · inspection.request · patch-2" }],
        [{ mark: "→", text: "reviewer → tester · try to hand over directly" }, { at: 1300, kind: "bad", mark: "✕", text: "<b>DENY</b> · no edge reviewer → tester in the signed graph" }],
        [{ kind: "ok", mark: "✓", text: "reviewer → editor · <b>pass</b> on patch-2" }, { at: 1400, kind: "ok", mark: "✓", text: "join opened · the current revision passed review" }, { at: 2200, mark: "→", text: "editor → tester · approved revision patch-2" }, { at: 4000, kind: "ok", mark: "✓", text: "tester → editor · <b>suite passed</b> · npm test" }],
      ];
      /** Set the run's counters and state. */
      const count = (hops, revisions, state) => { meter("hops").textContent = hops; meter("rev").textContent = revisions; meter("state").textContent = state; };

      scene(root, [3000, 3000, 3800, 3200, 6200], (k, c) => {
        for (const name of EDGES) set(edge(name), { hide: k < 0, draw: k === 0 && c.animate, on: false, ok: false });
        for (const name of ["editor", "reviewer", "tester"]) set(node(name), { dim: k < 0, on: false, ok: false });
        set(label("inspect"), { on: k >= 0 });
        set(label("revise"), { on: k >= 0 });
        set(edge("bad"), { bad: k === 3 });
        set(label("bad"), { on: k === 3, bad: k === 3 });
        set(join, { open: false });
        tag.textContent = k < 0 ? "draft" : "net-5d39 signed";
        tag.className = "sh-tag ml-auto" + (k >= 0 ? " ok" : "");
        count(...[[0, 0, "DRAFT"], [0, 0, "READY"], [1, 0, "RUNNING"], [3, 1, "RUNNING"], [3, 1, "RUNNING"], [6, 1, "COMPLETED"]][k + 1]);
        travel({ animate: false }, dot, null, 0);
        feed(log, LOG, k, c);

        if (k === 1) { edge("inspect").classList.add("on"); travel(c, dot, edge("inspect"), 1500); }
        if (k === 2) {
          count(2, 1, "RUNNING");
          edge("revise").classList.add("on");
          travel(c, dot, edge("revise"), 1500, { tone: "bad" });
          c.at(2000, () => { count(3, 1, "RUNNING"); edge("inspect").classList.add("on"); travel(c, dot, edge("inspect"), 1500); });
        }
        if (k === 3) travel(c, dot, edge("bad"), 1200, { tone: "bad" });
        if (k === 4) {
          count(4, 1, "RUNNING");
          tag.textContent = "net-5d39 signed";
          set(edge("revise"), { ok: true });
          travel(c, dot, edge("revise"), 1300, { tone: "ok" });
          c.at(1400, () => { join.classList.add("open"); node("reviewer").classList.add("ok"); });
          c.at(2200, () => { count(5, 1, "RUNNING"); set(edge("test"), { on: true }); travel(c, dot, edge("test"), 1600); });
          c.at(4000, () => { count(6, 1, "RUNNING"); set(edge("report"), { ok: true }); travel(c, dot, edge("report"), 1500, { tone: "ok" }); });
          c.at(5200, () => { count(6, 1, "COMPLETED"); node("tester").classList.add("ok"); tag.textContent = "run-1 COMPLETED"; });
        }
      });
    }
  }

  if (scenes.length) {
    /** Advance every scene's clock once per frame. */
    const frame = (now) => { requestAnimationFrame(frame); for (const tick of scenes) tick(now); };
    requestAnimationFrame(frame);
  }
})();
