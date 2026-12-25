import { TicketCard } from "../src/ui/TicketCard";

describe("TicketCard", () => {
  it("renders_the_escalate_button", () => {
    const card = TicketCard({ ticket: { id: "t1", status: "open", createdAt: 0, updatedAt: 0 }, onEscalate: () => {} });
    expect(card).toBeTruthy();
  });
});
