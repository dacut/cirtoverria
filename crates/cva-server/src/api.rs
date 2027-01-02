//! Ordinary requests.

use {
    crate::{
        Server,
        commands::{read_item, wanted_symbol},
        error::ApiError,
        ids::{ProjectIds, file_name},
        item::item_info,
        live_socket::is_own_page,
        load::{compute, design_options},
        open::OpenProject,
        preview::preview as draw_preview,
    },
    axum::{
        Json,
        body::Bytes,
        extract::{Query, Request, State, rejection::QueryRejection},
        http::{Extensions, HeaderMap, StatusCode, header},
        middleware::Next,
        response::{IntoResponse, Response},
    },
    cva_live::LiveProject,
    cva_protocol::{
        DrawingInfo, DrawingKind, INSTANCE_HEADER, ItemInfo, NewItem, PROTOCOL_VERSION, Permission,
        Position, ProjectEntry, ProjectInfo, REVISION_HEADER, SessionInfo, UserInfo,
    },
    serde::{Deserialize, Serialize},
    std::io,
};

#[derive(Debug, Deserialize)]
pub(crate) struct ProjectQuery {
    pub(crate) project: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RenewQuery {
    connection: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SceneQuery {
    project: String,
    drawing: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ItemQuery {
    project: String,
    drawing: String,
    item: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SymbolsQuery {
    project: String,
    search: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PreviewQuery {
    project: String,
    item: String,
}

/// The parameters of a request.
pub(crate) type Parameters<T> = Result<Query<T>, QueryRejection>;

pub(crate) fn parameters<T>(query: Parameters<T>) -> Result<T, ApiError> {
    query
        .map(|Query(parameters)| parameters)
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.body_text()))
}

/// Refuses requests for names that are not the server's.
///
/// A web page can have a name that at first leads to the page's own server and then to this one
/// (DNS rebinding). Browsers then let the page read what this server sends.
pub(crate) async fn check_host(
    State(server): State<Server>,
    request: Request,
    next: Next,
) -> Response {
    let host = host(request.headers()).map(without_port);
    if host.is_some_and(|host| server.hosts.iter().any(|name| name.eq_ignore_ascii_case(host))) {
        next.run(request).await
    } else {
        let message = "this server does not go by that name";
        ApiError::new(StatusCode::MISDIRECTED_REQUEST, message).into_response()
    }
}

/// The name in a request, with the port if there is one.
pub(crate) fn host(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::HOST)?.to_str().ok()
}

fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        // The colon can also be in an IPv6 address, which is in brackets.
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

pub(crate) async fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "there is nothing here")
}

pub(crate) async fn method_not_allowed() -> ApiError {
    ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "this cannot be asked for in that way")
}

/// Keeps a connection open that follows a project, for the user who sent the request. That it
/// arrived shows that they still have a session, which the connection does not.
pub(crate) async fn renew(
    State(server): State<Server>,
    query: Parameters<RenewQuery>,
    headers: HeaderMap,
    extensions: Extensions,
) -> Result<StatusCode, ApiError> {
    // This changes something, so no other site may ask for it with what the browser has.
    if !is_own_page(&headers, server.https) {
        let message = "only the server's own pages can use this";
        return Err(ApiError::new(StatusCode::FORBIDDEN, message));
    }
    let connection = parameters(query)?.connection;
    // Where nobody signs in, no connection has to be renewed, so there is none to name.
    let user = extensions.get::<UserInfo>();
    if user.is_some_and(|user| server.renewals.renew(&connection, user)) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::new(StatusCode::NOT_FOUND, "there is no such connection of yours"))
    }
}

pub(crate) async fn session(
    State(server): State<Server>,
    extensions: Extensions,
) -> Json<SessionInfo> {
    let mut permissions = vec![Permission::View];
    if server.can_edit {
        permissions.extend([Permission::Edit, Permission::Save]);
    }
    let project_ids_last = server.ids_last;
    // Where users sign in, whoever let the request through said who sent it.
    let user = extensions.get::<UserInfo>().cloned();
    Json(SessionInfo { protocol_version: PROTOCOL_VERSION, project_ids_last, permissions, user })
}

