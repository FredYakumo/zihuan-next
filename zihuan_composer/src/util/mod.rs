use salvo::http::StatusCode;
use salvo::prelude::Response;
use salvo::writing::Json;

pub fn render_error(res: &mut Response, status: StatusCode, error: String) {
    res.status_code(status);
    res.render(Json(serde_json::json!({ "error": error })));
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\\"'\\\"'"))
}

pub fn yaml_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
