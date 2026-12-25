// An injectable clock, so tests control time exactly (before, at, and after the SLA boundary).
let current = 0;

function now() {
  return current;
}

function set(milliseconds) {
  current = milliseconds;
}

function advance(milliseconds) {
  current += milliseconds;
}

module.exports = { now, set, advance };
