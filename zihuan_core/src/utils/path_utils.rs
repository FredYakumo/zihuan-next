use std::path::Path;

pub fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

pub fn canonical_display_path(path: &Path) -> String {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf()).display().to_string()
}

pub fn normalize_relative_path(path: &str) -> String {
    path.trim().replace('\\', "/").trim_start_matches("./").to_string()
}
