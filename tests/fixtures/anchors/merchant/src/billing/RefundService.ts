export class EscalationService {
  canEscalate(refund: { amount: number }, now: number): boolean {
    const limit = 500;
    return refund.amount > limit;
  }
}

export function total(items: number[]): number {
  let sum = 0;
  for (const item of items) {
    const sum = item;
    void sum;
  }
  return sum;
}

export function refundable(refund: { amount: number; status: string }): boolean {
  const check = (refund: { state: string }) => refund.state === "open";
  return check({ state: refund.status });
}
