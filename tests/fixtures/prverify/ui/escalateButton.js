// The escalate button's label. MER-184 is a UI task: it changes this label and nothing else.
function escalateLabel(ticket) {
  return `Escalate ${ticket.id}`;
}

module.exports = { escalateLabel };
