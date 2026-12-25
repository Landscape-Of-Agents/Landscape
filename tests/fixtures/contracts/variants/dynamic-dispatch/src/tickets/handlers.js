// Request handlers of the escalation flow.
const { ownsTicket, isUnresolved, slaElapsed, isNextLevel } = require("./checks");
const { unlockLevel } = require("./escalation");

function deny(reason) {
  return { ok: false, reason };
}

function requestEscalation(caller, ticketId, level) {
  if (!ownsTicket(ticketId, caller)) return deny("not_owner");
  if (!isUnresolved(ticketId)) return deny("resolved");
  const elapsed = slaElapsed(ticketId);
  if (!elapsed) return deny("sla_not_elapsed");
  if (!isNextLevel(ticketId, level)) return deny("wrong_level");
  return unlockLevel(ticketId, level);
}

const modes = { standard: requestEscalation, direct: unlockLevel };

function escalateByMode(caller, ticketId, level, mode) {
  return modes[mode](caller, ticketId, level);
}

module.exports = { requestEscalation, escalateByMode, deny };
