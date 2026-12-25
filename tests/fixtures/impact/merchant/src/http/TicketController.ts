import { EscalationService } from "../escalation/EscalationService";
import { TicketStore } from "../tickets/TicketStore";

export class TicketController {
  constructor(private service: EscalationService, private store: TicketStore) {}

  escalate(id: string, now: number) {
    const ticket = this.store.find(id);
    if (!ticket || !this.service.canEscalate(ticket, now)) {
      return { status: 409 };
    }
    ticket.status = "escalated";
    return { status: 200, ticket };
  }
}
