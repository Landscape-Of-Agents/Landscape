// The HTTP surface of the escalation flow.
const { router } = require("../http/router");
const { requestEscalation } = require("./handlers");

router.post("/tickets/:id/escalate", (req) => requestEscalation(req.caller, req.params.id, req.body.level));

module.exports = { router };
