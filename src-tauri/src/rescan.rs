//! Rescan an imported course: re-read its source folder with the same parser
//! and merge the result into the existing rows, so progress, resume position,
//! notes and favorites survive. Lessons are matched by their stored URI
//! (`gdrive:<fileId>`, `srv:<id>:<path>` or the local path) and, failing that,
//! by section + lesson title. Lessons whose file disappeared are flagged
//! `missing` instead of deleted.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, Result as SqlResult};
use serde::{Deserialize, Serialize};

use crate::parser::ParsedCourse;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RescanItem {
    pub section: String,
    pub title: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RescanPreview {
    pub course_id: i64,
    /// Lessons in the folder that the course does not have yet.
    pub added: Vec<RescanItem>,
    /// Lessons whose file is gone. They stay, flagged as missing.
    pub removed: Vec<RescanItem>,
    /// Lessons flagged missing whose file is back.
    pub restored: Vec<RescanItem>,
    /// Lessons found by title after their URI changed (e.g. re-uploaded to Drive).
    pub relinked: Vec<RescanItem>,
    /// Lessons that now sit in another section.
    pub moved: Vec<RescanItem>,
    pub new_sections: Vec<String>,
    pub unchanged: usize,
    pub has_changes: bool,
    /// The fresh parse; the frontend hands it back to `apply`.
    pub parsed: ParsedCourse,
}

struct Existing {
    id: i64,
    section: String,
    title: String,
    video_path: String,
    missing: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum MatchKind {
    Uri,
    Title,
}

/// Result of matching: for each parsed lesson (section idx, lesson idx), the
/// existing lesson it maps to, if any.
struct Plan {
    matches: HashMap<(usize, usize), (usize, MatchKind)>,
    unmatched_existing: Vec<usize>,
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

fn load_existing(conn: &Connection, course_id: i64) -> SqlResult<Vec<Existing>> {
    let mut stmt = conn.prepare(
        "SELECT l.id, s.title, l.title, l.video_path, l.missing
         FROM lessons l JOIN sections s ON l.section_id = s.id
         WHERE s.course_id = ?1
         ORDER BY s.sort_order, l.sort_order, l.id",
    )?;
    let rows = stmt
        .query_map(params![course_id], |row| {
            Ok(Existing {
                id: row.get(0)?,
                section: row.get(1)?,
                title: row.get(2)?,
                video_path: row.get(3)?,
                missing: row.get::<_, i32>(4)? != 0,
            })
        })?
        .collect::<SqlResult<Vec<_>>>()?;
    Ok(rows)
}

fn build_plan(existing: &[Existing], parsed: &ParsedCourse) -> Plan {
    let mut matches = HashMap::new();
    let mut claimed: HashSet<usize> = HashSet::new();

    // Pass 1: exact URI.
    let mut by_uri: HashMap<&str, usize> = HashMap::new();
    for (i, e) in existing.iter().enumerate() {
        by_uri.entry(e.video_path.as_str()).or_insert(i);
    }
    for (si, s) in parsed.sections.iter().enumerate() {
        for (li, l) in s.lessons.iter().enumerate() {
            if let Some(&ei) = by_uri.get(l.video_path.as_str()) {
                if claimed.insert(ei) {
                    matches.insert((si, li), (ei, MatchKind::Uri));
                }
            }
        }
    }

    // Pass 2: section + title, among lessons nobody claimed by URI.
    let mut by_key: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, e) in existing.iter().enumerate() {
        if !claimed.contains(&i) {
            by_key
                .entry((norm(&e.section), norm(&e.title)))
                .or_default()
                .push(i);
        }
    }
    for (si, s) in parsed.sections.iter().enumerate() {
        for (li, l) in s.lessons.iter().enumerate() {
            if matches.contains_key(&(si, li)) {
                continue;
            }
            let key = (norm(&s.title), norm(&l.title));
            if let Some(list) = by_key.get_mut(&key) {
                if let Some(pos) = list.iter().position(|i| !claimed.contains(i)) {
                    let ei = list.remove(pos);
                    claimed.insert(ei);
                    matches.insert((si, li), (ei, MatchKind::Title));
                }
            }
        }
    }

    // Pass 3: title alone, only when it is unique on both sides (a lesson that
    // changed section and URI at the same time). Lessons already missing are
    // left out: a new file elsewhere with the same name is a new lesson.
    let mut free_existing: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in existing.iter().enumerate() {
        if !claimed.contains(&i) && !e.missing {
            free_existing.entry(norm(&e.title)).or_default().push(i);
        }
    }
    let mut free_parsed: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (si, s) in parsed.sections.iter().enumerate() {
        for (li, l) in s.lessons.iter().enumerate() {
            if !matches.contains_key(&(si, li)) {
                free_parsed.entry(norm(&l.title)).or_default().push((si, li));
            }
        }
    }
    for (title, parsed_list) in &free_parsed {
        if parsed_list.len() != 1 {
            continue;
        }
        if let Some(ex) = free_existing.get(title) {
            if ex.len() == 1 {
                claimed.insert(ex[0]);
                matches.insert(parsed_list[0], (ex[0], MatchKind::Title));
            }
        }
    }

    let unmatched_existing = (0..existing.len()).filter(|i| !claimed.contains(i)).collect();
    Plan {
        matches,
        unmatched_existing,
    }
}

fn section_titles(conn: &Connection, course_id: i64) -> SqlResult<Vec<String>> {
    let mut stmt = conn.prepare("SELECT title FROM sections WHERE course_id = ?1 ORDER BY sort_order, id")?;
    let rows = stmt
        .query_map(params![course_id], |row| row.get::<_, String>(0))?
        .collect::<SqlResult<Vec<_>>>()?;
    Ok(rows)
}

/// A flat course (videos at the root) gets one section named after the root
/// folder. The rescan doesn't know the name the import used (the course title
/// may have been edited since), so a single section keeps the existing title.
fn align_flat_section(existing_sections: &[String], parsed: &mut ParsedCourse) {
    if existing_sections.len() == 1 && parsed.sections.len() == 1 {
        parsed.sections[0].title = existing_sections[0].clone();
    }
}

/// Compare a fresh parse with what the course holds. Changes nothing.
pub fn preview(conn: &Connection, course_id: i64, mut parsed: ParsedCourse) -> SqlResult<RescanPreview> {
    align_flat_section(&section_titles(conn, course_id)?, &mut parsed);
    let existing = load_existing(conn, course_id)?;
    let plan = build_plan(&existing, &parsed);

    let existing_sections: HashSet<String> =
        section_titles(conn, course_id)?.iter().map(|t| norm(t)).collect();

    let mut added = Vec::new();
    let mut restored = Vec::new();
    let mut relinked = Vec::new();
    let mut moved = Vec::new();
    let mut unchanged = 0;
    let mut new_sections = Vec::new();

    for (si, s) in parsed.sections.iter().enumerate() {
        if !existing_sections.contains(&norm(&s.title)) {
            new_sections.push(s.title.clone());
        }
        for (li, l) in s.lessons.iter().enumerate() {
            let item = RescanItem {
                section: s.title.clone(),
                title: l.title.clone(),
            };
            match plan.matches.get(&(si, li)) {
                None => added.push(item),
                Some(&(ei, kind)) => {
                    let e = &existing[ei];
                    let mut changed = false;
                    if e.missing {
                        restored.push(item.clone());
                        changed = true;
                    }
                    if kind == MatchKind::Title {
                        relinked.push(item.clone());
                        changed = true;
                    }
                    if norm(&e.section) != norm(&s.title) {
                        moved.push(item.clone());
                        changed = true;
                    }
                    if !changed {
                        unchanged += 1;
                    }
                }
            }
        }
    }

    let removed: Vec<RescanItem> = plan
        .unmatched_existing
        .iter()
        .map(|&i| &existing[i])
        .filter(|e| !e.missing)
        .map(|e| RescanItem {
            section: e.section.clone(),
            title: e.title.clone(),
        })
        .collect();

    let has_changes = !added.is_empty()
        || !removed.is_empty()
        || !restored.is_empty()
        || !relinked.is_empty()
        || !moved.is_empty()
        || !new_sections.is_empty();

    Ok(RescanPreview {
        course_id,
        added,
        removed,
        restored,
        relinked,
        moved,
        new_sections,
        unchanged,
        has_changes,
        parsed,
    })
}

/// Merge a fresh parse into the course, in one transaction.
pub fn apply(conn: &Connection, course_id: i64, parsed: &ParsedCourse) -> SqlResult<()> {
    conn.execute_batch("BEGIN")?;
    match apply_inner(conn, course_id, parsed) {
        Ok(()) => conn.execute_batch("COMMIT"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn apply_inner(conn: &Connection, course_id: i64, parsed: &ParsedCourse) -> SqlResult<()> {
    let exists: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM courses WHERE id = ?1",
        params![course_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }

    let mut parsed = parsed.clone();
    align_flat_section(&section_titles(conn, course_id)?, &mut parsed);
    let parsed = &parsed;
    let existing = load_existing(conn, course_id)?;
    let plan = build_plan(&existing, parsed);

    // Sections: reuse by title, create the new ones, renumber.
    let mut free_sections: Vec<(i64, String)> = {
        let mut stmt =
            conn.prepare("SELECT id, title FROM sections WHERE course_id = ?1 ORDER BY sort_order, id")?;
        let rows = stmt
            .query_map(params![course_id], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?
            .collect::<SqlResult<Vec<_>>>()?;
        rows
    };
    let mut section_ids = Vec::with_capacity(parsed.sections.len());
    for s in &parsed.sections {
        let pos = free_sections.iter().position(|(_, t)| norm(t) == norm(&s.title));
        let sid = match pos {
            Some(p) => {
                let (sid, _) = free_sections.remove(p);
                conn.execute(
                    "UPDATE sections SET title = ?1, sort_order = ?2 WHERE id = ?3",
                    params![s.title, s.order, sid],
                )?;
                sid
            }
            None => {
                conn.execute(
                    "INSERT INTO sections (course_id, title, sort_order) VALUES (?1, ?2, ?3)",
                    params![course_id, s.title, s.order],
                )?;
                conn.last_insert_rowid()
            }
        };
        section_ids.push(sid);
    }
    // Sections no longer in the folder go after the others; they keep only
    // missing lessons and are dropped below if they end up empty.
    let base = parsed.sections.iter().map(|s| s.order).max().map_or(0, |m| m + 1);
    for (i, (sid, _)) in free_sections.iter().enumerate() {
        conn.execute(
            "UPDATE sections SET sort_order = ?1 WHERE id = ?2",
            params![base + i, sid],
        )?;
    }

    // Resources carry no user state: rebuild them from the parse, except the
    // ones attached to lessons that are going missing.
    conn.execute(
        "DELETE FROM resources WHERE course_id = ?1 AND lesson_id IS NULL",
        params![course_id],
    )?;
    for r in &parsed.resources {
        let rt = format!("{:?}", r.resource_type).to_lowercase();
        conn.execute(
            "INSERT INTO resources (course_id, lesson_id, title, path, resource_type) VALUES (?1, NULL, ?2, ?3, ?4)",
            params![course_id, r.title, r.path, rt],
        )?;
    }

    for (si, s) in parsed.sections.iter().enumerate() {
        let section_id = section_ids[si];
        for (li, l) in s.lessons.iter().enumerate() {
            let parsed_minutes = (l.duration_secs / 60) as i64;
            let lesson_id = match plan.matches.get(&(si, li)) {
                Some(&(ei, _)) => {
                    let id = existing[ei].id;
                    // Keep id, progress, position, favorites and notes; refresh
                    // where the file is and how it is listed. A duration the
                    // player backfilled wins over a 0 from the parse.
                    conn.execute(
                        "UPDATE lessons SET section_id = ?1, title = ?2, video_path = ?3, sort_order = ?4,
                                missing = 0,
                                duration = CASE WHEN ?5 > 0 THEN ?5 ELSE duration END
                         WHERE id = ?6",
                        params![section_id, l.title, l.video_path, l.order, parsed_minutes, id],
                    )?;
                    conn.execute(
                        "UPDATE notes SET lesson_title = ?1 WHERE lesson_id = ?2 AND course_id = ?3",
                        params![l.title, id, course_id],
                    )?;
                    conn.execute("DELETE FROM subtitles WHERE lesson_id = ?1", params![id])?;
                    conn.execute("DELETE FROM resources WHERE lesson_id = ?1", params![id])?;
                    id
                }
                None => {
                    conn.execute(
                        "INSERT INTO lessons (section_id, title, video_path, sort_order, completed, is_last_watched, duration)
                         VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                        params![section_id, l.title, l.video_path, l.order, parsed_minutes],
                    )?;
                    conn.last_insert_rowid()
                }
            };

            for sub in &l.subtitles {
                conn.execute(
                    "INSERT INTO subtitles (lesson_id, path, language, is_positional_match) VALUES (?1, ?2, ?3, ?4)",
                    params![lesson_id, sub.path, sub.language, sub.is_positional_match as i32],
                )?;
            }
            for r in &l.resources {
                let rt = format!("{:?}", r.resource_type).to_lowercase();
                conn.execute(
                    "INSERT INTO resources (course_id, lesson_id, title, path, resource_type) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![course_id, lesson_id, r.title, r.path, rt],
                )?;
            }
        }
    }

    for &ei in &plan.unmatched_existing {
        conn.execute(
            "UPDATE lessons SET missing = 1 WHERE id = ?1",
            params![existing[ei].id],
        )?;
    }
    // Missing lessons go after the present ones of their section, in their old order.
    let mut next_order: HashMap<i64, i64> = HashMap::new();
    for &ei in &plan.unmatched_existing {
        let id = existing[ei].id;
        let section_id: i64 =
            conn.query_row("SELECT section_id FROM lessons WHERE id = ?1", params![id], |r| r.get(0))?;
        let next = match next_order.get(&section_id) {
            Some(&n) => n,
            None => conn.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM lessons WHERE section_id = ?1 AND missing = 0",
                params![section_id],
                |r| r.get(0),
            )?,
        };
        conn.execute("UPDATE lessons SET sort_order = ?1 WHERE id = ?2", params![next, id])?;
        next_order.insert(section_id, next + 1);
    }

    conn.execute(
        "DELETE FROM sections WHERE course_id = ?1
           AND id NOT IN (SELECT DISTINCT section_id FROM lessons)",
        params![course_id],
    )?;

    if parsed.description.is_some() || parsed.thumbnail_path.is_some() {
        conn.execute(
            "UPDATE courses SET description = COALESCE(?1, description),
                                thumbnail_path = COALESCE(?2, thumbnail_path)
             WHERE id = ?3",
            params![parsed.description, parsed.thumbnail_path, course_id],
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{self, SaveCourseInput};
    use crate::parser::{Confidence, ParsedLesson, ParsedSection};

    fn temp_db() -> (Connection, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ckourse-rescan-{}", uuid::Uuid::new_v4()));
        let conn = db::init_db(&dir).expect("init db");
        (conn, dir)
    }

    fn lesson(title: &str, uri: &str, order: usize) -> ParsedLesson {
        ParsedLesson {
            title: title.into(),
            order,
            video_path: uri.into(),
            duration_secs: 120,
            subtitles: vec![],
            resources: vec![],
        }
    }

    fn course(sections: Vec<(&str, Vec<ParsedLesson>)>) -> ParsedCourse {
        let total = sections.iter().map(|(_, l)| l.len()).sum();
        ParsedCourse {
            title: "Course".into(),
            description: None,
            thumbnail_path: None,
            sections: sections
                .into_iter()
                .enumerate()
                .map(|(i, (t, lessons))| ParsedSection {
                    title: t.into(),
                    order: i,
                    lessons,
                })
                .collect(),
            resources: vec![],
            confidence: Confidence::High,
            confidence_reasons: vec![],
            total_video_count: total,
            folder_path: "gdrive:root".into(),
        }
    }

    fn import(conn: &Connection, parsed: &ParsedCourse) -> i64 {
        let input = SaveCourseInput {
            title: "Course".into(),
            author: String::new(),
            accent_color: "#000000".into(),
            category: "other".into(),
        };
        db::save_parsed_course(conn, parsed, &input).unwrap()
    }

    fn lesson_id(conn: &Connection, course_id: i64, title: &str) -> i64 {
        conn.query_row(
            "SELECT l.id FROM lessons l JOIN sections s ON l.section_id = s.id
             WHERE s.course_id = ?1 AND l.title = ?2",
            params![course_id, title],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn first_import() -> ParsedCourse {
        course(vec![
            (
                "01 Basics",
                vec![lesson("Intro", "gdrive:a", 0), lesson("Setup", "gdrive:b", 1)],
            ),
            ("02 Advanced", vec![lesson("Traits", "gdrive:c", 0)]),
        ])
    }

    #[test]
    fn adds_new_sections_and_lessons_and_keeps_progress() {
        let (conn, dir) = temp_db();
        let cid = import(&conn, &first_import());
        let intro = lesson_id(&conn, cid, "Intro");
        db::toggle_lesson_completed(&conn, intro).unwrap();
        db::save_lesson_position(&conn, intro, 42.5).unwrap();
        db::set_last_watched(&conn, cid, intro).unwrap();
        db::toggle_favorite(&conn, intro).unwrap();
        db::add_note(&conn, cid, intro, "Intro", "remember this").unwrap();

        let fresh = course(vec![
            (
                "01 Basics",
                vec![
                    lesson("Intro", "gdrive:a", 0),
                    lesson("Setup", "gdrive:b", 1),
                    lesson("Tooling", "gdrive:d", 2),
                ],
            ),
            ("02 Advanced", vec![lesson("Traits", "gdrive:c", 0)]),
            ("03 Bonus", vec![lesson("Q&A", "gdrive:e", 0)]),
        ]);

        let p = preview(&conn, cid, fresh.clone()).unwrap();
        assert!(p.has_changes);
        assert_eq!(p.added.len(), 2);
        assert_eq!(p.new_sections, vec!["03 Bonus".to_string()]);
        assert!(p.removed.is_empty());
        assert_eq!(p.unchanged, 3);

        apply(&conn, cid, &p.parsed).unwrap();
        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        assert_eq!(detail.sections.len(), 3);
        assert_eq!(detail.sections[0].lessons.len(), 3);
        assert_eq!(detail.sections[2].title, "03 Bonus");

        let l = &detail.sections[0].lessons[0];
        assert_eq!(l.id, intro, "matched lesson keeps its id");
        assert!(l.completed);
        assert!(l.is_last_watched);
        assert!(l.favorited);
        assert_eq!(l.last_position, 42.5);
        assert_eq!(db::get_course_notes(&conn, cid).unwrap().len(), 1);

        // A second rescan of the same folder is a no-op.
        let again = preview(&conn, cid, fresh).unwrap();
        assert!(!again.has_changes);
        assert_eq!(again.unchanged, 5);

        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removed_file_is_flagged_missing_and_keeps_progress() {
        let (conn, dir) = temp_db();
        let cid = import(&conn, &first_import());
        let traits = lesson_id(&conn, cid, "Traits");
        db::toggle_lesson_completed(&conn, traits).unwrap();
        db::add_note(&conn, cid, traits, "Traits", "note").unwrap();

        // Whole "02 Advanced" folder is gone.
        let fresh = course(vec![(
            "01 Basics",
            vec![lesson("Intro", "gdrive:a", 0), lesson("Setup", "gdrive:b", 1)],
        )]);
        let p = preview(&conn, cid, fresh.clone()).unwrap();
        assert_eq!(
            p.removed,
            vec![RescanItem {
                section: "02 Advanced".into(),
                title: "Traits".into()
            }]
        );
        apply(&conn, cid, &p.parsed).unwrap();

        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        assert_eq!(detail.sections.len(), 2, "section with a missing lesson stays");
        let t = &detail.sections[1].lessons[0];
        assert_eq!(t.id, traits);
        assert!(t.missing);
        assert!(t.completed);
        assert_eq!(db::get_course_notes(&conn, cid).unwrap().len(), 1);

        // Already-missing lessons are not reported again.
        assert!(!preview(&conn, cid, fresh).unwrap().has_changes);

        // The file comes back: flag cleared, progress intact.
        let p = preview(&conn, cid, first_import()).unwrap();
        assert_eq!(p.restored.len(), 1);
        apply(&conn, cid, &p.parsed).unwrap();
        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        let t = &detail.sections[1].lessons[0];
        assert!(!t.missing);
        assert!(t.completed);

        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn changed_uri_matches_by_section_and_title() {
        let (conn, dir) = temp_db();
        let cid = import(&conn, &first_import());
        let setup = lesson_id(&conn, cid, "Setup");
        db::toggle_lesson_completed(&conn, setup).unwrap();
        db::save_lesson_position(&conn, setup, 10.0).unwrap();

        // "Setup" was re-uploaded (new Drive id); "Traits" moved and got a new id.
        let fresh = course(vec![
            (
                "01 Basics",
                vec![lesson("Intro", "gdrive:a", 0), lesson("Setup", "gdrive:b2", 1)],
            ),
            ("03 Extra", vec![lesson("Traits", "gdrive:c2", 0)]),
        ]);
        let p = preview(&conn, cid, fresh).unwrap();
        assert!(p.added.is_empty());
        assert!(p.removed.is_empty());
        assert_eq!(p.relinked.len(), 2);
        assert_eq!(p.moved.len(), 1);
        apply(&conn, cid, &p.parsed).unwrap();

        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        let l = &detail.sections[0].lessons[1];
        assert_eq!(l.id, setup);
        assert_eq!(l.video_path, "gdrive:b2");
        assert!(l.completed);
        assert_eq!(l.last_position, 10.0);
        // "02 Advanced" emptied out and was dropped.
        let titles: Vec<_> = detail.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, vec!["01 Basics", "03 Extra"]);

        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn uri_match_wins_over_title_when_titles_repeat() {
        let (conn, dir) = temp_db();
        let parsed = course(vec![
            ("A", vec![lesson("Intro", "/c/A/intro.mp4", 0)]),
            ("B", vec![lesson("Intro", "/c/B/intro.mp4", 0)]),
        ]);
        let cid = import(&conn, &parsed);
        let b_intro: i64 = conn
            .query_row(
                "SELECT id FROM lessons WHERE video_path = '/c/B/intro.mp4'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        db::toggle_lesson_completed(&conn, b_intro).unwrap();

        let p = preview(&conn, cid, parsed).unwrap();
        assert!(!p.has_changes);
        apply(&conn, cid, &p.parsed).unwrap();
        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        assert!(!detail.sections[0].lessons[0].completed);
        assert!(detail.sections[1].lessons[0].completed);

        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn flat_course_with_edited_title_is_unchanged() {
        let (conn, dir) = temp_db();
        // Flat Drive course: the parser names its one section after the root folder.
        let imported = course(vec![("My Folder", vec![lesson("Intro", "gdrive:a", 0)])]);
        let cid = import(&conn, &imported);
        db::update_course(&conn, cid, "Renamed course", "", "#000000", "other").unwrap();

        // The rescan passes the course title as the root name.
        let fresh = course(vec![(
            "Renamed course",
            vec![lesson("Intro", "gdrive:a", 0), lesson("Wrap-up", "gdrive:b", 1)],
        )]);
        let p = preview(&conn, cid, fresh).unwrap();
        assert!(p.new_sections.is_empty());
        assert!(p.moved.is_empty());
        assert_eq!(p.added.len(), 1);
        apply(&conn, cid, &p.parsed).unwrap();
        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        assert_eq!(detail.sections.len(), 1);
        assert_eq!(detail.sections[0].title, "My Folder");

        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_lessons_keep_resources_sort_last_and_are_not_matched_by_title_alone() {
        let (conn, dir) = temp_db();
        let mut imported = course(vec![
            (
                "01 Basics",
                vec![lesson("Intro", "gdrive:a", 0), lesson("Summary", "gdrive:s", 1)],
            ),
            ("02 Next", vec![lesson("Traits", "gdrive:c", 0)]),
        ]);
        imported.sections[0].lessons[1].resources = vec![crate::parser::ParsedResource {
            title: "Slides".into(),
            path: "gdrive:pdf".into(),
            resource_type: crate::parser::ResourceType::Pdf,
        }];
        let cid = import(&conn, &imported);
        let summary = lesson_id(&conn, cid, "Summary");
        db::toggle_lesson_completed(&conn, summary).unwrap();

        // "Summary" is gone; a new lesson takes position 1 in the same section.
        let p = preview(
            &conn,
            cid,
            course(vec![
                (
                    "01 Basics",
                    vec![lesson("Intro", "gdrive:a", 0), lesson("Recap", "gdrive:r", 1)],
                ),
                ("02 Next", vec![lesson("Traits", "gdrive:c", 0)]),
            ]),
        )
        .unwrap();
        apply(&conn, cid, &p.parsed).unwrap();
        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        let titles: Vec<_> = detail.sections[0].lessons.iter().map(|l| l.title.as_str()).collect();
        assert_eq!(titles, vec!["Intro", "Recap", "Summary"], "missing lesson sorts last");
        assert!(detail.resources.iter().any(|r| r.lesson_id == Some(summary)));

        // Later, another section gets its own "Summary": a new lesson, not the old one.
        let p = preview(
            &conn,
            cid,
            course(vec![
                (
                    "01 Basics",
                    vec![lesson("Intro", "gdrive:a", 0), lesson("Recap", "gdrive:r", 1)],
                ),
                (
                    "02 Next",
                    vec![lesson("Traits", "gdrive:c", 0), lesson("Summary", "gdrive:s2", 1)],
                ),
            ]),
        )
        .unwrap();
        assert_eq!(p.added.len(), 1);
        assert!(p.restored.is_empty());
        apply(&conn, cid, &p.parsed).unwrap();
        let detail = db::get_course_detail(&conn, cid).unwrap().unwrap();
        let new_summary = &detail.sections[1].lessons[1];
        assert_ne!(new_summary.id, summary);
        assert!(!new_summary.completed);
        assert!(detail.sections[0].lessons[2].missing);

        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }
}
