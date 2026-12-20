import React from "react";
import { act, render } from "@testing-library/react-native";
import { useQuiet } from "../src/hooks/useQuiet";

type Player = { current: string; position: number; at?: number; sing?: number; toggle?: () => string };

test("a page redraws for another song, not while the song plays or the sound changes", async () => {
  let drawn = 0, seen: Player | undefined;
  const Page = React.memo(function Page({ player }: { player: Player }) { drawn++; seen = player; return null; });
  let set: (next: Player) => void = () => {};
  function App() {
    const [player, change] = React.useState<Player>({ current: "a", position: 0, toggle: () => "first" });
    set = change;
    return <Page player={useQuiet(player, ["current"])} />;
  }
  render(<App />);
  const toggle = seen!.toggle!;
  for (let i = 1; i < 20; i++) await act(async () => set({ current: "a", position: i, at: i, sing: i, toggle: () => `press ${i}` }));
  expect(drawn).toBe(1);
  // `at` and `sing` weren't there at first.
  expect(seen).toMatchObject({ position: 19, at: 19, sing: 19 });
  expect(toggle()).toBe("press 19");
  await act(async () => set({ current: "b", position: 0, toggle: () => "" }));
  expect(seen!.current).toBe("b");
  // A control that goes away is worth a redraw.
  const before = drawn;
  await act(async () => set({ current: "b", position: 0 }));
  expect(drawn).toBe(before + 1);
  expect(seen!.toggle).toBeUndefined();
});
