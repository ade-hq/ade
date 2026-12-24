import { describe, expect, test } from "vitest";
import { documentPlace } from "./document-place";

/** The marked part between brackets, with its line and character. */
function shown(text: string, reason: string, pointer = "") {
  const place = documentPlace(text, reason, pointer);
  if (!place) return undefined;
  const { offset, length, line, column, before, marked, after } = place;
  expect(text.slice(offset, offset + length)).toBe(marked);
  return `${String(line)}:${String(column)} ${before}[${marked}]${after}`;
}

describe("the place of a syntax error", () => {
  test.each([
    ["a comma after the last field", '{"a": 1,}', '1:8 {"a": 1[,]}'],
    ["the same before a line break", '{\n  "a": 1,\n}', '2:9 "a": 1[,]'],
    ["a comma after the last item", "[1, 2, ]", "1:6 [1, 2[,] ]"],
    ["two commas", '{"a": 1,, "b": 2}', '1:9 {"a": 1,[,] "b": 2}'],
    ["a missing comma", '{"a": 1 "b": 2}', '1:9 {"a": 1 ["b"]: 2}'],
    ["a missing bracket", '{"a": [1, 2}', '1:12 {"a": [1, 2[}]'],
    ["a missing end", '{"a": {"b": 1}\n', '1:14 {"a": {"b": 1[}]'],
    ["a comment", '{\n// off\n"a": 1}', "2:1 [// off]"],
  ])("%s", (_name, text, place) => {
    expect(shown(text, "malformed_json")).toBe(place);
  });

  test("a file in one long line is quoted around the place", () => {
    const fields = Array.from({ length: 200 }, (_, n) => `"f${String(n)}":1`);
    const place = documentPlace(`{${fields.join(",")},}`, "malformed_json", "");
    expect(place?.line).toBe(1);
    expect(place?.marked).toBe(",");
    expect(place?.before).toMatch(/^….{24}$/);
    expect(place?.after).toBe("}");
  });

  test("a text without an error has no place", () => {
    expect(shown('{"a": 1}', "malformed_json")).toBeUndefined();
    expect(shown("  \n", "malformed_json")).toBeUndefined();
  });
});

describe("the place of a field", () => {
  const text = '{\n  "kinds": {"review": [{"tier": 1}, {"tier": -2}]}\n}';

  test("a value inside lists and objects", () => {
    expect(shown(text, "invalid_range", "/kinds/review/1/tier")).toBe(
      '2:46 …[{"tier": 1}, {"tier": [-2]}]}',
    );
  });

  test("an unknown field is marked by its name", () => {
    expect(shown('{"a/b": {"~c": 1}}', "unknown_field", "/a~1b/~0c")).toBe(
      '1:10 {"a/b": {["~c"]: 1}}',
    );
  });

  test("the second of two equal names, inside the first of two parents", () => {
    const twice = '{"a": {"b": 1, "b": 2}, "a": {"b": 3}}';
    expect(shown(twice, "duplicate_key", "/a/b")).toBe(
      '1:16 {"a": {"b": 1, ["b"]: 2}, "a": {"b": 3}}',
    );
    expect(shown(twice, "duplicate_key", "/a")).toBe(
      '1:25 {"a": {"b": 1, "b": 2}, ["a"]: {"b": 3}}',
    );
  });

  test("a field that the text does not have gets no place", () => {
    for (const pointer of [
      "/owner",
      "/kinds/design",
      "/kinds/review/2",
      "/kinds/review/first",
      "/kinds/review/0/tier/more",
      "",
    ])
      expect(shown(text, "missing_field", pointer)).toBeUndefined();
    expect(shown(text, "duplicate_key", "/kinds")).toBeUndefined();
  });
});
