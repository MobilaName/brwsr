//! Built-in MCP Skills (SEP-2640) served by the local MCP endpoint.

use std::sync::OnceLock;

use rmcp::model::{
    GetSkillResult, ListResourcesResult, ListSkillsResult, ReadResourceResult, Resource,
    ResourceContents, Skill, SkillFrontmatter, SkillResource, SkillResources,
};
use rmcp::ErrorData as McpError;

const AGENT_BROWSER_SKILL_NAME: &str = "agent-browser";
const AGENT_BROWSER_SKILL_DESCRIPTION: &str = "Control the local Agent Browser desktop app via its Streamable HTTP MCP server for web navigation, accessibility-snapshot-based interaction, screenshots, and audio transcription.";
const AGENT_BROWSER_SKILL_URI: &str = "skill://agent-browser/SKILL.md";
const AGENT_BROWSER_SKILL_MD: &str = include_str!("../skills/agent-browser/SKILL.md");
const MARKDOWN_MIME_TYPE: &str = "text/markdown";

struct BuiltinSkill {
    skill: Skill,
    resource: Resource,
}

fn builtin_skill() -> &'static BuiltinSkill {
    static SKILL: OnceLock<BuiltinSkill> = OnceLock::new();
    SKILL.get_or_init(|| {
        let bytes = AGENT_BROWSER_SKILL_MD.as_bytes();
        let file = SkillResource::from_bytes(AGENT_BROWSER_SKILL_URI, bytes);
        let frontmatter =
            SkillFrontmatter::new(AGENT_BROWSER_SKILL_NAME, AGENT_BROWSER_SKILL_DESCRIPTION);
        let skill = Skill::new(
            AGENT_BROWSER_SKILL_URI,
            frontmatter,
            SkillResources::Files(vec![file]),
        );
        let resource = Resource::new(AGENT_BROWSER_SKILL_URI, AGENT_BROWSER_SKILL_NAME)
            .with_description(AGENT_BROWSER_SKILL_DESCRIPTION)
            .with_mime_type(MARKDOWN_MIME_TYPE)
            .with_size(bytes.len() as u64);
        BuiltinSkill { skill, resource }
    })
}

/// Returns all built-in skills for `skills/list`.
pub(crate) fn list_skills() -> ListSkillsResult {
    ListSkillsResult::with_all_items(vec![builtin_skill().skill.clone()])
}

/// Returns a built-in skill manifest for `skills/get`, or `-32602` if unknown.
pub(crate) fn get_skill(uri: &str) -> Result<GetSkillResult, McpError> {
    let entry = builtin_skill();
    if uri == entry.skill.uri {
        Ok(GetSkillResult::new(entry.skill.clone()))
    } else {
        Err(McpError::invalid_params(
            format!("unknown skill {uri}"),
            None,
        ))
    }
}

/// Returns all skill resources for `resources/list`.
pub(crate) fn list_resources() -> ListResourcesResult {
    ListResourcesResult::with_all_items(vec![builtin_skill().resource.clone()])
}

/// Reads a built-in skill resource for `resources/read`.
pub(crate) fn read_resource(uri: &str) -> Result<ReadResourceResult, McpError> {
    if uri == AGENT_BROWSER_SKILL_URI {
        let contents =
            ResourceContents::text(AGENT_BROWSER_SKILL_MD, uri).with_mime_type(MARKDOWN_MIME_TYPE);
        Ok(ReadResourceResult::new(vec![contents]))
    } else {
        Err(McpError::resource_not_found(uri.to_owned(), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_skill_passes_rmcp_validation_and_digest() -> Result<(), Box<dyn std::error::Error>> {
        let entry = builtin_skill();
        entry.skill.validate()?;

        let SkillResources::Files(files) = &entry.skill.resources else {
            return Err("expected SkillResources::Files".into());
        };
        assert_eq!(files.len(), 1);
        files[0].verify(AGENT_BROWSER_SKILL_MD.as_bytes())?;
        Ok(())
    }
}
