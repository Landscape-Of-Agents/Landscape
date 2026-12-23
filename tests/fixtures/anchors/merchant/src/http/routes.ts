import express from "express";
import { EscalationService } from "../escalation/EscalationService";
import { policy } from "../escalation/policy";
import { db } from "./db";

const router = express.Router();
const service = new EscalationService(policy);

router.post("/tickets/:id/escalate", async (req, res) => {
  const rows = await db.query("SELECT id, status, created_at FROM tickets WHERE id = $1", [req.params.id]);
  const ticket = rows[0];
  res.json(service.escalate(ticket, Date.now()));
});

export async function search(column: string, value: string) {
  return db.query(`SELECT id FROM tickets WHERE ${column} = $1`, [value]);
}

export default router;
