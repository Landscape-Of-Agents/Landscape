import { EscalationService } from "../escalation/EscalationService";
import { Ticket } from "../escalation/types";
import { bus } from "../notify/bus";

export class EscalationWorker {
  constructor(private service: EscalationService) {}

  run(tickets: Ticket[], now: number): Ticket[] {
    const due = tickets.filter((ticket) => this.service.canEscalate(ticket, now));
    for (const ticket of due) {
      bus.emit("ticket.escalated", { id: ticket.id });
    }
    return due;
  }
}
