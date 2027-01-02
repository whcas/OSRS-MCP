//! The account tools: skills, containers, quests, achievement diaries and combat
//! achievements, from local `RuneLite` exports.
//!
//! Each tool is an endpoint type that implements
//! [`McpTool`](mcp_tool_contract::McpTool) and holds only the sources it reads.
//! The tools only adapt: [`character_data`] reads and parses the files and
//! [`combat_achievements`] scores completed tasks. They are read-only, and a
//! failure is a fixed status that reveals no path or file content.
//!
//! The request, response and failure types are public only because they are
//! the endpoints' associated types.

// Nested so that the shared output rules are visible to the tools only.
mod tools;

pub use tools::{
    BankContentsTool, BankInput, CharacterSummary, CharacterSummaryTool, CombatAchievementStatus,
    CombatAchievementsTool, ContainerContents, DiaryStatus, DiaryStatusInput, DiaryStatusTool,
    EquipmentContentsTool, ExportFailure, InventoryContentsTool, QuestStatus, QuestStatusInput,
    QuestStatusTool,
};
