/** Draws a square QR matrix (row by row, 1 is dark) as one SVG path with the quiet edge scanners need. */
export function qrPath(modules: ArrayLike<number>) {
  const size = Math.round(Math.sqrt(modules.length)), margin = 2;
  let path = "";
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const start = x;
      while (x < size && modules[y * size + x] === 1) x++;
      if (x > start) path += `M${start + margin} ${y + margin}h${x - start}v1h${start - x}z`;
    }
  }
  return { box: size + margin * 2, path };
}
