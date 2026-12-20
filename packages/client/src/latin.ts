/**
 * How to say a line, in Latin letters: Korean, Cyrillic and Greek. Japanese and Chinese need a dictionary to know
 * how a character is read, so lines with those are left alone.
 */
const initials = ["g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h"];
const vowels = ["a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we", "wi", "yu", "eu", "ui", "i"];
/** A final consonant by itself, and what it becomes when the next syllable starts with a vowel. */
const finals = [["", ""], ["k", "g"], ["k", "kk"], ["k", "ks"], ["n", "n"], ["n", "nj"], ["n", "n"], ["t", "d"], ["l", "r"], ["k", "lg"],
  ["m", "lm"], ["l", "lb"], ["l", "ls"], ["l", "lt"], ["p", "lp"], ["l", "r"], ["m", "m"], ["p", "b"], ["p", "ps"], ["t", "s"],
  ["t", "ss"], ["ng", "ng"], ["t", "j"], ["t", "ch"], ["k", "k"], ["t", "t"], ["p", "p"], ["t", ""]] as const;
const silentH = new Set([6, 15, 27]), nasal: Record<string, string> = { k: "ng", t: "n", p: "m" }, breathy: Record<string, string> = { g: "k", d: "t", j: "ch" };

function korean(text: string) {
  const codes = Array.from(text, (letter) => letter.charCodeAt(0) - 0xac00);
  const start = codes.map((code) => initials[Math.floor(code / 588)]!);
  let out = "";
  codes.forEach((code, i) => {
    const last = code % 28, next = start[i + 1];
    let [end, linked] = finals[last]! as readonly [string, string];
    if (next === "" && last) {
      // The ending moves over to the next syllable; d and t soften before i.
      const soft = Math.floor(codes[i + 1]! % 588 / 28) === 20;
      end = soft && last === 7 ? "j" : soft && last === 25 ? "ch" : linked;
    } else if (next !== undefined && silentH.has(last) && breathy[next]) {
      start[i + 1] = breathy[next];
      end = last === 6 ? "n" : last === 15 ? "l" : "";
    } else if (next === "n" || next === "m") {
      end = nasal[end] ?? end;
      if (end === "l" && next === "n") start[i + 1] = "l";
    } else if (next === "r") {
      if (end === "n" || end === "l") { end = "l"; start[i + 1] = "l"; }
      else if (end) { end = nasal[end] ?? end; start[i + 1] = "n"; }
    }
    out += start[i]! + vowels[Math.floor(code % 588 / 28)]! + end;
  });
  return out;
}

const table = (letters: string, sounds: string) => { const list = sounds.split(" "); return Array.from(letters, (letter, i) => [letter, list[i]!.replace("-", "")] as const); };
const cyrillic = new Map([
  ...table("абвгдеёжзийклмнопрстуфхцчшщъыьэюя", "a b v g d e yo zh z i y k l m n o p r s t u f kh ts ch sh shch - y - e yu ya"),
  ...table("ґєіїўђјљњћџѓќѕ", "g ye i yi w dj j lj nj c dz gj kj dz"),
]);
const greek = new Map(table("αβγδεζηθικλμνξοπρσςτυφχψω", "a v g d e z i th i k l m n x o p r s s t y f ch ps o"));
const greekPairs: Record<string, string> = { ου: "ou", αι: "e", ει: "i", οι: "i", υι: "i", γγ: "ng", γκ: "g", μπ: "b", ντ: "d", τζ: "tz" };

/** Keeps capitals, one for the first letter or all of them. */
const spell = (text: string, sound: string) => text === text.toLowerCase() ? sound
  : text.length > 1 && text === text.toUpperCase() ? sound.toUpperCase() : sound.charAt(0).toUpperCase() + sound.slice(1);

function greekWord(word: string) {
  // ΄ goes, ¨ stays long enough to keep two vowels apart.
  const letters = word.normalize("NFD").replace(/[\u0300\u0301\u0313\u0314\u0342\u0345]/g, "");
  return letters.replace(/[αεη]υ(?!\u0308)(.)?/gi, (pair, after: string | undefined) => {
    const sound = greek.get(pair[0]!.toLowerCase())! + (!after || /[θκξπσςτφχψ]/i.test(after) ? "f" : "v");
    return spell(pair.slice(0, 1), sound) + (after ?? "");
  }).replace(/(?:ου|αι|ει|οι|υι|γγ|γκ|μπ|ντ|τζ)(?!\u0308)/gi, (pair) => spell(pair, greekPairs[pair.toLowerCase()]!))
    .replace(/[\u0370-\u03ff]/g, (letter) => spell(letter, greek.get(letter.toLowerCase()) ?? letter)).replace(/\u0308/g, "");
}

/** The line in Latin letters, or undefined when there is nothing to spell out. */
export function latin(line: string): string | undefined {
  // Kana, and the Chinese characters Japanese shares.
  if (/[\u3040-\u30ff\u3400-\u9fff]/.test(line)) return undefined;
  const text = line.normalize("NFC");
  const out = text.replace(/[\uac00-\ud7a3]+/g, korean)
    .replace(/[\u0400-\u04ff]+/g, (word) => Array.from(word, (letter) => spell(letter, cyrillic.get(letter.toLowerCase()) ?? letter)).join(""))
    .replace(/[\u0370-\u03ff\u1f00-\u1fff]+/g, greekWord);
  return out === text ? undefined : out;
}
