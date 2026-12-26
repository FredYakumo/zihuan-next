pub mod commands;
pub mod connections;
pub mod dependency_check;
pub mod llm_refs;
pub mod permissions;
pub mod role_services;
pub mod script_tools;

use serde::Serialize;

#[derive(Serialize)]
pub struct OkResponse {
    ok: bool,
}

pub fn ok_response() -> OkResponse {
    OkResponse { ok: true }
}

pub mod planers;
