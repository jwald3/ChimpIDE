/** Formats a price in cents for display. Fixture for ChimpIDE TypeScript support. */
export function formatPrice(cents: number, currency = "USD"): string {
  if (!Number.isFinite(cents)) {
    throw new RangeError("cents must be finite");
  }
  return new Intl.NumberFormat("en-US", { style: "currency", currency }).format(cents / 100);
}
