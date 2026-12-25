// The HTTP surface of the escalation flow.
const { router } = require("../http/router");
const { escalateByMode } = require("./handlers");

router.post("/tickets/:id/escalate", (req) => escalateByMode(req.caller, req.params.id, req.body.level, req.body.mode));

module.exports = { router };
