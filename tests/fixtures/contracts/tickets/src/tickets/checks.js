// The eligibility checks. Each one records its result as evidence for the same ticket (and level).
const clock = require("./clock");
const policy = require("./policy");
const store = require("./store");
const trace = require("./trace");

function ownsTicket(ticketId, caller) {
  const ticket = store.getTicket(ticketId);
  const result = Boolean(ticket) && ticket.owner === caller;
  trace.emit("check", "ownsTicket", { "ticket.id": ticketId }, result);
  return result;
}

function isUnresolved(ticketId) {
  const ticket = store.getTicket(ticketId);
  const result = Boolean(ticket) && ticket.status !== "resolved";
  trace.emit("check", "isUnresolved", { "ticket.id": ticketId }, result);
  return result;
}

function slaElapsed(ticketId) {
  const ticket = store.getTicket(ticketId);
  const result = Boolean(ticket) && clock.now() - ticket.createdAt >= policy.slaMinutes * 60000;
  trace.emit("check", "slaElapsed", { "ticket.id": ticketId }, result, ticket ? { createdAt: ticket.createdAt } : undefined);
  return result;
}

function isNextLevel(ticketId, level) {
  const ticket = store.getTicket(ticketId);
  const result = Boolean(ticket) && level === ticket.level + 1;
  trace.emit("check", "isNextLevel", { "ticket.id": ticketId, requested_level: level }, result);
  return result;
}

module.exports = { ownsTicket, isUnresolved, slaElapsed, isNextLevel };
