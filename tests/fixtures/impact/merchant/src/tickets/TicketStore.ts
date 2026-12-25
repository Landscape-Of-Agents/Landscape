import { Ticket } from "../escalation/types";

export class TicketStore {
  private tickets: Ticket[] = [];

  create(id: string, now: number): Ticket {
    const ticket = { id, status: "open", createdAt: now, updatedAt: now };
    this.tickets.push(ticket);
    return ticket;
  }

  touch(ticket: Ticket, now: number): void {
    ticket.updatedAt = now;
  }

  find(id: string): Ticket | undefined {
    return this.tickets.find((ticket) => ticket.id === id);
  }
}
