import { describedArtist } from "../src/features/catalog/describedArtist";

const id = "7b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c";

test("a saved song that is linked goes to the artist of the song that describes it, asked once", async () => {
  const request = jest.fn(async () => ({ track: { described: { id: "abcdefghijk", artistIds: ["UCpaperlanterns000000000"], name: "Music" } } }));
  expect(await describedArtist({ request } as never, id)).toBe("UCpaperlanterns000000000");
  expect(await describedArtist({ request } as never, id)).toBe("UCpaperlanterns000000000");
  expect(request).toHaveBeenCalledTimes(1);
  expect(request).toHaveBeenCalledWith(`/api/player/info/${id}`);
});

test("other songs have none, and a failed question is asked again", async () => {
  const never = jest.fn();
  expect(await describedArtist({ request: never } as never, "yt:abcdefghijk")).toBeNull();
  expect(never).not.toHaveBeenCalled();
  const other = "0b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c";
  expect(await describedArtist({ request: async () => { throw new Error("offline"); } } as never, other)).toBeNull();
  expect(await describedArtist({ request: async () => ({ track: { described: { id: "x", artistIds: ["UCpaperlanterns000000000"] } } }) } as never, other)).toBe("UCpaperlanterns000000000");
  expect(await describedArtist({ request: async () => ({ track: { described: null } }) } as never, "1b2ecdf8-4c0d-4e92-bf02-4be7cb6ffd8c")).toBeNull();
});
