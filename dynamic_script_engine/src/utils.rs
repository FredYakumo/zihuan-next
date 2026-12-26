use std::path::Path;

pub fn path_text(path: &Path) -> String {
    path.display().to_string()
}
