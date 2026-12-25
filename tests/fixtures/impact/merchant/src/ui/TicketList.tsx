import { Ticket } from "../escalation/types";
import { TicketCard } from "./TicketCard";

export function TicketList(props: { tickets: Ticket[]; onEscalate: (id: string) => void }) {
  return (
    <ul>
      {props.tickets.map((ticket) => (
        <li key={ticket.id}>
          <TicketCard ticket={ticket} onEscalate={() => props.onEscalate(ticket.id)} />
        </li>
      ))}
    </ul>
  );
}
