import { Ticket } from "./types";
import { policy } from "./policy";

export class EscalationService {
  constructor(private policy: typeof policy) {}

  canEscalate(ticket: Ticket, now: number): boolean {
    if (ticket.status === "closed") {
      return false;
    }
    const age = now - ticket.createdAt;
    return age > this.policy.sla.minutes * 60000;
  }

  escalate(ticket: Ticket, now: number): Ticket {
    if (!this.canEscalate(ticket, now)) {
      return ticket;
    }
    ticket.status = "escalated";
    return ticket;
  }
}
