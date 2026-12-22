export function collectionSidebarWidthBounds(available: number) {
  const max = available > 0 ? Math.min(280, Math.floor(available * 0.45)) : 280;
  return { min: Math.min(156, max), max };
}

export function resolveCollectionSidebarWidth(preferred: number | null, available: number) {
  const { min, max } = collectionSidebarWidthBounds(available);
  return Math.min(max, Math.max(min, Math.round(preferred ?? 184)));
}
