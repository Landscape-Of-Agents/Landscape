import { bus } from "./bus";

export function notifyOwner(event: { id: string }): string {
  return `ticket ${event.id} escalated`;
}

bus.on("ticket.escalated", notifyOwner);
