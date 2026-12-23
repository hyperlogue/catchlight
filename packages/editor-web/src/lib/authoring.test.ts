import { expect, test } from "bun:test";
import { ARTWORK_ACCEPT, artworkEncoding } from "./authoring.js";

test("artwork is encoded as its extension says", () => {
  expect(["Hair.png", "Hair.back.TGA", "Hair.WebP"].map(artworkEncoding)).toEqual(["png", "tga", "webp"]);
  for (const other of ["model.clm", "Hair.jpg", "webp", ""]) expect(artworkEncoding(other)).toBeUndefined();
  for (const extension of ARTWORK_ACCEPT.split(",")) expect(artworkEncoding(`Hair${extension}`)).toBeDefined();
});
