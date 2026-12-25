// The protected write: unlock a ticket's next escalation level. Applying the same level again
// changes nothing, so a repeated request cannot unlock it twice.
const store = require("./store");
const trace = require("./trace");

function unlockLevel(ticketId, level) {
  const ticket = store.getTicket(ticketId);
  if (!ticket) return { ok: false, reason: "missing" };
  if (ticket.level >= level) return { ok: true, unchanged: true, level: ticket.level };
  ticket.level = level;
  trace.emit("unlock", "unlockLevel", { "ticket.id": ticketId, requested_level: level });
  return { ok: true, level };
}

module.exports = { unlockLevel };
