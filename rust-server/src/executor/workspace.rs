use std::ops::Deref;
use std::path::PathBuf;
use std::time::Duration;

use uuid::Uuid;

use super::failure::CompileFailure;

const REMOVAL_RETRY: Duration = Duration::from_millis(500);

/// Directory owned by a single compilation and removed with it, so that
/// simultaneous runs of the same session never see each other's files.
#[derive(Debug)]
pub struct Workspace {
    dir: PathBuf,
}

impl Workspace {
    pub fn create(language: &str, session: &str) -> Result<Self, CompileFailure> {
        let dir = PathBuf::from(format!(
            "files/{language}/{session}_{}",
            Uuid::new_v4().simple()
        ));

        std::fs::create_dir_all(&dir).map_err(|e| CompileFailure::Workspace(e.to_string()))?;

        Ok(Self { dir })
    }

    pub async fn write(&self, name: &str, contents: &str) -> Result<(), CompileFailure> {
        tokio::fs::write(self.dir.join(name), contents)
            .await
            .map_err(|e| CompileFailure::Workspace(e.to_string()))
    }

    pub fn absolute(&self) -> Result<String, CompileFailure> {
        super::sandbox::absolute_path(&self.dir.to_string_lossy())
            .map_err(CompileFailure::Workspace)
    }

    pub fn file(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().to_string()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.dir).is_ok() || !self.dir.exists() {
            return;
        }

        // A compiler that was just killed may still be exiting.
        let dir = std::mem::take(&mut self.dir);
        std::thread::spawn(move || {
            std::thread::sleep(REMOVAL_RETRY);
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                tracing::warn!("workspace {} not removed: {e}", dir.display());
            }
        });
    }
}

/// Path of a compiled program. Keeps the workspace alive while it is in use.
#[derive(Debug)]
pub struct CompiledProgram {
    path: String,
    _workspace: Option<Workspace>,
}

impl CompiledProgram {
    pub fn in_workspace(workspace: Workspace, name: &str) -> Self {
        Self {
            path: workspace.file(name),
            _workspace: Some(workspace),
        }
    }

    pub fn in_session(path: String) -> Self {
        Self {
            path,
            _workspace: None,
        }
    }
}

impl Deref for CompiledProgram {
    type Target = str;

    fn deref(&self) -> &str {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn each_compilation_owns_its_directory_and_removes_it() {
        let first = Workspace::create("test_workspace", "same_session").expect("first");
        let second = Workspace::create("test_workspace", "same_session").expect("second");

        assert_ne!(first.dir, second.dir);

        first.write("main.txt", "a").await.expect("write");
        let path = first.file("main.txt");
        let program = CompiledProgram::in_workspace(first, "main.txt");

        assert_eq!(&*program, path);
        assert!(std::path::Path::new(&path).exists());

        drop(program);

        assert!(!std::path::Path::new(&path).exists());
        assert!(second.dir.exists());
    }
}
