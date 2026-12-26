use salvo::http::StatusCode;
use salvo::prelude::Response;
use salvo::writing::Json;

pub fn render_error(res: &mut Response, status: StatusCode, error: String) {
    res.status_code(status);
    res.render(Json(serde_json::json!({ "error": error })));
}

pub fn render_bad_request(res: &mut Response, message: String) {
    render_error(res, StatusCode::BAD_REQUEST, message);
}

pub fn render_not_found(res: &mut Response, message: &str) {
    render_error(res, StatusCode::NOT_FOUND, message.to_string());
}

pub fn render_unprocessable_entity(res: &mut Response, message: String) {
    render_error(res, StatusCode::UNPROCESSABLE_ENTITY, message);
}

pub fn render_internal_error(res: &mut Response, err: impl ToString) {
    render_error(res, StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
}
