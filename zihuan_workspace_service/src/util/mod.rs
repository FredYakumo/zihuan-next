use salvo::http::StatusCode;
use salvo::prelude::Response;
use salvo::writing::Json;

pub fn render_error(res: &mut Response, status: StatusCode, error: String) {
    res.status_code(status);
    res.render(Json(serde_json::json!({ "error": error })));
}

pub fn render_internal_error(res: &mut Response, err: impl ToString) {
    render_error(res, StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
}
