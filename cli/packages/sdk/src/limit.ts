// Cloud answers 402 when a free-tier org has used
// its monthly events. Each later event gets the same answer.
let warned = false;

/** Test-only. */
export function __resetLimitWarning(): void {
  warned = false;
}

/** Return true when the status is the monthly event limit. */
export function warnIfEventLimit(status: number | null): boolean {
  if (status !== 402) return false;
  if (!warned && typeof console !== "undefined") {
    warned = true;
    console.warn(
      "[dif] dif analytics dropped events: this org used its 1,000,000 free events this month (the free monthly event limit). " +
        "Events are dropped until you upgrade (dif analytics, Billing) or the month ends.",
    );
  }
  return true;
}
