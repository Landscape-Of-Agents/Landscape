import { EscalationService } from "../src/escalation/EscalationService";
import { policy } from "../src/escalation/policy";

describe("EscalationService", () => {
  it("eligibility_uses_creation_time", () => {
    const service = new EscalationService(policy);
    const ticket = { id: "t1", status: "open", createdAt: 0, updatedAt: 299 * 60000 };
    expect(service.canEscalate(ticket, 300 * 60000)).toBe(true);
  });

  it("escalates_at_exact_sla_boundary", () => {
    const service = new EscalationService(policy);
    const ticket = { id: "t2", status: "open", createdAt: 0, updatedAt: 0 };
    expect(service.canEscalate(ticket, 240 * 60000)).toBe(true);
    expect(service.canEscalate(ticket, 240 * 60000 - 1)).toBe(false);
  });

  it("closed_tickets_never_escalate", () => {
    const service = new EscalationService(policy);
    const ticket = { id: "t3", status: "closed", createdAt: 0, updatedAt: 0 };
    expect(service.canEscalate(ticket, 999 * 60000)).toBe(false);
  });
});
