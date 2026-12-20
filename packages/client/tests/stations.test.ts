import assert from "node:assert/strict";
import test from "node:test";
import { homeStations, openedStation, type Station } from "../src/stations";

const list = (...places: (number | null | undefined)[]) => places.map((forYou, id) => ({ id: String(id), forYou }) as unknown as Station);
const ids = (stations: Station[]) => stations.map((station) => station.id).join("");

test("Home starts with the listener's stations and keeps the administrator's order after them", () => {
  assert.equal(ids(homeStations(list(null, 1, null, 0))), "3102");
  // An older server doesn't say what fits.
  assert.equal(ids(homeStations(list(undefined, undefined))), "01");
  assert.equal(homeStations(list(...Array.from({ length: 20 }, () => null))).length, 14);
  assert.equal(ids(homeStations(openedStation(openedStation(list(null, 0, null, 1), "2"), "0"))), "0213");
});
