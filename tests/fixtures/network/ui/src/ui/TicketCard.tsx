import { Ticket } from "../escalation/types";
import { EscalationService } from "../escalation/EscalationService";

// The merchant ticket card: shows a ticket and whether it can be escalated now.
export function TicketCard(props: { ticket: Ticket; service: EscalationService; now: number }) {
  const { ticket, service, now } = props;
  const eligible = service.canEscalate(ticket, now);
  return (
    <article className="ticket-card">
      <h2>Ticket {ticket.id}</h2>
      <p>Opened {new Date(ticket.createdAt).toISOString()}</p>
      <button disabled={!eligible}>Escalate</button>
    </article>
  );
}
