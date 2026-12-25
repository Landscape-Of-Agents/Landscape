// Evidence events for Crane's behavioral checks. Nothing is written unless CRANE_TRACE_FILE is set
// (Crane sets it when its registered test adapter runs the suite in an isolated copy).
const fs = require("fs");
const clock = require("./clock");

let run = "default";
let tenant = "tenant-a";
let seq = 0;

function begin(name, tenantId) {
  run = name;
  tenant = tenantId || "tenant-a";
  seq = 0;
}

function emit(kind, name, subject, result, values) {
  const file = process.env.CRANE_TRACE_FILE;
  if (!file) return;
  seq += 1;
  const event = { event_id: `${run}:${seq}`, tenant, run, seq, at: clock.now(), kind, name, subject };
  if (result !== undefined) event.result = result;
  if (values !== undefined) event.values = values;
  fs.appendFileSync(file, JSON.stringify(event) + "\n");
}

function end() {
  emit("run_end", "run_end", {});
}

module.exports = { begin, emit, end };
