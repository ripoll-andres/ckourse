import { useState } from "react";
import { ArrowsClockwiseIcon as ArrowsClockwise } from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";
import type { RescanItem, RescanPreview } from "@/types";
import { rescanCourseApply, rescanCoursePreview } from "@/lib/store";
import {
  clearCourseUpdate,
  setCourseUpdate,
  summarizeRescan,
  useCourseUpdate,
} from "@/lib/courseUpdates";

/**
 * "Update course": re-read the source folder, show what changed, apply on
 * confirm. Progress, notes and favorites of lessons that still exist are kept;
 * lessons whose file is gone are flagged, not deleted.
 */
export function CourseRescanCard({
  courseId,
  onApplied,
}: {
  courseId: number;
  onApplied: () => Promise<void>;
}) {
  const pending = useCourseUpdate(courseId);
  const [preview, setPreview] = useState<RescanPreview | null>(null);
  const [checking, setChecking] = useState(false);
  const [applying, setApplying] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const shown = preview ?? pending ?? null;

  const handleCheck = async () => {
    setChecking(true);
    setError(null);
    setMessage(null);
    try {
      const p = await rescanCoursePreview(courseId);
      setCourseUpdate(p);
      if (p.hasChanges) setPreview(p);
      else {
        setPreview(null);
        setMessage("Up to date. Nothing changed in the folder.");
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setChecking(false);
    }
  };

  const handleApply = async () => {
    if (!shown) return;
    setApplying(true);
    setError(null);
    try {
      await rescanCourseApply(courseId, shown.parsed);
      clearCourseUpdate(courseId);
      setPreview(null);
      setMessage(`Updated: ${summarizeRescan(shown)}.`);
      await onApplied();
    } catch (e) {
      setError(String(e));
    } finally {
      setApplying(false);
    }
  };

  const handleCancel = () => {
    setPreview(null);
    clearCourseUpdate(courseId);
  };

  return (
    <div className="rounded-2xl border border-border bg-card shadow-card p-4">
      <div className="flex items-start gap-3">
        <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-secondary">
          <ArrowsClockwise className="size-4 text-foreground" />
        </div>
        <div className="min-w-0 flex-1">
          <p className="font-sans text-sm font-medium text-foreground">Update course</p>
          <p className="mt-0.5 font-sans text-xs text-muted-foreground">
            Read the course folder again and add what's new. Progress and notes
            stay; lessons whose file is gone are marked, not deleted.
          </p>

          {shown ? (
            <div className="mt-3">
              <p className="font-sans text-sm font-medium text-foreground">
                {summarizeRescan(shown)}
              </p>
              <div className="mt-2 flex max-h-56 flex-col gap-2 overflow-y-auto">
                <ItemList label="New" items={shown.added} />
                <ItemList label="File missing" items={shown.removed} />
                <ItemList label="Back again" items={shown.restored} />
                <ItemList label="Found under a new link" items={shown.relinked} />
                <ItemList label="Moved to another section" items={shown.moved} />
              </div>
              <div className="mt-3 flex items-center gap-2">
                <Button size="sm" onClick={handleApply} disabled={applying}>
                  {applying ? "Updating…" : "Apply update"}
                </Button>
                <Button variant="ghost" size="sm" onClick={handleCancel} disabled={applying}>
                  Cancel
                </Button>
              </div>
            </div>
          ) : (
            <Button
              variant="outline"
              size="sm"
              onClick={handleCheck}
              disabled={checking}
              className="mt-3"
            >
              {checking ? "Checking folder…" : "Check folder"}
            </Button>
          )}

          {message && !shown && (
            <p className="mt-2 font-sans text-xs text-muted-foreground">{message}</p>
          )}
          {error && (
            <p role="alert" className="mt-2 font-sans text-xs text-destructive">
              Couldn't read the folder: {error}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

function ItemList({ label, items }: { label: string; items: RescanItem[] }) {
  if (!items.length) return null;
  return (
    <div>
      <p className="font-sans text-xs font-medium text-muted-foreground">
        {label} ({items.length})
      </p>
      <ul className="mt-0.5 flex flex-col gap-0.5">
        {items.map((it, i) => (
          <li key={i} className="truncate font-sans text-xs text-foreground">
            {it.title}
            <span className="text-muted-foreground"> · {it.section}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
