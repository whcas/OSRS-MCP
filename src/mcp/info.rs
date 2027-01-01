//! The `server_info` tool: static facts about this server.
//!
//! [`ServerInfo`] implements the shared [`McpTool`] contract. It is told which
//! write tools are registered and holds nothing else.

use std::collections::BTreeMap;
use std::future::ready;

use mcp_tool_contract::{McpTool, NoArgs, RegistrationError, ToolFailure, ToolMetadata};
use rmcp::{
    model::{ErrorData, JsonObject, ServerCapabilities, ToolAnnotations},
    schemars::JsonSchema,
    serde_json,
};
use serde::Serialize;

use super::export_output::omit_schema_dialect;
use super::server_capabilities;
use crate::build_info;

/// The tool's name, which `report_gap` accepts alongside the others.
pub(super) const TOOL_NAME: &str = "server_info";

/// Structured result of the `server_info` tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct ServerInfoOutput {
    /// Server package name.
    pub name: String,
    /// Server package version (semantic version).
    pub version: String,
    /// Full Git commit captured at build time, or null if unavailable.
    pub commit: Option<String>,
    /// Staged or unstaged tracked changes at build time, or null if unknown.
    pub dirty: Option<bool>,
    /// True when no tool changes local data: `write_tools` is empty. The server
    /// never modifies game state either way.
    pub read_only: bool,
    /// Tools that change local data, sorted; empty unless the person enabled
    /// one. Each is annotated as not read-only in tool discovery.
    pub write_tools: Vec<String>,
    /// MCP capability groups this server provides, such as `tools`.
    pub capabilities: Vec<String>,
}

/// The `server_info` endpoint.
#[derive(Debug)]
pub(super) struct ServerInfo {
    /// The registered tools that change local data, sorted.
    pub(super) write_tools: Vec<String>,
}

impl McpTool for ServerInfo {
    type Request = NoArgs;
    type Response = ServerInfoOutput;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            TOOL_NAME,
            "Report this server's name, version, build commit and dirty state, \
             whether it is read-only, any tools \
             that write local data, and MCP capabilities. Deterministic; uses no \
             external data.",
            ToolAnnotations::with_title("Server information")
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(false),
        )
    }

    fn refine_input_schema(&self, schema: &mut JsonObject) -> Result<(), RegistrationError> {
        omit_schema_dialect(schema);
        Ok(())
    }

    fn execute(
        &self,
        _: Self::Request,
    ) -> impl Future<Output = Result<Self::Response, ToolFailure<Self::Failure>>> + Send {
        ready(
            server_info_output(self.write_tools.clone()).map_err(|error| {
                ToolFailure::Protocol(ErrorData::internal_error(error.to_string(), None))
            }),
        )
    }
}

/// Names of the capability groups declared in `capabilities`, sorted.
///
/// Derived from the serialised form, in which an undeclared group is omitted,
/// so a group added by a future rmcp release is reported without a code change.
///
/// # Errors
///
/// Returns an error if the capabilities do not serialise to a JSON object,
/// which would be a bug in the SDK. It is reported rather than turned into an
/// empty list, so `server_info` never under-reports.
fn capability_names(capabilities: &ServerCapabilities) -> Result<Vec<String>, serde_json::Error> {
    let groups: BTreeMap<String, serde_json::Value> =
        serde_json::from_value(serde_json::to_value(capabilities)?)?;
    Ok(groups.into_keys().collect())
}

/// Builds the `server_info` payload from compile-time package metadata and the
/// tools that write.
fn server_info_output(write_tools: Vec<String>) -> Result<ServerInfoOutput, serde_json::Error> {
    let info = build_info();
    Ok(ServerInfoOutput {
        name: info.name.to_owned(),
        version: info.version.to_owned(),
        commit: info.commit.map(str::to_owned),
        dirty: info.dirty,
        read_only: write_tools.is_empty(),
        write_tools,
        capabilities: capability_names(&server_capabilities())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(capabilities: &ServerCapabilities) -> Vec<String> {
        capability_names(capabilities).unwrap()
    }

    #[test]
    fn no_declared_capabilities_yield_no_names() {
        assert_eq!(names(&ServerCapabilities::default()), Vec::<String>::new());
    }

    #[test]
    fn declared_groups_are_named_and_undeclared_ones_are_not() {
        let tools_only = ServerCapabilities::builder().enable_tools().build();
        assert_eq!(names(&tools_only), ["tools"]);
    }

    #[test]
    fn every_declared_group_is_reported_including_ones_the_old_table_lacked() {
        let everything = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_prompts()
            .enable_completions()
            .enable_experimental()
            .build();
        assert_eq!(
            names(&everything),
            [
                "completions",
                "experimental",
                "prompts",
                "resources",
                "tools"
            ]
        );
    }

    #[test]
    fn the_server_advertises_only_the_tools_capability() {
        assert_eq!(names(&server_capabilities()), ["tools"]);
    }

    #[test]
    fn server_info_describes_this_package_as_read_only_when_no_tool_writes() {
        let info = build_info();
        let output = server_info_output(Vec::new()).unwrap();
        assert_eq!(
            output,
            ServerInfoOutput {
                name: info.name.to_owned(),
                version: info.version.to_owned(),
                commit: info.commit.map(str::to_owned),
                dirty: info.dirty,
                read_only: true,
                write_tools: Vec::new(),
                capabilities: vec!["tools".to_owned()],
            }
        );
    }

    #[test]
    fn a_write_tool_makes_the_server_not_read_only_and_is_named() {
        let output = server_info_output(vec!["request_wiki_pages".to_owned()]).unwrap();
        assert!(!output.read_only);
        assert_eq!(output.write_tools, ["request_wiki_pages"]);
    }
}
