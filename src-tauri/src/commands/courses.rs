use std::path::Path;

use crate::db::{self, DbState, SaveCourseInput};
use crate::parser;
use crate::rescan;

/// Re-read a course's source folder with the import parser. The lock is not
/// held across the network walk.
async fn parse_course_source(
    state: &tauri::State<'_, DbState>,
    course_id: i64,
) -> Result<parser::ParsedCourse, String> {
    let (title, folder_path) = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        let course = db::get_course_by_id(&conn, course_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Course not found".to_string())?;
        (course.title, course.folder_path)
    };
    if let Some(folder_id) = folder_path.strip_prefix("gdrive:") {
        crate::google::parse_drive_folder(folder_id.to_string(), title).await
    } else if folder_path.starts_with(crate::remote::URI_PREFIX) {
        let (server_id, path) = crate::remote::split_uri(&folder_path)
            .ok_or_else(|| "Invalid server path".to_string())?;
        crate::remote::parse_remote_folder(&server_id, &path, &title).await
    } else {
        tauri::async_runtime::spawn_blocking(move || parser::parse_folder(Path::new(&folder_path)))
            .await
            .map_err(|e| e.to_string())?
    }
}

/// Compare the course with its source folder as it is now. Changes nothing.
#[tauri::command]
pub async fn rescan_course_preview(
    state: tauri::State<'_, DbState>,
    course_id: i64,
) -> Result<rescan::RescanPreview, String> {
    let parsed = parse_course_source(&state, course_id).await?;
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    rescan::preview(&conn, course_id, parsed).map_err(|e| e.to_string())
}

/// Merge the parse returned by `rescan_course_preview` into the course.
#[tauri::command]
pub async fn rescan_course_apply(
    state: tauri::State<'_, DbState>,
    course_id: i64,
    parsed: parser::ParsedCourse,
) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    rescan::apply(&conn, course_id, &parsed).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn parse_course_folder(folder_path: String) -> Result<parser::ParsedCourse, String> {
    let path = Path::new(&folder_path);
    parser::parse_folder(path)
}

#[tauri::command]
pub async fn import_course(
    state: tauri::State<'_, DbState>,
    parsed: parser::ParsedCourse,
    config: SaveCourseInput,
) -> Result<i64, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::save_parsed_course(&conn, &parsed, &config).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_courses(state: tauri::State<'_, DbState>) -> Result<Vec<db::Course>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::get_all_courses(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_course(state: tauri::State<'_, DbState>, course_id: i64) -> Result<Option<db::Course>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::get_course_by_id(&conn, course_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_course_detail(
    state: tauri::State<'_, DbState>,
    course_id: i64,
) -> Result<Option<db::CourseDetail>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::get_course_detail(&conn, course_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_course(
    state: tauri::State<'_, DbState>,
    course_id: i64,
    title: String,
    author: String,
    accent_color: String,
    category: String,
) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::update_course(&conn, course_id, &title, &author, &accent_color, &category)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reset_course_progress(state: tauri::State<'_, DbState>, course_id: i64) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::reset_course_progress(&conn, course_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_course(state: tauri::State<'_, DbState>, course_id: i64) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::delete_course(&conn, course_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_bookmarked_courses(
    state: tauri::State<'_, DbState>,
) -> Result<Vec<db::Course>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::get_bookmarked_courses(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn toggle_bookmark(
    state: tauri::State<'_, DbState>,
    course_id: i64,
) -> Result<bool, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::toggle_bookmark(&conn, course_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_dashboard_stats(
    state: tauri::State<'_, DbState>,
) -> Result<db::DashboardStats, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::get_dashboard_stats(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_progress_data(
    state: tauri::State<'_, DbState>,
) -> Result<db::ProgressData, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::get_progress_data(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_all_data(state: tauri::State<'_, DbState>) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::delete_all_data(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_custom_categories(state: tauri::State<'_, DbState>) -> Result<Vec<String>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::get_custom_categories(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_custom_category(state: tauri::State<'_, DbState>, name: String) -> Result<(), String> {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        return Err("Category name cannot be empty".to_string());
    }
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::add_custom_category(&conn, &trimmed).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_custom_category(state: tauri::State<'_, DbState>, name: String) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::delete_custom_category(&conn, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn search_content(
    state: tauri::State<'_, DbState>,
    query: String,
) -> Result<Vec<db::SearchResult>, String> {
    if query.trim().is_empty() {
        return Ok(vec![]);
    }
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::search_content(&conn, &query).map_err(|e| e.to_string())
}
