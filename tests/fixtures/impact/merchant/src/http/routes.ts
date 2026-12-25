import express from "express";
import { TicketController } from "./TicketController";
import { EscalationService } from "../escalation/EscalationService";
import { TicketStore } from "../tickets/TicketStore";
import { policy } from "../escalation/policy";

const router = express.Router();
const controller = new TicketController(new EscalationService(policy), new TicketStore());

router.post("/tickets/:id/escalate", controller.escalate);

export default router;
