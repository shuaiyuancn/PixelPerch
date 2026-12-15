//! Shell helpers: installed app list, reveal in Explorer, and path splitting.

pub mod shell;

/// Splits a Windows path into `(file_name, parent_dir)`.
pub fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('\\').map_or((path, ""), |(dir, name)| (name, dir))
}
