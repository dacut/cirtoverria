//! Looking for projects.

use {
    crate::{
        api::project_entries,
        error::ApiError,
        ids::ProjectIds,
        known::{Known, catalog_entries},
        load::compute,
    },
    axum::{body::Bytes, http::StatusCode},
    cva_storage::Storage,
    std::sync::Arc,
    tokio::{sync::Mutex, time::Instant},
};

/// Looks for the projects in a storage, or in a catalog. This can take long, so it is done once at
/// a time, for all who asked before it started.
#[derive(Clone)]
pub(crate) struct Listing {
    storage: Arc<dyn Storage>,
    known: Known,
    last: Arc<Mutex<Option<Found>>>,
}

/// The [entries](project_entries) of projects, or `known` if they are the same. Those who are slow
/// to accept them then share one copy, however often they ask.
fn entries(paths: Vec<String>, ids: &ProjectIds, known: Option<Bytes>) -> Result<Bytes, ApiError> {
    Ok(same_or(project_entries(paths, ids)?, known))
}

/// `entries`, or `known` if they are the same.
fn same_or(entries: Bytes, known: Option<Bytes>) -> Bytes {
    known.filter(|known| *known == entries).unwrap_or(entries)
}

struct Found {
    /// When looking for them started.
    started: Instant,
    projects: Result<Bytes, ApiError>,
}

impl Listing {
    /// Lists the projects that `known` says there are.
    pub(crate) fn new(storage: Arc<dyn Storage>, known: Known) -> Self {
        Self { storage, known, last: Arc::default() }
    }

    /// The [projects](project_entries), as they are now or later.
    pub(crate) async fn projects(&self) -> Result<Bytes, ApiError> {
        let asked = Instant::now();
        let mut last = self.last.clone().lock_owned().await;
        if let Some(found) = &*last
            && found.started > asked
        {
            return found.projects.clone();
        }

        let (storage, known) = (self.storage.clone(), self.known.clone());
        // In a task of its own, this goes on if whoever asked gives up. The storage may not be able
        // to stop, and others would then start while it is still at it.
        let search = tokio::spawn(async move {
            let started = Instant::now();
            let before = last.take().and_then(|found| found.projects.ok());
            let projects = match known {
                Known::Listed(ids) => match storage.projects().await {
                    Ok(paths) => compute(move || entries(paths, &ids, before)).await.flatten(),
                    Err(error) => Err(error.into()),
                },
                Known::Cataloged(catalog) => {
                    catalog_entries(&*catalog).await.map(|entries| same_or(entries, before))
                }
            };
            *last = Some(Found { started, projects: projects.clone() });
            projects
        });
        search.await.unwrap_or_else(|_| {
            let message = "the server failed to look for projects";
            Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_entries() {
        let ids = ProjectIds::default();
        let find = |path: &str, known| entries(vec![path.to_owned()], &ids, known).unwrap();
        let first = find("a.kicad_pro", None);
        let same = find("a.kicad_pro", Some(first.clone()));
        assert_eq!(same.as_ptr(), first.as_ptr());
        let other = find("b.kicad_pro", Some(first.clone()));
        assert!(other != first && other == find("b.kicad_pro", None));
    }
}
