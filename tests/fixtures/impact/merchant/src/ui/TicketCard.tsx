import { Ticket } from "../escalation/types";

export function TicketCard(props: { ticket: Ticket; onEscalate: () => void }) {
  return (
    <div className="ticket-card">
      <span className="status">{props.ticket.status}</span>
      <button title="Escalate this ticket" onClick={props.onEscalate}>
        Escalate
      </button>
    </div>
  );
}
