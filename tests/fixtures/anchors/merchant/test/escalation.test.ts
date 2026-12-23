import { EscalationService } from "../src/escalation/EscalationService";
import { policy } from "../src/escalation/policy";

describe("EscalationService", () => {
  it("eligibility_uses_creation_time", () => {
    const service = new EscalationService(policy);
    const ticket = { id: "t1", status: "open", createdAt: 0, updatedAt: Date.now() };
    expect(service.canEscalate(ticket, 300 * 60000)).toBe(true);
  });
});
