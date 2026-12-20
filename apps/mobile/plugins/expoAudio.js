const fs = require("node:fs");
const path = require("node:path");

/** Ways to change Expo Audio's own source that do nothing the second time and stop the build when it has moved. */
module.exports = (mod, folder) => {
  const src = path.join(path.dirname(require.resolve("expo-audio/package.json", { paths: [mod.modRequest.projectRoot] })), folder);
  return {
    src,
    patch(name, before, after) {
      const file = path.join(src, name);
      const source = fs.readFileSync(file, "utf8");
      if (source.includes(after)) return;
      if (source.split(before).length !== 2) throw new Error(`Review Mint's hook in expo-audio/${name}`);
      fs.writeFileSync(file, source.replace(before, () => after));
    },
    /** Swaps a whole file, if it still holds `known`. */
    replace(name, from, known) {
      const file = path.join(src, name);
      const source = fs.readFileSync(file, "utf8"), mine = fs.readFileSync(from, "utf8");
      if (source === mine) return;
      if (!source.includes(known)) throw new Error(`Review Mint's copy of expo-audio/${name}`);
      fs.writeFileSync(file, mine);
    },
  };
};
