// The old escalation entry point. It goes through the guarded handler, so every eligibility
// check still runs, but the contract asks new code not to reach the write from src/legacy
// (an advisory rule: reported, never blocking).
const { requestEscalation } = require("../tickets/handlers");

function legacyEscalate(request) {
  return requestEscalation(request.user, request.ticket, request.level);
}

module.exports = { legacyEscalate };
