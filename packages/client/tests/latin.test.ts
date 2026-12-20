import assert from "node:assert/strict";
import test from "node:test";
import { latin } from "../src/latin";

const all = (words: Record<string, string>) => { for (const [from, to] of Object.entries(words)) assert.equal(latin(from), to); };

test("Korean is spelled as it is said, across syllables", () => all({
  "한국": "hanguk", "사랑해": "saranghae", "감사합니다": "gamsahamnida", "독립": "dongnip", "신라": "silla", "좋아": "joa",
  "좋다": "jota", "없어": "eopseo", "같이": "gachi", "설날": "seollal", "많이": "mani", "괜찮다": "gwaenchanta", "음악": "eumak", "영원히": "yeongwonhi",
}));

test("Cyrillic and Greek keep their capitals, and Greek pairs make one sound", () => all({
  "Миллион алых роз": "Million alykh roz", "ещё": "eshchyo", "Україна": "Ukrayina",
  "Σ'αγαπώ": "S'agapo", "Ευχαριστώ": "Efcharisto", "μου": "mou", "αύριο": "avrio", "Μπορώ": "Boro", "ΟΥΡΑΝΟΣ": "OURANOS", "ΐ": "i",
}));

test("a mixed line only changes where it has to, and the rest is left alone", () => {
  assert.equal(latin("Oh baby 사랑해, yeah"), "Oh baby saranghae, yeah");
  for (const line of ["Hello", "Où est-tu", "", "君の名は", "さくら", "我爱你", "사랑 愛"]) assert.equal(latin(line), undefined);
});
