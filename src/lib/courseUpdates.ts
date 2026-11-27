import { useSyncExternalStore } from "react";
import type { RescanPreview } from "@/types";
import { getCourses, rescanCoursePreview } from "@/lib/store";

// Pending folder changes per course, found by the startup check or by
// "Check folder" in course settings. Nothing is applied until the user
// reviews it.
let pending = new Map<number, RescanPreview>();
const listeners = new Set<() => void>();

function emit() {
  for (const l of listeners) l();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function setCourseUpdate(preview: RescanPreview) {
  const next = new Map(pending);
  if (preview.hasChanges) next.set(preview.courseId, preview);
  else next.delete(preview.courseId);
  pending = next;
  emit();
}

export function clearCourseUpdate(courseId: number) {
  if (!pending.has(courseId)) return;
  const next = new Map(pending);
  next.delete(courseId);
  pending = next;
  emit();
}

export function useCourseUpdate(courseId: number): RescanPreview | undefined {
  return useSyncExternalStore(subscribe, () => pending.get(courseId));
}

/** One line, e.g. "3 new lessons, 1 removed". */
export function summarizeRescan(p: RescanPreview): string {
  const parts: string[] = [];
  const n = (count: number, one: string, many: string) =>
    `${count} ${count === 1 ? one : many}`;
  if (p.added.length) parts.push(n(p.added.length, "new lesson", "new lessons"));
  if (p.removed.length) parts.push(`${p.removed.length} removed`);
  if (p.restored.length) parts.push(`${p.restored.length} back`);
  if (p.relinked.length) parts.push(`${p.relinked.length} relinked`);
  if (p.moved.length) parts.push(`${p.moved.length} moved`);
  if (!parts.length && p.newSections.length)
    parts.push(n(p.newSections.length, "new section", "new sections"));
  return parts.join(", ");
}

let startupRan = false;

/**
 * Check every imported course against its folder, one at a time, and record
 * the ones that changed. Sources that can't be reached (Drive signed out,
 * offline, folder moved) are skipped quietly.
 */
export async function checkAllCoursesForUpdates(): Promise<{ title: string; preview: RescanPreview }[]> {
  if (startupRan) return [];
  startupRan = true;
  const found: { title: string; preview: RescanPreview }[] = [];
  let courses;
  try {
    courses = await getCourses();
  } catch {
    return found;
  }
  for (const c of courses) {
    try {
      const preview = await rescanCoursePreview(c.id);
      setCourseUpdate(preview);
      if (preview.hasChanges) found.push({ title: c.title, preview });
    } catch {
      // unreachable source: leave the course as it is
    }
  }
  return found;
}