pub(crate) async fn projects(State(server): State<Server>) -> Result<Response, ApiError> {
    Ok(json_response(server.listing.projects().await?))
}

/// A list of [`ProjectEntry`] as JSON, for the projects with these paths, as the storage lists
/// them. Those that are new get their IDs here.
pub(crate) fn project_entries(paths: Vec<String>, ids: &ProjectIds) -> Result<Bytes, ApiError> {
    let entry = |path: String| {
        let file = path.rsplit('/').next().unwrap_or(&path);
        let name = file.rsplit_once('.').map_or(file, |(name, _)| name).to_owned();
        Ok(ProjectEntry { id: ids.id(&path)?.to_string(), path, name })
    };
    Ok(json(&paths.into_iter().map(entry).collect::<Result<Vec<_>, ApiError>>()?))
}

/// What is sent to many is only turned into JSON once. Those who are slow to accept it then do not
/// each take memory for all of it.
pub(crate) fn json(value: &impl Serialize) -> Bytes {
    serde_json::to_vec(value).expect("what the protocol has is valid JSON").into()
}

fn json_response(json: Bytes) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], json).into_response()
}

pub(crate) async fn open(
    server: &Server,
    query: Parameters<ProjectQuery>,
) -> Result<OpenProject, ApiError> {
    server.projects.open(&parameters(query)?.project).await
}

pub(crate) async fn project(
    State(server): State<Server>,
    query: Parameters<ProjectQuery>,
) -> Result<Response, ApiError> {
    Ok(json_response(open(&server, query).await?.latest().info.clone()))
}

pub(crate) async fn scene(
    State(server): State<Server>,
    query: Parameters<SceneQuery>,
) -> Result<Response, ApiError> {
    let SceneQuery { project, drawing } = parameters(query)?;
    let project = &server.projects.open(&project).await?.latest().live;
    let Some(drawing) = project.drawing(&drawing) else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "there is no such drawing"));
    };
    let Position { instance, revision } = position(project.position());
    let headers = [
        (header::CONTENT_TYPE.as_str(), "application/octet-stream".to_owned()),
        (INSTANCE_HEADER, instance),
        (REVISION_HEADER, revision.to_string()),
    ];
    Ok((headers, Bytes::from_owner(drawing.scene().clone())).into_response())
}

pub(crate) async fn item(
    State(server): State<Server>,
    query: Parameters<ItemQuery>,
) -> Result<Json<ItemInfo>, ApiError> {
    let ItemQuery { project, drawing, item } = parameters(query)?;
    let (latest, document) = server.projects.open(&project).await?.latest_with_document();
    let document = document.ok_or_else(cannot_edit)?;
    item_info(document.project(), &latest.live, &drawing, &item).map(Json)
}

fn cannot_edit() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "nothing can be edited here")
}

pub(crate) async fn symbols(
    State(server): State<Server>,
    query: Parameters<SymbolsQuery>,
) -> Result<Response, ApiError> {
    let SymbolsQuery { project, search } = parameters(query)?;
    let mut project = server.projects.open(&project).await?;
    project.latest_with_document().1.ok_or_else(cannot_edit)?;
    Ok(json_response(json(&server.symbols.search(project.path(), search).await?)))
}

