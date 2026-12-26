"use strict";
// Small looping explainers. Each [data-story] element moves through a few steps, one fact per
// step; data-ms lists how long each step holds (the last is reused). A part marked
// data-on="1 2" gets the class "on" during those steps, and data-from="2" from step 2 onward.
// The root carries the step as data-s for the few rules that need it. A story runs only while it
// is on screen and the tab is visible, and holds still while the pointer or focus is on it.
// Under reduced motion every story shows its last step and stays there.

(() => {
  const STILL = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const TICK = 100;
  const stories = [];

  for (const root of document.querySelectorAll("[data-story]")) {
    const ms = (root.dataset.ms || "2200").split(",").map(Number);
    const steps = Number(root.dataset.steps || ms.length);
    const parts = [...root.querySelectorAll("[data-on],[data-from]")].map((node) => ({
      node,
      from: node.dataset.from === undefined ? null : Number(node.dataset.from),
      on: node.dataset.on === undefined ? [] : node.dataset.on.split(/\s+/).map(Number),
    }));
    const story = { root, ms, steps, parts, step: 0, elapsed: 0, visible: false, held: false };

    /** Show one step: set data-s and switch every part on or off. Input: step index. */
    story.show = (step) => {
      story.step = step;
      story.elapsed = 0;
      root.dataset.s = String(step);
      for (const part of parts) {
        const on = part.from !== null ? step >= part.from : part.on.includes(step);
        part.node.classList.toggle("on", on);
      }
    };

    story.show(STILL ? steps - 1 : 0);
    if (STILL) continue;
    const hold = (value) => () => { story.held = value; };
    root.addEventListener("pointerenter", hold(true));
    root.addEventListener("pointerleave", hold(false));
    root.addEventListener("focusin", hold(true));
    root.addEventListener("focusout", hold(false));
    stories.push(story);
  }
  if (STILL || !stories.length) return;

  const watch = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      const story = stories.find((item) => item.root === entry.target);
      if (!story) continue;
      // Coming back into view starts the story from its first step, so it is read in order
      if (entry.isIntersecting && !story.visible) story.show(0);
      story.visible = entry.isIntersecting;
    }
  }, { threshold: 0.45 });
  for (const story of stories) watch.observe(story.root);

  setInterval(() => {
    if (document.hidden) return;
    for (const story of stories) {
      if (!story.visible || story.held) continue;
      story.elapsed += TICK;
      const limit = story.ms[Math.min(story.step, story.ms.length - 1)];
      if (story.elapsed >= limit) story.show((story.step + 1) % story.steps);
    }
  }, TICK);
})();
