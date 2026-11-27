import { describe, expect, it } from "vitest";
import type { RescanPreview } from "@/types";
import { summarizeRescan } from "./courseUpdates";

const base: RescanPreview = {
  courseId: 1,
  added: [],
  removed: [],
  restored: [],
  relinked: [],
  moved: [],
  newSections: [],
  unchanged: 0,
  hasChanges: true,
  parsed: {} as RescanPreview["parsed"],
};
const item = { section: "S", title: "L" };

describe("summarizeRescan", () => {
  it("counts new and removed lessons", () => {
    expect(summarizeRescan({ ...base, added: [item, item, item], removed: [item] })).toBe(
      "3 new lessons, 1 removed",
    );
  });
  it("uses the singular for one new lesson", () => {
    expect(summarizeRescan({ ...base, added: [item] })).toBe("1 new lesson");
  });
});
