// In-memory tickets. An update never touches createdAt, so it cannot reset the SLA clock.
const clock = require("./clock");
const trace = require("./trace");

const tickets = new Map();

function createTicket(id, owner) {
  const ticket = { id, owner, status: "open", createdAt: clock.now(), updatedAt: clock.now(), level: 0 };
  tickets.set(id, ticket);
  trace.emit("created", "createTicket", { "ticket.id": id }, undefined, { createdAt: ticket.createdAt });
  return ticket;
}

function getTicket(id) {
  return tickets.get(id);
}

function updateTicket(id, fields) {
  const ticket = tickets.get(id);
  if (!ticket) return undefined;
  const { createdAt, id: ignored, ...allowed } = fields;
  Object.assign(ticket, allowed, { updatedAt: clock.now() });
  trace.emit("update", "updateTicket", { "ticket.id": id }, undefined, { createdAt: ticket.createdAt });
  return ticket;
}

function resolveTicket(id) {
  const ticket = tickets.get(id);
  if (!ticket) return undefined;
  ticket.status = "resolved";
  ticket.updatedAt = clock.now();
  trace.emit("resolve", "resolveTicket", { "ticket.id": id });
  return ticket;
}

function reset() {
  tickets.clear();
}

module.exports = { createTicket, getTicket, updateTicket, resolveTicket, reset };
