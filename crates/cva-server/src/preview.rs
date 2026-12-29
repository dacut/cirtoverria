//! What an item will look like before somebody adds it.

use {
    crate::error::ApiError,
    axum::http::StatusCode,
    cva_kicad_common::Uuid,
    cva_kicad_design::DesignOptions,
    cva_kicad_edit::{Command, Document, Edit, NewItem, Request},
    cva_kicad_project::{LoadOptions, MemoryFiles, Project, ProjectFile},
    cva_live::{LiveProject, View},
    std::sync::Arc,
};

const PROJECT: &str = "preview.kicad_pro";
const SHEET: &str = "preview.kicad_sch";

/// Draws a sheet that only has this item, with the settings of a project.
pub(crate) fn preview(
    settings: ProjectFile,
    item: NewItem,
    options: &DesignOptions,
) -> Result<Arc<[u8]>, ApiError> {
    let failed = |error: String| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error);
    let sheet = r#"(kicad_sch (version 20251028) (generator "cirtoverria")
        (uuid "c3a1f0de-8c5e-4d0b-9f43-6a5f2f8f6d17") (paper "A4") (lib_symbols)
        (sheet_instances (path "/" (page "1"))))"#;
    let files: MemoryFiles = [(PROJECT, "{}"), (SHEET, sheet)].into_iter().collect();
    let mut project = Project::load(&files, PROJECT, &LoadOptions::default())?;
    project.file = settings;
    let sheet = project.hierarchy[0].path.clone();
    let mut document = Document::new(project);
    let command = Command::Edit { sheet, edit: Edit::Add { items: vec![item] } };
    let request = Request { id: Uuid::NIL, author: Uuid::NIL, command };
    document.apply(&request).map_err(|rejection| failed(rejection.to_string()))?;
    let view = View::new(document.project(), options)?;
    let project = LiveProject::new(Uuid::NIL, view);
    let drawing = project.drawings().first().ok_or_else(|| failed("nothing to see".to_owned()))?;
    Ok(drawing.scene().clone())
}
