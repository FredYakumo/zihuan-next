//! Workspace Agent runtime and its HTTP-facing workspace capabilities.

pub mod api;
pub mod procedure;
pub mod role_config;
pub mod tools;
mod util;
pub mod workspace_agent_service;
pub mod task_tracking {
    pub use crate::tools::workspace_tools::task_tracking::{
        delete_workspace_tasks, interrupt_workspace_tasks, load_workspace_tasks, WorkspaceTask,
        WorkspaceTaskSnapshot, WorkspaceTaskStatus,
    };
}

#[cfg(test)]
mod tests;
