// The HTTP surface of the escalation flow.
const { router } = require("../http/router");
const { requestEscalation, fastTrackEscalation } = require("./handlers");

router.post("/tickets/:id/escalate", (req) => requestEscalation(req.caller, req.params.id, req.body.level));
router.post("/tickets/:id/fast-track", (req) => fastTrackEscalation(req.caller, req.params.id, req.body.level));

module.exports = { router };