pub(crate) async fn preview(
    State(server): State<Server>,
    query: Parameters<PreviewQuery>,
) -> Result<Response, ApiError> {
    let PreviewQuery { project, item } = parameters(query)?;
    let bad = |error: String| ApiError::new(StatusCode::BAD_REQUEST, error);
    let item: NewItem = serde_json::from_str(&item).map_err(|error| bad(error.to_string()))?;
    let mut project = server.projects.open(&project).await?;
    let (_, document) = project.latest_with_document();
    let settings = document.ok_or_else(cannot_edit)?.project().file.clone();
    let wanted = wanted_symbol(&item).into_iter().collect();
    let definitions = server.symbols.definitions(project.path(), wanted).await?;
    let item = read_item(item, &definitions).map_err(bad)?;
    let options = design_options(&server.limits);
    let _turn = server.projects.turn().await;
    let scene = compute(move || draw_preview(settings, item, &options)).await??;
    let headers = [(header::CONTENT_TYPE, "application/octet-stream")];
    Ok((headers, Bytes::from_owner(scene)).into_response())
}

pub(crate) fn position(position: cva_live::Position) -> Position {
    Position { instance: position.instance.to_string(), revision: position.revision }
}

/// The [`ProjectInfo`] of a project as JSON, unless that is longer than `max_bytes`. Its files are
/// named from `directory`, which is [that of the project](crate::ids::directory_of).
pub(crate) fn project_info(
    project: &LiveProject,
    directory: &str,
    name: Option<&str>,
    max_bytes: usize,
) -> Result<Bytes, ApiError> {
    let too_long = || {
        let message =
            format!("the names of the drawings and the problems take more than {max_bytes} bytes");
        ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, message)
    };
    // First without what JSON adds, so that there is no copy of texts that are too long.
    let of_drawing = |info: &cva_live::DrawingInfo| {
        let of_kind = match &info.kind {
            cva_live::DrawingKind::Sheet { page, parent, .. } => {
                page.len() + parent.as_ref().map_or(0, String::len)
            }
            cva_live::DrawingKind::Board => 0,
        };
        info.id.len() + info.name.len() + info.file.len() + of_kind
    };
    let drawings = project.drawings().iter().map(|drawing| of_drawing(drawing.info()));
    let bytes = drawings.sum::<usize>() + project.problems().iter().map(String::len).sum::<usize>();
    if bytes > max_bytes {
        return Err(too_long());
    }

    // Escaping can make them several times as long.
    let mut json = Limited { bytes: Vec::with_capacity(bytes), max_bytes };
    let info = info_of(project, directory, name);
    serde_json::to_writer(&mut json, &info).map_err(|_| too_long())?;
    Ok(json.bytes.into())
}

/// Fails to write more than so many bytes.
struct Limited {
    bytes: Vec<u8>,
    max_bytes: usize,
}

impl io::Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.max_bytes - self.bytes.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn info_of(project: &LiveProject, directory: &str, name: Option<&str>) -> ProjectInfo {
    let names = |paths: &[String]| paths.iter().map(|path| file_name(directory, path)).collect();
    let drawings = project.drawings().iter().map(|drawing| {
        let info = drawing.info().clone();
        DrawingInfo {
            id: info.id,
            name: info.name,
            file: file_name(directory, &info.file),
            size: info.size_mm,
            kind: match info.kind {
                cva_live::DrawingKind::Sheet { page, parent, .. } => {
                    DrawingKind::Sheet { page, parent }
                }
                cva_live::DrawingKind::Board => DrawingKind::Board,
            },
        }
    });
    let status = project.status();
    ProjectInfo {
        position: position(project.position()),
        name: name.unwrap_or(project.name()).to_owned(),
        error: status.error.clone(),
        problems: project.problems().iter().chain(&status.problems).cloned().collect(),
        unsaved: names(&status.unsaved),
        conflicts: names(&status.conflicts),
        set_aside: names(&status.set_aside),
        drawings: drawings.collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        for (host, name) in [
            ("localhost", "localhost"),
            ("localhost:80", "localhost"),
            ("[::1]", "[::1]"),
            ("[::1]:8080", "[::1]"),
            ("example.com:x", "example.com:x"),
        ] {
            assert_eq!(without_port(host), name);
        }
    }
}
