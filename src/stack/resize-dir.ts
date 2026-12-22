export type ResizeDir = "w" | "e" | "n" | "s" | "nw" | "ne" | "sw" | "se";

type Box = { left: number; top: number; right: number; bottom: number };

/**
 * The edge or corner that a gesture resize from this point moves. The card is split in
 * thirds: the outer cells are its corners and edges, and the middle one takes the nearest
 * corner. A folded memo has no height to change, so it only takes a side.
 */
export function gestureResizeDir(x: number, y: number, card: Box, sidesOnly: boolean): ResizeDir {
  const across = (x - card.left) / Math.max(1, card.right - card.left);
  const down = (y - card.top) / Math.max(1, card.bottom - card.top);
  const nearX = across < 0.5 ? "w" : "e";
  if (sidesOnly) {
    return nearX;
  }
  const nearY = down < 0.5 ? "n" : "s";
  const midX = across >= 1 / 3 && across <= 2 / 3;
  const midY = down >= 1 / 3 && down <= 2 / 3;
  if (midX === midY) {
    return `${nearY}${nearX}`;
  }
  return midX ? nearY : nearX;
}
