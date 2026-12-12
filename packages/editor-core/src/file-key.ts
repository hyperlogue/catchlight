/**
 * Keeps only the last path segment, so a save never writes back into a tree
 * the user did not name, and maps characters outside the key charset to `_`.
 */
export function fileKey(name: string): string {
  const last = name.split(/[\\/]/).pop() ?? "";
  const safe = last.replace(/[^A-Za-z0-9._-]/g, "_").replace(/^[.-]+/, "");
  return safe.length > 0 ? safe : "untitled.clm";
}
