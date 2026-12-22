use std::ops::Deref;
use std::path::PathBuf;
use std::time::Duration;

use uuid::Uuid;

use super::failure::CompileFailure;
use super::in_use::{self, InUse};

const REMOVAL_RETRY: Duration = Duration::from_millis(500);

/// Directory owned by a single compilation and removed with it, so that
/// simultaneous runs of the same session never see each other's files.
#[derive(Debug)]
pub struct Workspace {
    dir: PathBuf,
    _in_use: InUse,
}

impl Workspace {
    pub fn create(language: &str, session: &str) -> Result<Self, CompileFailure> {
        let dir = PathBuf::from(format!(
            "files/{language}/{session}_{}",
            Uuid::new_v4().simple()
        ));

        let in_use = in_use::hold(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| CompileFailure::Workspace(e.to_string()))?;

        Ok(Self {
            dir,
            _in_use: in_use,
        })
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

/// Path of a compiled program. Keeps its directory alive while it is in use.
#[derive(Debug)]
pub struct CompiledProgram {
    path: String,
    _workspace: Option<Workspace>,
    _in_use: Option<InUse>,
}

impl CompiledProgram {
    pub fn in_workspace(workspace: Workspace, name: &str) -> Self {
        Self {
            path: workspace.file(name),
            _workspace: Some(workspace),
            _in_use: None,
        }
    }

    pub fn in_session(path: String, in_use: InUse) -> Self {
        Self {
            path,
            _workspace: None,
            _in_use: Some(in_use),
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

    #[test]
    fn cleanup_leaves_a_directory_alone_while_it_is_used() {
        let workspace = Workspace::create("test_workspace", "in_use").expect("workspace");
        let dir = workspace.dir.clone();
        let program = CompiledProgram::in_workspace(workspace, "main");

        assert_eq!(in_use::if_idle(&dir, || ()), None);
        drop(program);
        assert_eq!(in_use::if_idle(&dir, || ()), Some(()));

        let session = std::path::Path::new("files/test_session_in_use");
        let program = CompiledProgram::in_session("app.wasm".into(), in_use::hold(session));

        assert_eq!(in_use::if_idle(session, || ()), None);
        drop(program);
        assert_eq!(in_use::if_idle(session, || ()), Some(()));
    }
}
